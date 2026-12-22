//! A small array's elements worked in one register. Lowering writes
//! an operation on a short array of floats as its elements' operations, one after another, and a
//! note of which values belong together (`Instr::Lanes`). Here, after the optimizer's other work,
//! a group whose lanes are still the same work on neighbouring elements becomes that work done
//! once on all of them: its loads one load of the array's bytes, its arithmetic one instruction,
//! its stores one store. Each lane is the operation on one element, so the bits are the same.
//!
//! Nothing is taken out but the lanes' stores: what they stored is now stored by the wide store,
//! and their loads and arithmetic, which nothing else may want, are left for the pass that drops
//! what is not used. A group that is no longer whole, because the optimizer forwarded a value, folded
//! a constant or moved a store, stays as it is. Every note is taken out.

use crate::quick::HashMap;

use crate::ast::BinaryOp;
use crate::choices::ways_on;
use crate::few::Few;
use crate::ir::*;
use crate::opt::mem_size_bytes;

/// The most bytes a register holds.
const REGISTER: usize = 32;

/// The lanes of one register, and what every one of them is.
struct Node {
    lanes: Vec<VReg>,
    tree: Tree,
}

/// What a block's groups have made so far: the register that holds some lanes, which a later group
/// of the block made from the same ones uses, and every value lanes were made of.
#[derive(Default)]
struct Made {
    registers: HashMap<Vec<VReg>, VReg>,
    parts: Vec<VReg>,
}

/// What a lane's value is made of, the same in every lane.
enum Tree {
    /// A register an earlier group of the block made, which holds these lanes.
    Made(VReg),
    /// One value standing for every lane.
    Splat(VReg),
    /// The neighbouring elements from `base + offset`.
    Load { base: Sum, offset: i64 },
    /// Elements of the `window` from `base + offset`, in another order: lane `i` is `picks[i]`.
    Pick { base: Sum, offset: i64, window: usize, picks: [u8; 4] },
    Op(BinaryOp, Box<Node>, Box<Node>),
    /// One of the processor's operations of `std.math`, on its operands' lanes.
    Math(MathOp, Vec<Node>),
    /// `yes` where `lhs op rhs` holds and `no` where it does not: `[lhs, rhs, yes, no]`.
    Choose(BinaryOp, Vec<Node>),
}

/// The operations of `std.math` worked on lanes, and how many operands each has.
fn on_lanes(op: MathOp) -> bool {
    matches!(op, MathOp::Min | MathOp::Max | MathOp::Sqrt | MathOp::Abs | MathOp::Floor | MathOp::Ceil | MathOp::Trunc | MathOp::Even | MathOp::Fma)
}

/// Work the groups of `f` in registers where they are still whole, and take out every note. Whether
/// any was.
pub(crate) fn widen(f: &mut IrFn) -> bool {
    if !f.blocks.iter().any(|b| b.instrs.iter().any(|i| matches!(i, Instr::Lanes { .. }))) {
        return false;
    }
    let mut any = false;
    let mut all = All::of(f);
    for bi in 0..f.blocks.len() {
        let mut made = Made::default();
        while let Some(at) = f.blocks[bi].instrs.iter().position(|i| matches!(i, Instr::Lanes { .. })) {
            let Instr::Lanes { vals } = f.blocks[bi].instrs.remove(at) else { unreachable!() };
            let before: Vec<VReg> = f.blocks[bi].instrs.iter().filter_map(crate::codegen::emit::instr_def).collect();
            if widen_group(f, bi, at, &vals, &all, &mut made) || widen_mask(f, bi, at, &vals, &all, &mut made) {
                any = true;
                all.block_changed(f, bi, &before);
                debug_assert!(all.is_as_made_again(f));
            }
        }
    }
    any
}

/// The values an address is the sum of, in order; with a constant it is where an element is.
type Sum = Vec<VReg>;

/// The sums and constant additions of whole numbers in `f` that are each a value's one definition:
/// such a value is the same wherever it is read, so that two addresses made of the same ones and
/// constants a step apart are a step apart.
///
/// A sum may be of a value defined more than once, as a pointer stepped through a loop is, where
/// nothing defines it again on the way from the sum to the group (`steady`): every lane reads it
/// then as the sum did.
fn sums<'a>(f: &IrFn, all: &'a All, bi: usize, end: usize) -> Sums<'a> {
    let mut loose = HashMap::default();
    if !all.loose.is_empty() {
        let mut preds = vec![Few::new(); f.blocks.len()];
        for b in &f.blocks {
            for s in ways_on(&b.term) {
                preds[s].push(b.id);
            }
        }
        for (dst, b, ins) in &all.loose {
            let k = f.blocks[*b].instrs.iter().position(|i| crate::codegen::emit::instr_def(i) == Some(*dst)).expect("it is defined there");
            let still = |v: VReg| all.defs[v] <= 1 || steady(f, &preds, v, (*b, k), (bi, end));
            let holds = match *ins {
                Instr::AddImm { src, .. } => still(src),
                Instr::BinOp { lhs, rhs, .. } => still(lhs) && still(rhs),
                _ => false,
            };
            if holds {
                loose.insert(*dst, ins.clone());
            }
        }
    }
    Sums { fixed: &all.fixed, loose }
}

