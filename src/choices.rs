//! A value chosen with no branch. `if a < b { m = a }` is a jump the processor has to guess, and a
//! wrong guess costs it fifteen to twenty cycles; as a choice it costs one or two, whatever comes.
//! Where the guess is always right the choice is as fast, so a simple `if` becomes one by this rule
//! (Go's, `branchelim.go`):
//!
//! - each arm is at most two instructions that can stop nothing and touch no memory, since both are
//!   then worked out every time;
//! - what is chosen takes no part in the address of a load: a processor that guesses starts such a
//!   load early, and a choice makes it wait;
//! - where what is chosen is a running total, or that with something added, the choice is put on what
//!   is added (0 or the thing), so that the next turn of the loop does not wait for it.
//!
//! It is the last thing done to a function's blocks: no other pass sees a `Select`.

use crate::quick::{HashMap, HashSet};

use crate::ast::{BinaryOp, UnaryOp};
use crate::codegen::emit::{count_uses, for_each_term_use, for_each_use, instr_def};
use crate::few::Few;
use crate::ir::{BlockId, Instr, IrFn, IrTy, MathOp, Terminator, VReg};
use crate::opt::{remap_def_and_slot, remap_uses};

/// The most instructions an arm may have.
const ARM: usize = 2;

/// How many instructions before a test are taken as working out what it compares.
const FEEDING: usize = 6;

/// Make choices of `f`'s branches where they should be: whether any was made.
pub(crate) fn form_choices(f: &mut IrFn) -> bool {
    if !f.blocks.iter().any(|b| matches!(b.term, Terminator::Branch { .. })) {
        // What an earlier pass chose is looked at again all the same.
        and_or(f);
        return false;
    }
    let place: HashMap<BlockId, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let mut into = vec![0usize; f.blocks.len()];
    for b in &f.blocks {
        for t in ways_on(&b.term) {
            into[place[&t]] += 1;
        }
    }
    let uses = count_uses(f);
    for b in &mut f.blocks {
        comparison_last(b, &uses);
    }
    // A truth cut to a byte is the same truth.
    let truths = truths(f);
    let mut cut = false;
    for ins in f.blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        if let Instr::Trunc { dst, src, size: crate::ir::MemSize::B1, signed: false } = *ins
            && truths.contains(&src)
        {
            *ins = Instr::Copy { dst, src };
            cut = true;
        }
    }
    let known = Known { addresses: load_addresses(f), uses, truths };
    // An `if` inside another may become a choice, which the outer one can then take as part of an
    // arm. Blocks mostly stand outer first.
    let mut any = cut;
    for _ in 0..2 {
        let mut changed = false;
        for at in (0..f.blocks.len()).rev() {
            changed |= choose(f, &place, &mut into, &known, at);
        }
        if !changed {
            break;
        }
        any = true;
    }
    and_or(f);
    any
}

/// Put the comparison a branch goes by last in its block, where it is the branch's alone and what
/// follows it only reads (`math.select(cmp.lt(a, b), x, y)` loads `x` and `y` after comparing): a
/// float is chosen by the comparison just before the choice (`choose`), and the arms' values were
/// read from memory before it as they would be after it.
fn comparison_last(b: &mut crate::ir::BasicBlock, uses: &[usize]) {
    let Terminator::Branch { cond, .. } = b.term else { return };
    let Some(k) = b.instrs.iter().rposition(|i| instr_def(i) == Some(cond)) else { return };
    let Instr::BinOp { op, lhs, rhs, .. } = b.instrs[k] else { return };
    if !is_comparison(op) || uses[cond] != 1 || b.instrs[k + 1..].iter().all(Instr::is_mark) {
        return;
    }
    let quiet = b.instrs[k + 1..].iter().all(|i| {
        matches!(i, Instr::Load { .. } | Instr::AddImm { .. } | Instr::ConstFloat { .. } | Instr::ConstInt { .. } | Instr::Pos { .. } | Instr::Lanes { .. } | Instr::Below { .. })
            && instr_def(i).is_none_or(|d| d != lhs && d != rhs && d != cond)
    });
    if quiet {
        let test = b.instrs.remove(k);
        b.instrs.push(test);
    }
}