struct Sums<'a> {
    fixed: &'a HashMap<VReg, Instr>,
    loose: HashMap<VReg, Instr>,
}

impl Sums<'_> {
    fn get(&self, v: &VReg) -> Option<&Instr> {
        self.fixed.get(v).or_else(|| self.loose.get(v))
    }
}

/// What is known of a whole function, kept from group to group.
struct All {
    defs: Vec<usize>,
    /// The sums of values that are each defined once, and those of values that are not.
    fixed: HashMap<VReg, Instr>,
    loose: Vec<(VReg, BlockId, Instr)>,
}

impl All {
    /// Whether what was kept says what counting everything again would.
    fn is_as_made_again(&self, f: &IrFn) -> bool {
        let again = All::of(f);
        let key = |l: &(VReg, BlockId, Instr)| (l.0, l.1);
        let (mut a, mut b): (Vec<_>, Vec<_>) = (self.loose.iter().map(key).collect(), again.loose.iter().map(key).collect());
        a.sort_unstable();
        b.sort_unstable();
        self.defs == again.defs && a == b && self.fixed.len() == again.fixed.len() && again.fixed.keys().all(|v| self.fixed.contains_key(v))
    }

    fn of(f: &IrFn) -> All {
        let mut all = All { defs: crate::opt::count_defs(f), fixed: HashMap::default(), loose: Vec::new() };
        for b in &f.blocks {
            all.take(b);
        }
        all
    }

    fn take(&mut self, b: &crate::ir::BasicBlock) {
        for ins in &b.instrs {
            let (dst, once) = match *ins {
                Instr::AddImm { dst, src, .. } => (dst, self.defs[src] <= 1),
                Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } => (dst, self.defs[lhs] <= 1 && self.defs[rhs] <= 1),
                _ => continue,
            };
            if self.defs[dst] != 1 {
                continue;
            }
            if once {
                self.fixed.insert(dst, ins.clone());
            } else {
                self.loose.push((dst, b.id, ins.clone()));
            }
        }
    }

    /// Block `bi` was changed; `before` is what it defined.
    fn block_changed(&mut self, f: &IrFn, bi: usize, before: &[VReg]) {
        let old = self.defs.len();
        self.defs.resize(f.vreg_types.len(), 0);
        let mut touched: HashMap<VReg, usize> = HashMap::default();
        for &d in before {
            touched.entry(d).or_insert(self.defs[d]);
            self.defs[d] -= 1;
            self.fixed.remove(&d);
        }
        for d in f.blocks[bi].instrs.iter().filter_map(crate::codegen::emit::instr_def) {
            if d < old {
                touched.entry(d).or_insert(self.defs[d]);
            }
            self.defs[d] += 1;
        }
        // A value defined more than once that is not now, or the other way: what is said of others may change.
        if touched.iter().any(|(&d, &n)| (n <= 1) != (self.defs[d] <= 1)) {
            *self = All::of(f);
            return;
        }
        self.loose.retain(|l| l.1 != bi);
        self.take(&f.blocks[bi]);
    }
}

/// Whether `v` keeps the value it has at `from` (a block and a place in it) until `to`: nothing
/// defines it after `from` in its block, before `to` in the group's, or in a block on a way between
/// them that does not go round through `from`'s block, where the sum is made again.
fn steady(f: &IrFn, preds: &[Few], v: VReg, from: (BlockId, usize), to: (BlockId, usize)) -> bool {
    let defines = |b: BlockId, range: std::ops::Range<usize>| f.blocks[b].instrs[range].iter().any(|i| crate::codegen::emit::instr_def(i) == Some(v));
    let (a, at) = from;
    let (g, end) = to;
    if a == g {
        return at < end && !defines(g, at..end);
    }
    if defines(a, at..f.blocks[a].instrs.len()) || defines(g, 0..end) {
        return false;
    }
    // Forward from `a`, and back from `g`, neither through `a`: the blocks between them.
    let walk = |start: Few, next: &dyn Fn(BlockId) -> Few| {
        let mut seen = vec![false; f.blocks.len()];
        let mut left: Vec<BlockId> = start.to_vec();
        while let Some(b) = left.pop() {
            if b == a || seen[b] {
                continue;
            }
            seen[b] = true;
            left.extend(next(b));
        }
        seen
    };
    let ahead = walk(ways_on(&f.blocks[a].term), &|b| ways_on(&f.blocks[b].term));
    let behind = walk([g].into_iter().collect(), &|b| preds[b].clone());
    if !ahead[g] {
        return false;
    }
    (0..f.blocks.len()).all(|b| b == g || !(ahead[b] && behind[b]) || !defines(b, 0..f.blocks[b].instrs.len()))
}