/// `c ? 0 : 1` is the opposite of the comparison `c`, which is written so where nothing else reads it.
/// (Of floats only `==` and `!=` have one, since a NaN is neither less nor not less.)
fn turned_answers(b: &mut crate::ir::BasicBlock, uses: &[usize]) {
    let mut constant: HashMap<VReg, i64> = HashMap::default();
    for k in 0..b.instrs.len() {
        if let Instr::Select { cond, yes, no, .. } = b.instrs[k]
            && let (Some(0), Some(1)) = (constant.get(&yes), constant.get(&no))
            && uses[cond] == 1
            && let Some(at) = b.instrs[..k].iter().rposition(|i| instr_def(i) == Some(cond))
            && let Instr::BinOp { op, ty, .. } = &mut b.instrs[at]
            && is_comparison(*op)
            && (*ty == IrTy::I64 || matches!((&ty, &op), (IrTy::F32 | IrTy::F64, BinaryOp::Eq | BinaryOp::Ne)))
        {
            *op = opposite(*op);
            let Instr::Select { yes, no, .. } = &mut b.instrs[k] else { unreachable!("the choice") };
            std::mem::swap(yes, no);
        }
        if let Some(d) = instr_def(&b.instrs[k]) {
            match b.instrs[k] {
                Instr::ConstInt { val, .. } => constant.insert(d, val),
                _ => constant.remove(&d),
            };
        }
    }
}

/// A choice between two answers that are 1 or 0, where one way gives what settled it, is what `&&` and
/// `||` make: `c ? x : c` (or `c ? x : 0`) is `c & x`, and `c ? c : x` (or `c ? 1 : x`) is `c | x`. No
/// comparison is then made a value only to be tested again.
fn and_or(f: &mut IrFn) {
    let truths = truths(f);
    let uses = count_uses(f);
    for b in &mut f.blocks {
        turned_answers(b, &uses);
        // What each value holds where it was last written in this block, if a constant, and what it is
        // a copy of.
        let mut constant: HashMap<VReg, i64> = HashMap::default();
        let mut copy_of: HashMap<VReg, VReg> = HashMap::default();
        // All that has been copied: most values are not, and are not looked for among those that are.
        let mut copied: HashSet<VReg> = HashSet::default();
        let written = |copy_of: &mut HashMap<VReg, VReg>, copied: &mut HashSet<VReg>, d: VReg| {
            if copied.remove(&d) {
                copy_of.retain(|_, &mut v| v != d);
            }
            copy_of.remove(&d);
        };
        for ins in &mut b.instrs {
            if let Instr::Select { dst, cond, yes, no } = *ins
                && f.vreg_types[dst] == IrTy::I64
                && truths.contains(&cond)
            {
                let is = |v: VReg| copy_of.get(&v).copied().unwrap_or(v);
                let (yes, no) = (if is(yes) == is(cond) { cond } else { yes }, if is(no) == is(cond) { cond } else { no });
                if let (Some(1), Some(0)) = (constant.get(&yes), constant.get(&no)) {
                    *ins = Instr::Copy { dst, src: cond };
                    written(&mut copy_of, &mut copied, dst);
                    constant.remove(&dst);
                    let to = copy_of.get(&cond).copied().unwrap_or(cond);
                    copied.insert(to);
                    copy_of.insert(dst, to);
                    continue;
                }
                let found = match (constant.get(&yes), constant.get(&no)) {
                    _ if no == cond && truths.contains(&yes) => Some((BinaryOp::BitAnd, yes)),
                    _ if yes == cond && truths.contains(&no) => Some((BinaryOp::BitOr, no)),
                    (_, Some(0)) if truths.contains(&yes) => Some((BinaryOp::BitAnd, yes)),
                    (Some(1), _) if truths.contains(&no) => Some((BinaryOp::BitOr, no)),
                    _ => None,
                };
                if let Some((op, other)) = found {
                    *ins = Instr::BinOp { dst, op, lhs: cond, rhs: other, ty: IrTy::I64, signed: false };
                }
            }
            if let Some(d) = instr_def(ins) {
                constant.remove(&d);
                written(&mut copy_of, &mut copied, d);
            }
            match *ins {
                Instr::ConstInt { dst, val } => {
                    constant.insert(dst, val);
                }
                Instr::Copy { dst, src } => {
                    let to = copy_of.get(&src).copied().unwrap_or(src);
                    copied.insert(to);
                    copy_of.insert(dst, to);
                }
                _ => {}
            }
        }
    }
}