/// Where `addr` points: the values it is the sum of, and a constant added to them.
fn base_of(sums: &Sums, addr: VReg) -> (Sum, i64) {
    let mut terms = Vec::new();
    let mut offset = 0i64;
    let mut left = vec![addr];
    while let Some(v) = left.pop() {
        match sums.get(&v) {
            Some(&Instr::AddImm { src, imm, .. }) => {
                offset += imm;
                left.push(src);
            }
            Some(&Instr::BinOp { lhs, rhs, .. }) => {
                left.push(lhs);
                left.push(rhs);
            }
            _ => terms.push(v),
        }
    }
    terms.sort_unstable();
    (terms, offset)
}

fn widen_group(f: &mut IrFn, bi: usize, end: usize, vals: &[VReg], all: &All, made: &mut Made) -> bool {
    let defs = &all.defs[..];
    let n_v = f.vreg_types.len();
    if vals.len() < 2 || vals.iter().any(|&v| v >= n_v || defs[v] != 1) {
        return false;
    }
    let single = match f.vreg_types[vals[0]] {
        IrTy::F32 => true,
        IrTy::F64 => false,
        _ => return false,
    };
    let size = if single { 4 } else { 8 };
    let sums = sums(f, all, bi, end);
    let instrs = &f.blocks[bi].instrs;
    let mut def_at: HashMap<VReg, usize> = HashMap::default();
    for (k, ins) in instrs.iter().enumerate() {
        if let Some(d) = crate::codegen::emit::instr_def(ins)
            && defs[d] == 1
        {
            def_at.insert(d, k);
        }
    }
    // Each lane's store, the elements' places side by side.
    let mut stores = Vec::with_capacity(vals.len());
    for &v in vals {
        let found: Vec<usize> = (0..instrs.len()).filter(|&k| matches!(instrs[k], Instr::Store { val, .. } if val == v)).collect();
        let [k] = found[..] else { return false };
        let Instr::Store { addr, size: s, .. } = instrs[k] else { unreachable!() };
        if s != if single { MemSize::F32 } else { MemSize::F64 } {
            return false;
        }
        stores.push((k, base_of(&sums, addr)));
    }
    let (base, first) = stores[0].1.clone();
    if stores.iter().enumerate().any(|(i, (_, (b, o)))| *b != base || *o != first + (i * size) as i64) {
        return false;
    }
    // Every register of the group is worked out before the first of its stores, as the lowering works
    // out every element of a short array before it writes any (`each_element`): what is read may lie
    // over what is written, a few elements along. A longer array is read element for element where it
    // is written or somewhere else (`elements_stay_put`), so that the same order does for it.
    let theirs: Vec<usize> = stores.iter().map(|s| s.0).collect();
    let before = *theirs.iter().min().unwrap();
    let writes = |k: usize| match instrs[k] {
        Instr::Store { .. } => !theirs.contains(&k),
        Instr::MemCopy { .. }
        | Instr::MemZero { .. }
        | Instr::Call { .. }
        | Instr::CallExtern { .. }
        | Instr::CallIndirect { .. }
        | Instr::Intrinsic { .. }
        | Instr::WideStore { .. } => true,
        _ => false,
    };
    let per = REGISTER / size;
    let mut edits: Vec<Register> = Vec::new();
    let mut from = before;
    let mut made_of: Vec<VReg> = vals.to_vec();
    for c in (0..vals.len()).step_by(per) {
        let lanes = &vals[c..(c + per).min(vals.len())];
        if lanes.len() < 2 {
            continue;
        }
        let Some(tree) = shape(instrs, &def_at, &sums, lanes, single, made) else { continue };
        let ks: Vec<usize> = theirs[c..c + lanes.len()].to_vec();
        let last = *ks.iter().max().unwrap();
        // From the first thing the lanes do to their last store nothing but the group writes memory.
        let mut own = lanes.to_vec();
        parts(&tree, instrs, &def_at, &mut own);
        let start = own.iter().filter_map(|v| def_at.get(v).copied()).min().unwrap_or(before).min(before);
        if (start..last).any(writes) {
            continue;
        }
        // What the register is made from is there before the first store, and is what each lane read:
        // a value defined more than once is not defined again among them.
        let mut leaves = base.clone();
        leaves_of(&tree, &mut leaves);
        let ready = |v: VReg| {
            let mut at = (0..end.min(instrs.len())).filter(|&k| crate::codegen::emit::instr_def(&instrs[k]) == Some(v));
            if defs[v] <= 1 { at.all(|k| k < before) } else { at.all(|k| k < start) }
        };
        if !leaves.into_iter().all(ready) {
            continue;
        }
        made_of.extend(own);
        from = from.min(start);
        edits.push(Register { ks, last, tree, offset: first + (c * size) as i64, lanes: lanes.len() });
    }
    if edits.is_empty() {
        return false;
    }
    // What the lanes were made of, which nothing may use once their stores are gone.
    for &k in &theirs {
        if let Instr::Store { addr, .. } = instrs[k] {
            made_of.push(addr);
        }
    }
    let near = touched(instrs, &sums, from, edits.iter().map(|e| e.last).max().unwrap());
    let mut ahead = Vec::new();
    let mut loaded = HashMap::default();
    let mut put: HashMap<usize, Vec<Instr>> = HashMap::default();
    let mut gone: Vec<usize> = Vec::new();
    for e in &edits {
        let ty = IrTy::Wide { single, n: e.lanes as u8 };
        let bytes = e.lanes * size;
        let val = write(f, &e.tree, ty, bytes, &mut ahead, &mut loaded, &near, made);
        let mut code = Vec::new();
        let addr = place(f, &base, e.offset, &mut code);
        code.push(Instr::WideStore { addr, val, bytes: bytes as u8 });
        put.insert(e.last, code);
        gone.extend(&e.ks);
    }
    let old = std::mem::take(&mut f.blocks[bi].instrs);
    let mut out = Vec::with_capacity(old.len());
    for (k, ins) in old.into_iter().enumerate() {
        if k == before {
            out.append(&mut ahead);
        }
        if let Some(code) = put.remove(&k) {
            out.extend(code);
        } else if !gone.contains(&k) {
            out.push(ins);
        }
    }
    f.blocks[bi].instrs = out;
    made.parts.extend(made_of);
    drop_unused(f, bi, &made.parts);
    true
}

/// Work a group of comparisons of floats out in registers where all that is asked of them is a number
/// with a bit for each (`bits.mask`, and `any` and `all` by way of it): the comparisons of one
/// register are one instruction and their bits another, and no `bool` is made.
fn widen_mask(f: &mut IrFn, bi: usize, end: usize, vals: &[VReg], all: &All, made: &mut Made) -> bool {
    let defs = &all.defs[..];
    let n_v = f.vreg_types.len();
    if vals.len() < 2 || vals.len() > 64 || vals.iter().any(|&v| v >= n_v || defs[v] != 1 || f.vreg_types[v] != IrTy::I64) {
        return false;
    }
    let lane_of: HashMap<VReg, usize> = vals.iter().enumerate().map(|(i, &v)| (v, i)).collect();
    let sums = sums(f, all, bi, end);
    let instrs = &f.blocks[bi].instrs;
    let mut def_at: HashMap<VReg, usize> = HashMap::default();
    for (k, ins) in instrs.iter().enumerate() {
        if let Some(d) = crate::codegen::emit::instr_def(ins)
            && defs[d] == 1
        {
            def_at.insert(d, k);
        }
    }
    let compared = |v: VReg| match def_at.get(&v).map(|&k| &instrs[k]) {
        Some(&Instr::BinOp { op, lhs, rhs, ty, .. }) if ty.is_float() && is_comparison(op) => Some((op, lhs, rhs, ty)),
        _ => None,
    };
    let Some((op, _, _, float)) = compared(vals[0]) else { return false };
    // (Two lanes that are one value have one bit between them, which the forms below do not tell.)
    if lane_of.len() != vals.len() || vals.iter().any(|&v| compared(v).is_none_or(|c| c.0 != op || c.3 != float)) {
        return false;
    }
    let single = float == IrTy::F32;
    let size = if single { 4 } else { 8 };
    let all = if vals.len() == 64 { u64::MAX } else { (1 << vals.len()) - 1 };

    // The values that are lanes' bits moved into place and joined: each lane `i` of the set at bit
    // `i + by`. The whole set at its own places is the mask.
    let mut forms: HashMap<VReg, (u64, i64)> = lane_of.iter().map(|(&v, &i)| (v, (1 << i, -(i as i64)))).collect();
    let mut masks: Vec<VReg> = Vec::new();
    loop {
        let before = forms.len();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            let (dst, form) = match *ins {
                Instr::ShlImm { dst, src, shift } => (dst, forms.get(&src).map(|&(set, by)| (set, by + shift as i64))),
                Instr::BinOp { dst, op: BinaryOp::BitOr, lhs, rhs, ty: IrTy::I64, .. } => (
                    dst,
                    match (forms.get(&lhs), forms.get(&rhs)) {
                        (Some(l), Some(r)) if l.1 == r.1 => Some((l.0 | r.0, l.1)),
                        _ => None,
                    },
                ),
                _ => continue,
            };
            if let Some(form) = form
                && defs[dst] == 1
                && forms.insert(dst, form).is_none()
                && form == (all, 0)
            {
                masks.push(dst);
            }
        }
        if forms.len() == before {
            break;
        }
    }
    if masks.is_empty() {
        return false;
    }

    // The two sides of each register's comparisons, all of them there by the last comparison.
    let last = vals.iter().map(|v| def_at[v]).max().unwrap();
    let mut made_of: Vec<VReg> = forms.keys().copied().collect();
    let mut leaves = Vec::new();
    let mut registers = Vec::new();
    for lanes in vals.chunks(REGISTER / size) {
        if lanes.len() < 2 {
            registers.push((lanes, None));
            continue;
        }
        let side = |right: bool| -> Vec<VReg> { lanes.iter().map(|&v| compared(v).map(|c| if right { c.2 } else { c.1 }).unwrap()).collect() };
        let (l, r) = (side(false), side(true));
        let (Some(a), Some(b)) = (shape(instrs, &def_at, &sums, &l, single, made), shape(instrs, &def_at, &sums, &r, single, made)) else { return false };
        for side in [&a, &b] {
            parts(side, instrs, &def_at, &mut made_of);
            leaves_of(side, &mut leaves);
        }
        registers.push((lanes, Some((a, b))));
    }
    let start = made_of.iter().filter_map(|v| def_at.get(v).copied()).min().unwrap_or(last);
    let writes = |ins: &Instr| {
        matches!(
            ins,
            Instr::Store { .. }
                | Instr::MemCopy { .. }
                | Instr::MemZero { .. }
                | Instr::Call { .. }
                | Instr::CallExtern { .. }
                | Instr::CallIndirect { .. }
                | Instr::Intrinsic { .. }
                | Instr::WideStore { .. }
        )
    };
    let steady_leaf = |v: VReg| {
        let mut at = instrs.iter().enumerate().filter(|(_, i)| crate::codegen::emit::instr_def(i) == Some(v)).map(|(k, _)| k);
        if defs[v] <= 1 { at.all(|k| k <= last) } else { at.all(|k| k < start || k > last) }
    };
    if instrs[start..last].iter().any(writes) || !leaves.into_iter().all(steady_leaf) {
        return false;
    }

    let near = touched(instrs, &sums, start, last);
    let mut code = Vec::new();
    let mut loaded = HashMap::default();
    let mut whole: Option<VReg> = None;
    let mut first = 0u8;
    for (lanes, sides) in registers {
        let mut bits = match sides {
            Some((a, b)) => {
                let ty = IrTy::Wide { single, n: lanes.len() as u8 };
                let bytes = lanes.len() * size;
                let lhs = write(f, &a, ty, bytes, &mut code, &mut loaded, &near, made);
                let rhs = write(f, &b, ty, bytes, &mut code, &mut loaded, &near, made);
                let dst = new_value(f, IrTy::I64);
                code.push(Instr::WideMask { dst, op, lhs, rhs, ty });
                if bytes == 16 || bytes == 32 {
                    dst
                } else {
                    // A lane with no element in it holds whatever came.
                    let (own, kept) = (new_value(f, IrTy::I64), new_value(f, IrTy::I64));
                    code.push(Instr::ConstInt { dst: own, val: (1 << lanes.len()) - 1 });
                    code.push(Instr::BinOp { dst: kept, op: BinaryOp::BitAnd, lhs: dst, rhs: own, ty: IrTy::I64, signed: false });
                    kept
                }
            }
            None => lanes[0],
        };
        if first > 0 {
            let moved = new_value(f, IrTy::I64);
            code.push(Instr::ShlImm { dst: moved, src: bits, shift: first });
            bits = moved;
        }
        whole = Some(match whole {
            None => bits,
            Some(w) => {
                let joined = new_value(f, IrTy::I64);
                code.push(Instr::BinOp { dst: joined, op: BinaryOp::BitOr, lhs: w, rhs: bits, ty: IrTy::I64, signed: false });
                joined
            }
        });
        first += lanes.len() as u8;
    }
    let whole = whole.expect("a group has a register");
    for b in &mut f.blocks {
        for ins in &mut b.instrs {
            if let Some(d) = crate::codegen::emit::instr_def(ins)
                && masks.contains(&d)
            {
                *ins = Instr::Copy { dst: d, src: whole };
            }
        }
    }
    f.blocks[bi].instrs.splice(last + 1..last + 1, code);
    made.parts.extend(made_of);
    drop_unused(f, bi, &made.parts);
    true
}