/// What is known of a function's values before any choice is made.
struct Known {
    /// Every value some load's address is worked out from.
    addresses: HashSet<VReg>,
    /// How many times each is read.
    uses: Vec<usize>,
    /// Those that are 1 or 0 and nothing else.
    truths: HashSet<VReg>,
}

/// The values that are only ever 1 or 0: the answer of a comparison, and what is one of those in
/// every place it is written.
fn truths(f: &IrFn) -> HashSet<VReg> {
    let mut out: HashSet<VReg> = HashSet::default();
    let mut not: HashSet<VReg> = f.params.iter().map(|&(p, _)| p).collect();
    let mut copied: Vec<(VReg, VReg)> = Vec::new();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        let Some(d) = instr_def(ins) else { continue };
        match *ins {
            Instr::BinOp { op, .. } if is_comparison(op) => {}
            Instr::Math { op, .. } if op.asks() => {}
            Instr::UnOp { op: UnaryOp::Not, .. } | Instr::ConstInt { val: 0 | 1, .. } => {}
            // A truth cut to a byte is the same truth.
            Instr::Copy { src, .. } | Instr::Trunc { src, size: crate::ir::MemSize::B1, signed: false, .. } => copied.push((d, src)),
            _ => {
                not.insert(d);
            }
        }
        out.insert(d);
    }
    // What is copied from one that is not is not either.
    loop {
        let known = not.len();
        for &(d, src) in &copied {
            if not.contains(&src) || !out.contains(&src) {
                not.insert(d);
            }
        }
        if not.len() == known {
            break;
        }
    }
    out.retain(|v| !not.contains(v));
    out
}

/// The blocks a block's end goes on to.
pub(crate) fn ways_on(term: &Terminator) -> Few {
    match term {
        Terminator::Jump(t) => [*t].into_iter().collect(),
        Terminator::Branch { then_bb, else_bb, .. } => [*then_bb, *else_bb].into_iter().collect(),
        Terminator::Switch { targets, default, .. } => targets.iter().chain([default]).copied().collect(),
        Terminator::None | Terminator::Ret(_) | Terminator::TailCall { .. } => Few::new(),
    }
}

/// What is loaded to be stored somewhere else and for nothing more: nobody waits for it, so where it is
/// loaded from may be chosen.
struct Moved {
    values: HashSet<VReg>,
    /// Addresses in this function's own slots: what is put there is read again soon.
    local: HashSet<VReg>,
}

fn only_moved(f: &IrFn) -> Moved {
    let mut out = Moved { values: HashSet::default(), local: HashSet::default() };
    let all = || f.blocks.iter().flat_map(|b| &b.instrs);
    loop {
        let before = out.local.len();
        for ins in all() {
            match *ins {
                Instr::SlotAddr { dst, .. } => {
                    out.local.insert(dst);
                }
                Instr::AddImm { dst, src, .. } | Instr::Copy { dst, src } if out.local.contains(&src) => {
                    out.local.insert(dst);
                }
                Instr::BinOp { dst, lhs, rhs, .. } if out.local.contains(&lhs) || out.local.contains(&rhs) => {
                    out.local.insert(dst);
                }
                _ => {}
            }
        }
        if out.local.len() == before {
            break;
        }
    }
    let mut waited: HashSet<VReg> = HashSet::default();
    for b in &f.blocks {
        for ins in &b.instrs {
            match *ins {
                Instr::Load { dst, .. } => {
                    out.values.insert(dst);
                }
                Instr::Store { addr, val, .. } if !out.local.contains(&addr) => {
                    waited.insert(addr);
                    let _ = val;
                    continue;
                }
                _ => {}
            }
            for_each_use(ins, |u| {
                waited.insert(u);
            });
        }
        for_each_term_use(&b.term, |u| {
            waited.insert(u);
        });
    }
    out.values.retain(|v| !waited.contains(v));
    out
}