fn is_comparison(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge | BinaryOp::Eq | BinaryOp::Ne)
}

/// One register's worth of a group: its lanes' stores and the last of them, what the lanes are, and
/// where from the group's first element they go.
struct Register {
    ks: Vec<usize>,
    last: usize,
    tree: Node,
    offset: i64,
    lanes: usize,
}

/// The bytes the block reads and writes from `start` to `last` one element at a time, by the values
/// each address is a sum of; and before that what it writes (`true`).
type Touched = Vec<(Sum, i64, i64, bool)>;

fn touched(instrs: &[Instr], sums: &Sums, start: usize, last: usize) -> Touched {
    let mut out = Vec::new();
    for (k, ins) in instrs[..=last].iter().enumerate() {
        let (addr, bytes, earlier) = match *ins {
            Instr::Load { addr, size, .. } if k >= start => (addr, mem_size_bytes(size), false),
            Instr::Store { addr, size, .. } => (addr, mem_size_bytes(size), k < start),
            Instr::WideStore { addr, bytes, .. } => (addr, bytes as i64, k < start),
            _ => continue,
        };
        let (base, at) = base_of(sums, addr);
        out.push((base, at, at + bytes, earlier));
    }
    out
}

/// Whether three elements at `base + at` may be read as four: what comes after them is read or
/// written by the group itself, so that it is there to be read. Not where the block has just written
/// them: that was as two and one, which a read of four together waits for.
fn has_room(touched: &Touched, base: &Sum, at: i64, size: i64) -> bool {
    let (from, to) = (at + 3 * size, at + 4 * size);
    touched.iter().any(|(b, f, t, earlier)| !earlier && b == base && *f <= from && *t >= to)
        && !touched.iter().any(|(b, f, t, earlier)| *earlier && b == base && *f < to && *t > at)
}