fn load_addresses(f: &IrFn) -> HashSet<VReg> {
    let mut made_from: HashMap<VReg, Vec<VReg>> = HashMap::default();
    let mut left: Vec<VReg> = Vec::new();
    let moved = only_moved(f);
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        match ins {
            Instr::Load { dst, addr, .. } if !moved.values.contains(dst) => left.push(*addr),
            Instr::MemCopy { dst, src, .. } if moved.local.contains(dst) => left.push(*src),
            _ => {}
        }
        // What is loaded is not worked out from its address.
        if let Some(d) = instr_def(ins)
            && !matches!(ins, Instr::Load { .. } | Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. })
        {
            let from = made_from.entry(d).or_default();
            for_each_use(ins, |u| {
                if f.vreg_types[u] == IrTy::I64 {
                    from.push(u);
                }
            });
        }
    }
    let mut out = HashSet::default();
    while let Some(v) = left.pop() {
        if out.insert(v)
            && let Some(from) = made_from.get(&v)
        {
            left.extend(from);
        }
    }
    out
}

/// Whether `ins` can be carried out where it would not have been: it stops nothing, touches no
/// memory, and takes a cycle or a few.
fn harmless(ins: &Instr) -> bool {
    match ins {
        Instr::Pos { .. }
        | Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::Copy { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::SlotAddr { .. }
        | Instr::AddImm { .. }
        | Instr::MulImm { .. }
        | Instr::ShlImm { .. }
        | Instr::ShrImm { .. }
        | Instr::FloatCast { .. }
        | Instr::Select { .. }
        | Instr::Trunc { .. } => true,
        Instr::IntToFloat { signed, .. } => *signed,
        Instr::UnOp { .. } => true,
        Instr::Math { op, .. } => !matches!(op, MathOp::Sqrt | MathOp::DivWide),
        Instr::BinOp { op, .. } => !matches!(op, BinaryOp::Div | BinaryOp::Mod),
        _ => false,
    }
}

/// Where an arm goes when it is done.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Goes(BlockId),
    Returns(VReg, IrTy),
}

/// The arm starting at `to`: its instructions without their marks, and how it ends. An arm is a
/// block entered from one place alone (or one that returns, which may be written again here) and
/// simple enough to be carried out whichever way is taken.
fn arm(f: &IrFn, place: &HashMap<BlockId, usize>, into: &[usize], to: BlockId, cond: VReg) -> Option<(Vec<Instr>, End)> {
    let b = &f.blocks[place[&to]];
    let end = match b.term {
        Terminator::Jump(after) if into[place[&to]] == 1 && after != to => End::Goes(after),
        Terminator::Ret(Some((v, ty))) if v != cond => End::Returns(v, ty),
        _ => return None,
    };
    let mut out: Vec<Instr> = Vec::new();
    for ins in &b.instrs {
        if ins.is_mark() {
            continue;
        }
        let mut reads_cond = false;
        for_each_use(ins, |u| reads_cond |= u == cond);
        if !harmless(ins) || reads_cond || instr_def(ins) == Some(cond) {
            return None;
        }
        out.push(ins.clone());
    }
    // A constant or a copy is no work: it is what is chosen.
    let work = out.iter().filter(|i| !matches!(i, Instr::ConstInt { .. } | Instr::ConstFloat { .. } | Instr::Copy { .. })).count();
    (work <= ARM && out.len() <= 3 * ARM).then_some((out, end))
}

/// Whether `v` is how far a search has got that halves a length, moved on by the half in `arm` or not:
///
/// ```text
/// loop len > 1 {
///     let half = len >> 1
///     if items[lo + half - 1] < key { lo += half }
///     len -= half
/// }
/// ```
///
/// It turns as often whatever is found, and the next load waits for nothing but this one. A jump here is
/// guessed wrong every other time, which costs more than the wait. (Where both ends of what is left are
/// moved, the wait is for both and for how many turns there are, and the jump stays.)
fn of_a_halving_search(f: &IrFn, at: usize, cond: VReg, v: VReg, arm: &[Instr]) -> bool {
    let code = &f.blocks[at].instrs;
    let made = |x: VReg| arm.iter().rev().chain(code.iter().rev()).find(|i| instr_def(i) == Some(x));
    let sum = match made(v) {
        Some(&Instr::Copy { src, .. }) => made(src),
        other => other,
    };
    let Some(&Instr::BinOp { op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. }) = sum else { return false };
    let half = if lhs == v { rhs } else if rhs == v { lhs } else { return false };
    let Some(&Instr::ShrImm { src: len, shift: 1, .. }) = made(half) else { return false };
    // The length is less the half in the next turn, and says whether there is one.
    let all = || f.blocks.iter().flat_map(|b| &b.instrs);
    let less = all().any(|i| match *i {
        Instr::BinOp { dst, op: BinaryOp::Sub, lhs, rhs, .. } if (lhs, rhs) == (len, half) => {
            dst == len || all().any(|c| matches!(*c, Instr::Copy { dst: to, src } if (to, src) == (len, dst)))
        }
        _ => false,
    });
    let asks = |c: VReg| all().any(|i| matches!(*i, Instr::BinOp { dst, op, lhs, rhs, .. } if dst == c && is_comparison(op) && (lhs == len) != (rhs == len)));
    if !less || !f.blocks.iter().any(|b| matches!(b.term, Terminator::Branch { cond, .. } if asks(cond))) {
        return false;
    }
    // What decides was loaded in this turn.
    let mut from: HashSet<VReg> = HashSet::from_iter([cond]);
    code.iter().rev().any(|i| {
        let made = instr_def(i).is_some_and(|d| from.contains(&d));
        if made {
            for_each_use(i, |u| {
                from.insert(u);
            });
        }
        made && matches!(i, Instr::Load { .. })
    })
}

/// How many blocks are looked through for a use of a value before it is taken to have one.
const FAR: usize = 400;

/// Whether `v` may be read before it is written, starting at block `from`.
pub(crate) fn read_from(f: &IrFn, place: &HashMap<BlockId, usize>, from: BlockId, v: VReg) -> bool {
    let mut seen = HashSet::default();
    let mut left = vec![from];
    'blocks: while let Some(b) = left.pop() {
        if !seen.insert(b) {
            continue;
        }
        if seen.len() > FAR {
            return true;
        }
        let b = &f.blocks[place[&b]];
        for ins in &b.instrs {
            let mut reads = false;
            for_each_use(ins, |u| reads |= u == v);
            if reads {
                return true;
            }
            if instr_def(ins) == Some(v) {
                continue 'blocks;
            }
        }
        let mut reads = false;
        for_each_term_use(&b.term, |u| reads |= u == v);
        if reads {
            return true;
        }
        left.extend(ways_on(&b.term));
    }
    false
}

/// What the arm does to a value it changes in one step, from what the value was before: a running
/// total, and what is added to it.
#[derive(Clone, Copy)]
enum Step {
    Constant(i64),
    /// Each leaves a number as it is when done with nothing: 0, and for a float `-0.0` added or
    /// `0.0` taken away.
    By(BinaryOp, VReg),
}

/// One arm, worked out before the test into values of its own.
#[derive(Default)]
struct Worked {
    /// The value now in place of each one the arm writes.
    now: HashMap<VReg, VReg>,
    /// Those made in one step from a value as it was before the `if`: which, and the step.
    step: HashMap<VReg, (VReg, Step)>,
}