/// The values `node` is worked out from: those standing for every lane, registers made before, and
/// what its loads' places are sums of.
fn leaves_of(node: &Node, out: &mut Vec<VReg>) {
    match &node.tree {
        Tree::Splat(v) | Tree::Made(v) => out.push(*v),
        Tree::Load { base, .. } | Tree::Pick { base, .. } => out.extend(base),
        Tree::Op(_, l, r) => {
            leaves_of(l, out);
            leaves_of(r, out);
        }
        Tree::Math(_, sides) | Tree::Choose(_, sides) => sides.iter().for_each(|n| leaves_of(n, out)),
    }
}

/// Every value the lanes of `node` are made of: their arithmetic, their loads and where those read.
fn parts(node: &Node, instrs: &[Instr], def_at: &HashMap<VReg, usize>, out: &mut Vec<VReg>) {
    if matches!(node.tree, Tree::Splat(_) | Tree::Made(_)) {
        return;
    }
    out.extend_from_slice(&node.lanes);
    for v in &node.lanes {
        match instrs[def_at[v]] {
            Instr::Load { addr, .. } => out.push(addr),
            Instr::Select { cond, .. } => out.push(cond),
            _ => {}
        }
    }
    match &node.tree {
        Tree::Op(_, l, r) => {
            parts(l, instrs, def_at, out);
            parts(r, instrs, def_at, out);
        }
        Tree::Math(_, sides) | Tree::Choose(_, sides) => sides.iter().for_each(|n| parts(n, instrs, def_at, out)),
        _ => {}
    }
}

/// Take out of block `bi` what made the lanes, where nothing uses it any more: a load the lanes read
/// is kept by the pass that drops unused values, which keeps every load.
fn drop_unused(f: &mut IrFn, bi: usize, made_of: &[VReg]) {
    let ours: crate::quick::HashSet<VReg> = made_of.iter().copied().collect();
    loop {
        let mut uses = vec![0usize; f.vreg_types.len()];
        for b in &f.blocks {
            for ins in &b.instrs {
                crate::codegen::emit::for_each_use(ins, |u| uses[u] += 1);
            }
            crate::codegen::emit::for_each_term_use(&b.term, |u| uses[u] += 1);
        }
        let before = f.blocks[bi].instrs.len();
        f.blocks[bi].instrs.retain(|ins| match *ins {
            Instr::Load { dst, .. } | Instr::BinOp { dst, .. } | Instr::Math { dst, .. } | Instr::Select { dst, .. } | Instr::ShlImm { dst, .. } | Instr::AddImm { dst, .. } => {
                !ours.contains(&dst) || uses[dst] > 0
            }
            _ => true,
        });
        if f.blocks[bi].instrs.len() == before {
            return;
        }
    }
}