impl Worked {
    /// What the arm does to `v` in one step, if that is all it does to it.
    fn step_of(&self, v: VReg) -> Option<Step> {
        self.now.get(&v).and_then(|made| self.step.get(made)).filter(|(from, _)| *from == v).map(|&(_, s)| s)
    }
}

/// Turn the branch at the end of block `at` into choices, if it is one that should be.
fn choose(f: &mut IrFn, place: &HashMap<BlockId, usize>, into: &mut [usize], known: &Known, at: usize) -> bool {
    let Terminator::Branch { cond, then_bb, else_bb } = f.blocks[at].term else { return false };
    if then_bb == else_bb {
        return false;
    }
    // Both arms, or one and the way past it.
    let mut chosen: Vec<VReg> = Vec::new();
    let mut returned = None;
    let (yes, no, after) = match (arm(f, place, into, then_bb, cond), arm(f, place, into, else_bb, cond)) {
        // What the function returns is chosen, and the return is made here.
        (Some((mut y, End::Returns(a, ty))), Some((mut n, End::Returns(b, _)))) => {
            f.vreg_types.push(ty);
            let answer = f.vreg_types.len() - 1;
            y.push(Instr::Copy { dst: answer, src: a });
            n.push(Instr::Copy { dst: answer, src: b });
            chosen.push(answer);
            returned = Some((answer, ty));
            (Some(y), Some(n), then_bb)
        }
        (Some((y, End::Goes(a))), Some((n, End::Goes(b)))) if a == b => (Some(y), Some(n), a),
        (Some((y, End::Goes(a))), _) if a == else_bb => (Some(y), None, a),
        (_, Some((n, End::Goes(b)))) if b == then_bb => (None, Some(n), b),
        _ => return false,
    };
    if after == f.blocks[at].id {
        return false;
    }
    // 1 on one way and 0 on the other is the comparison's own answer, made a number: nothing is chosen,
    // and it was not a jump where it was written.
    let set = |arm: &Option<Vec<Instr>>, v: VReg| arm.iter().flatten().rev().find(|i| instr_def(i) == Some(v)).cloned();
    let answer = |v: VReg| {
        let ways = [set(&yes, v), set(&no, v)].map(|i| if let Some(Instr::ConstInt { val, .. }) = i { Some(val) } else { None });
        matches!(ways, [Some(1), Some(0)] | [Some(0), Some(1)])
    };
    // Whether a value that goes to say where the next load is may be chosen all the same.
    let may = |v: VReg| answer(v) || [&yes, &no].into_iter().flatten().any(|arm| of_a_halving_search(f, at, cond, v, arm));
    // What either arm writes that is read afterwards.
    for ins in yes.iter().chain(&no).flatten().take_while(|_| returned.is_none()) {
        let d = instr_def(ins).expect("what an arm may hold gives a value");
        if !chosen.contains(&d) && read_from(f, place, after, d) {
            // Two, where one arm alone has anything to do: past that a jump over them all costs less.
            if (known.addresses.contains(&d) && !may(d)) || chosen.len() == if yes.is_none() || no.is_none() { 2 } else { 1 } {
                return false;
            }
            chosen.push(d);
        }
    }
    if chosen.iter().any(|&v| known.addresses.contains(&v) && !may(v)) {
        return false;
    }
    // The comparison that decides, where it is right here: the choice is then made by what it
    // leaves, with no `bool` between. A float is chosen by a comparison of floats of its own width,
    // which leaves a mask in a register of theirs.
    let block = &f.blocks[at];
    let test = block.instrs.iter().rposition(|i| !i.is_mark());
    let test = test.filter(|&k| matches!(block.instrs[k], Instr::BinOp { dst, op, .. } if dst == cond && is_comparison(op)));
    let compared = test.map(|k| if let Instr::BinOp { ty, .. } = block.instrs[k] { ty } else { IrTy::I64 });
    // A row is chosen by its lanes (`Instr::WideSelect`), and not whole by one answer.
    if chosen.iter().any(|&v| matches!(f.vreg_types[v], IrTy::Wide { .. })) {
        return false;
    }
    let of_floats = chosen.iter().any(|&v| f.vreg_types[v].is_float());
    if of_floats && chosen.iter().any(|&v| chosen.len() > 1 || compared != Some(f.vreg_types[v])) {
        return false;
    }
    // A float's choice has a comparison to itself, whose mask goes to nothing else: where something
    // else reads this one (two equal comparisons made one), it is made again beside it.
    let (cond, test) = match test {
        Some(k) if of_floats && known.uses[cond] != 1 => {
            let mut own = f.blocks[at].instrs[k].clone();
            let Instr::BinOp { dst, .. } = &mut own else { unreachable!("a comparison") };
            f.vreg_types.push(IrTy::I64);
            *dst = f.vreg_types.len() - 1;
            let own_cond = *dst;
            f.blocks[at].instrs.push(own);
            (own_cond, Some(f.blocks[at].instrs.len() - 1))
        }
        _ => (cond, test),
    };

    let fresh = |types: &mut Vec<IrTy>, ty: IrTy| {
        types.push(ty);
        types.len() - 1
    };
    let mut before: Vec<Instr> = Vec::new();
    let mut choices: Vec<Instr> = Vec::new();
    let mut invert = false;
    let [yes, no] = [yes, no].map(|arm| work_out(&arm.unwrap_or_default(), &mut f.vreg_types, &mut before));
    let after_yes = |v: VReg| yes.now.get(&v).copied().unwrap_or(v);
    let after_no = |v: VReg| no.now.get(&v).copied().unwrap_or(v);
    for (i, &v) in chosen.iter().enumerate() {
        let ty = f.vreg_types[v];
        // A total that one way alone adds to.
        let (total, when) = match (yes.step_of(v), no.step_of(v)) {
            (Some(s), None) if after_no(v) == v => (Some(s), true),
            (None, Some(s)) if after_yes(v) == v => (Some(s), false),
            _ => (None, true),
        };
        if let (Some(step), 1) = (total, chosen.len()) {
            // Its sum is worked out after the choice now, and not before.
            let made = if when { after_yes(v) } else { after_no(v) };
            before.retain(|ins| instr_def(ins) != Some(made));
            // 1 or nothing is what the condition is as it stands.
            if let Step::Constant(c @ (1 | -1)) = step
                && known.truths.contains(&cond)
                && (when || (compared == Some(IrTy::I64) && known.uses[cond] == 1))
            {
                invert = !when;
                let op = if c == 1 { BinaryOp::Add } else { BinaryOp::Sub };
                choices.push(Instr::BinOp { dst: v, op, lhs: v, rhs: cond, ty, signed: true });
                continue;
            }
            let (op, what) = match step {
                Step::By(op, what) => (op, what),
                Step::Constant(val) => {
                    let what = fresh(&mut f.vreg_types, ty);
                    before.push(Instr::ConstInt { dst: what, val });
                    (BinaryOp::Add, what)
                }
            };
            let nothing = fresh(&mut f.vreg_types, ty);
            before.push(match ty {
                IrTy::I64 => Instr::ConstInt { dst: nothing, val: 0 },
                _ => Instr::ConstFloat { dst: nothing, val: if op == BinaryOp::Add { -0.0 } else { 0.0 } },
            });
            let part = fresh(&mut f.vreg_types, ty);
            let (yes, no) = if when { (what, nothing) } else { (nothing, what) };
            choices.push(Instr::Select { dst: part, cond, yes, no });
            choices.push(Instr::BinOp { dst: v, op, lhs: v, rhs: part, ty, signed: true });
            continue;
        }
        // A value written by the first choice that the second still reads is kept aside.
        let (mut y, mut n) = (after_yes(v), after_no(v));
        for &earlier in &chosen[..i] {
            if y == earlier || n == earlier {
                let aside = fresh(&mut f.vreg_types, ty);
                before.push(Instr::Copy { dst: aside, src: earlier });
                y = if y == earlier { aside } else { y };
                n = if n == earlier { aside } else { n };
            }
        }
        choices.push(Instr::Select { dst: v, cond, yes: y, no: n });
    }

    let block = &mut f.blocks[at];
    if invert && let Some(Instr::BinOp { op, .. }) = test.map(|k| &mut block.instrs[k]) {
        *op = opposite(*op);
    }
    // The arms go before the test, and before what is worked out for it alone where they do not read
    // it: a load or the bits of a number stay next to the comparison, which takes them in.
    let mut split = test.unwrap_or(block.instrs.len());
    let mut read: HashSet<VReg> = HashSet::default();
    for ins in &before {
        for_each_use(ins, |u| {
            read.insert(u);
        });
    }
    for _ in 0..FEEDING {
        let Some(k) = block.instrs[..split].iter().rposition(|i| !i.is_mark()) else { break };
        let feeds = matches!(
            &block.instrs[k],
            Instr::ConstInt { .. }
                | Instr::ConstFloat { .. }
                | Instr::Load { .. }
                | Instr::AddImm { .. }
                | Instr::ShlImm { .. }
                | Instr::SlotAddr { .. }
                | Instr::BinOp { op: BinaryOp::BitAnd | BinaryOp::Add, ty: IrTy::I64, .. }
        );
        if !feeds || instr_def(&block.instrs[k]).is_some_and(|d| read.contains(&d)) {
            break;
        }
        split = k;
    }
    let rest = block.instrs.split_off(split);
    block.instrs.extend(before);
    block.instrs.extend(rest);
    block.instrs.extend(choices);
    block.term = match returned {
        Some(answer) => Terminator::Ret(Some(answer)),
        None => Terminator::Jump(after),
    };
    if returned.is_none() {
        into[place[&after]] -= 1;
    }
    for to in [then_bb, else_bb] {
        if returned.is_none() && to == after {
            continue;
        }
        // A block that returns may be gone to from elsewhere too.
        let left = &mut into[place[&to]];
        *left -= 1;
        if *left == 0 {
            let gone = &mut f.blocks[place[&to]];
            gone.instrs.clear();
            gone.term = Terminator::None;
        }
    }
    true
}

fn work_out(arm: &[Instr], types: &mut Vec<IrTy>, before: &mut Vec<Instr>) -> Worked {
    let mut out = Worked::default();
    for ins in arm {
        let old = instr_def(ins).expect("what an arm may hold gives a value");
        let now = |v: VReg| out.now.get(&v).copied().unwrap_or(v);
        // A value the arm has not written yet is as it was before.
        let before_it = |v: VReg| !out.now.contains_key(&v);
        let step = match *ins {
            Instr::AddImm { src, imm, .. } if before_it(src) => Some((src, Step::Constant(imm))),
            Instr::BinOp { op: op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::BitOr | BinaryOp::BitXor), lhs, rhs, .. } if before_it(lhs) && lhs != rhs => {
                Some((lhs, Step::By(op, now(rhs))))
            }
            _ => None,
        };
        // What is copied is itself what is chosen.
        let value = if let Instr::Copy { src, .. } = *ins {
            now(src)
        } else {
            let mut ins = ins.clone();
            remap_uses(&mut ins, &now);
            types.push(types[old]);
            let value = types.len() - 1;
            remap_def_and_slot(&mut ins, &|_| value, 0);
            before.push(ins);
            value
        };
        out.now.insert(old, value);
        if let Some(step) = step {
            out.step.insert(value, step);
        }
    }
    out
}

pub(crate) fn is_comparison(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge)
}

/// The comparison that holds where `op` does not: of whole numbers, or of equality.
pub(crate) fn opposite(op: BinaryOp) -> BinaryOp {
    match op {
        BinaryOp::Eq => BinaryOp::Ne,
        BinaryOp::Ne => BinaryOp::Eq,
        BinaryOp::Lt => BinaryOp::Ge,
        BinaryOp::Ge => BinaryOp::Lt,
        BinaryOp::Le => BinaryOp::Gt,
        BinaryOp::Gt => BinaryOp::Le,
        other => other,
    }
}