/// What every lane's value is, or `None` where the lanes differ.
fn shape(instrs: &[Instr], def_at: &HashMap<VReg, usize>, sums: &Sums, lanes: &[VReg], single: bool, made: &Made) -> Option<Node> {
    let tree = tree_of(instrs, def_at, sums, lanes, single, made)?;
    Some(Node { lanes: lanes.to_vec(), tree })
}

fn tree_of(instrs: &[Instr], def_at: &HashMap<VReg, usize>, sums: &Sums, lanes: &[VReg], single: bool, made: &Made) -> Option<Tree> {
    if lanes.iter().all(|&v| v == lanes[0]) {
        return Some(Tree::Splat(lanes[0]));
    }
    if let Some(&held) = made.registers.get(lanes) {
        return Some(Tree::Made(held));
    }
    let ins: Vec<&Instr> = lanes.iter().map(|v| def_at.get(v).map(|&k| &instrs[k])).collect::<Option<_>>()?;
    let float = if single { IrTy::F32 } else { IrTy::F64 };
    let size = if single { 4 } else { 8 };
    match *ins[0] {
        Instr::BinOp { op: op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div), ty, .. } if ty == float => {
            let mut l = Vec::with_capacity(lanes.len());
            let mut r = Vec::with_capacity(lanes.len());
            for i in &ins {
                let Instr::BinOp { op: o, lhs, rhs, ty: t, .. } = **i else { return None };
                if o != op || t != ty {
                    return None;
                }
                l.push(lhs);
                r.push(rhs);
            }
            Some(Tree::Op(op, Box::new(shape(instrs, def_at, sums, &l, single, made)?), Box::new(shape(instrs, def_at, sums, &r, single, made)?)))
        }
        Instr::Math { op, ty, .. } if ty == float && on_lanes(op) => {
            let mut sides = vec![Vec::with_capacity(lanes.len()); op.takes()];
            for i in &ins {
                let Instr::Math { op: o, args, ty: t, .. } = **i else { return None };
                if o != op || t != ty {
                    return None;
                }
                for (j, side) in sides.iter_mut().enumerate() {
                    side.push(args[j]);
                }
            }
            let trees = sides.iter().map(|side| shape(instrs, def_at, sums, side, single, made)).collect::<Option<Vec<_>>>()?;
            Some(Tree::Math(op, trees))
        }
        // A float chosen by a comparison of floats: `Select`'s condition is the comparison.
        Instr::Select { .. } => {
            let mut sides = vec![Vec::new(); 4];
            let mut op = None;
            for i in &ins {
                let Instr::Select { cond, yes, no, .. } = **i else { return None };
                let &k = def_at.get(&cond)?;
                let Instr::BinOp { op: o, lhs, rhs, ty: t, .. } = instrs[k] else { return None };
                if t != float || !is_comparison(o) || op.is_some_and(|p| p != o) {
                    return None;
                }
                op = Some(o);
                for (j, v) in [lhs, rhs, yes, no].into_iter().enumerate() {
                    sides[j].push(v);
                }
            }
            let trees = sides.iter().map(|side| shape(instrs, def_at, sums, side, single, made)).collect::<Option<Vec<_>>>()?;
            Some(Tree::Choose(op?, trees))
        }
        Instr::Load { size: s, .. } if s == if single { MemSize::F32 } else { MemSize::F64 } => {
            let mut at = Vec::with_capacity(lanes.len());
            for i in &ins {
                let Instr::Load { addr, size: t, .. } = **i else { return None };
                if t != s {
                    return None;
                }
                at.push(base_of(sums, addr));
            }
            let (base, offset) = at[0].clone();
            if at.iter().enumerate().all(|(i, (b, o))| *b == base && *o == offset + (i * size) as i64) {
                return Some(Tree::Load { base, offset });
            }
            // A name of several letters: elements of one array, at most four of a window of at most
            // four, picked in another order.
            let least = at.iter().map(|a| a.1).min()?;
            let most = at.iter().map(|a| a.1).max()?;
            let window = ((most - least) / size as i64 + 1) as usize;
            if lanes.len() > 4 || window > 4 || at.iter().any(|(b, o)| *b != base || (o - least) % size as i64 != 0) {
                return None;
            }
            let mut picks = [0u8; 4];
            for (i, (_, o)) in at.iter().enumerate() {
                picks[i] = ((o - least) / size as i64) as u8;
            }
            Some(Tree::Pick { base, offset: least, window, picks })
        }
        _ => None,
    }
}

fn new_value(f: &mut IrFn, ty: IrTy) -> VReg {
    f.vreg_types.push(ty);
    f.vreg_types.len() - 1
}

/// `base + offset`, as a value.
fn place(f: &mut IrFn, base: &Sum, offset: i64, code: &mut Vec<Instr>) -> VReg {
    let mut at = base[0];
    for &v in &base[1..] {
        let dst = new_value(f, IrTy::I64);
        code.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: at, rhs: v, ty: IrTy::I64, signed: false });
        at = dst;
    }
    if offset == 0 {
        return at;
    }
    let dst = new_value(f, IrTy::I64);
    code.push(Instr::AddImm { dst, src: at, imm: offset });
    dst
}

/// How many bytes a load of `bytes` of an array takes: its own, or for three elements four where the
/// fourth is there (`has_room`).
fn read_as(ty: IrTy, bytes: usize, near: &Touched, base: &Sum, at: i64) -> u8 {
    let IrTy::Wide { single, n } = ty else { unreachable!("lanes are of floats") };
    let size = if single { 4 } else { 8 };
    (if n == 3 && has_room(near, base, at, size) { 4 * size as usize } else { bytes }) as u8
}

/// The instructions that work `node` out in one register, `bytes` of each array read; `made` is told
/// which register holds its lanes.
#[allow(clippy::too_many_arguments)]
fn write(f: &mut IrFn, node: &Node, ty: IrTy, bytes: usize, code: &mut Vec<Instr>, loaded: &mut HashMap<(Sum, i64, usize), VReg>, near: &Touched, made: &mut Made) -> VReg {
    // Lanes read twice in one expression, `v * k - v` say, are worked out once.
    if let Some(&held) = made.registers.get(&node.lanes) {
        return held;
    }
    let dst = match &node.tree {
        Tree::Made(held) => return *held,
        Tree::Splat(src) => {
            let dst = new_value(f, ty);
            code.push(Instr::Splat { dst, src: *src, ty });
            // (Not told: one value may be every lane of registers of different sizes.)
            return dst;
        }
        // An array read twice in one expression is read once.
        Tree::Load { base, offset } => *loaded.entry((base.clone(), *offset, bytes)).or_insert_with(|| {
            let addr = place(f, base, *offset, code);
            let dst = new_value(f, ty);
            code.push(Instr::WideLoad { dst, addr, bytes: read_as(ty, bytes, near, base, *offset) });
            dst
        }),
        Tree::Pick { base, offset, window, picks } => {
            let IrTy::Wide { single, .. } = ty else { unreachable!("lanes are of floats") };
            let size = if single { 4 } else { 8 };
            let from_ty = IrTy::Wide { single, n: *window as u8 };
            let src = *loaded.entry((base.clone(), *offset, window * size)).or_insert_with(|| {
                let addr = place(f, base, *offset, code);
                let dst = new_value(f, from_ty);
                code.push(Instr::WideLoad { dst, addr, bytes: read_as(from_ty, window * size, near, base, *offset) });
                dst
            });
            let dst = new_value(f, ty);
            code.push(Instr::Shuffle { dst, src, picks: *picks, ty });
            dst
        }
        Tree::Op(op, l, r) => {
            let lhs = write(f, l, ty, bytes, code, loaded, near, made);
            let rhs = write(f, r, ty, bytes, code, loaded, near, made);
            let dst = new_value(f, ty);
            code.push(Instr::WideOp { dst, op: *op, lhs, rhs, ty });
            dst
        }
        Tree::Choose(op, sides) => {
            let mut args = [0; 4];
            for (j, n) in sides.iter().enumerate() {
                args[j] = write(f, n, ty, bytes, code, loaded, near, made);
            }
            let dst = new_value(f, ty);
            code.push(Instr::WideSelect { dst, op: *op, args, ty });
            dst
        }
        Tree::Math(op, sides) => {
            let mut args = [0; 3];
            for (j, n) in sides.iter().enumerate() {
                args[j] = write(f, n, ty, bytes, code, loaded, near, made);
            }
            for j in sides.len()..3 {
                args[j] = args[0];
            }
            let dst = new_value(f, ty);
            code.push(Instr::WideMath { dst, op: *op, args, ty });
            dst
        }
    };
    made.registers.insert(node.lanes.clone(), dst);
    dst
}
