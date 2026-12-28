//! Work done once: a calculation, a load or a call of a pure function that was done already is not
//! done again, wherever in the function the first was, as long as it was on every way here.
//!
//! The blocks are walked down the tree of dominators, what was worked out in a block being there for
//! every block it dominates. A value may be written in more than one place, and memory anywhere, so
//! what is remembered is remembered by *version*: each value written in several places, each slot of
//! the frame and the rest of memory has a number, changed when it is written, and an expression is
//! known by its operands' numbers as well as their names. A block reached by several ways is given
//! new numbers for whatever any of them may have written. So nothing is ever struck out of the table:
//! what no longer holds is no longer asked for.
//!
//! What costs an instruction at the most to make again (a constant, an address, a comparison next to
//! its branch) is taken over within a block and no further: kept from far off it would hold a
//! register all that way. It is still known to be the same (`alike`), so that a load through an
//! address made again is the same load.

use crate::few::Few;
use crate::quick::{HashMap, HashSet};

use crate::ast::{BinaryOp, UnaryOp};
use crate::choices::{is_comparison, opposite};
use crate::ir::{BlockId, Instr, IrFn, IrTy, MathOp, MemSize, SlotId, VReg};
use crate::opt::{DomTree, ExprKey, expr_key_of, instr_def_any, mem_size_tag, reachable_preds_and_doms, remap_uses};
use crate::types::FnId;

/// What is remembered, with the versions of what it was worked out from.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Made(ExprKey, [u32; 2]),
    /// What is in memory at an address: the place, the width, how it is read, and the memory's
    /// version.
    Held(Place, u8, Option<bool>, u32),
    Called(FnId, Vec<(VReg, u32)>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    /// In a slot nothing outside the function can reach.
    Own(SlotId, i64),
    Through(VReg, u32),
}

/// The most blocks looked through to see what is written on the ways between two.
const BETWEEN: usize = 48;

struct Walk<'a> {
    defs: &'a [usize],
    preds: &'a [Few],
    tree: &'a DomTree,
    children: Vec<Vec<BlockId>>,
    /// Where each address that is one is in a slot.
    slot_at: HashMap<VReg, (SlotId, i64)>,
    escaped: HashSet<SlotId>,
    /// The values that only ever go to say where a load or a store is.
    only_addresses: Vec<bool>,
    pure_call: &'a dyn Fn(FnId) -> bool,
    /// What each block writes: the values of several definitions, its slots, and whether any memory
    /// beyond those.
    writes: Vec<Writes>,
    version: Vec<u32>,
    slot_version: HashMap<SlotId, u32>,
    memory: u32,
    next: u32,
    /// Where each is, and the block it was put there in.
    known: HashMap<Key, (VReg, BlockId)>,
    /// The first value found to be what each is too.
    alike: HashMap<VReg, VReg>,
    /// What a value is a copy of, and the comparison it is the answer of.
    copies: HashMap<VReg, (VReg, u32)>,
    answers: HashMap<VReg, (Instr, [u32; 2])>,
    changed: bool,
}

#[derive(Default, Clone)]
struct Writes {
    values: HashSet<VReg>,
    slots: HashSet<SlotId>,
    memory: bool,
}

/// What to put back when a block's dominated blocks are done.
#[derive(Default)]
struct Undo {
    known: Vec<(Key, Option<(VReg, BlockId)>)>,
    alike: Vec<VReg>,
    copies: Vec<VReg>,
    answers: Vec<VReg>,
    versions: Vec<(VReg, u32)>,
    slots: Vec<(SlotId, u32)>,
    memory: Option<u32>,
}

/// Take what was done already for what would do it again: whether anything was. `defs` is how many
/// times each value is written.
pub(crate) fn once(f: &mut IrFn, defs: &[usize], pure_call: &dyn Fn(FnId) -> bool) -> bool {
    if f.blocks.is_empty() {
        return false;
    }
    let (preds, tree) = reachable_preds_and_doms(f);
    let mut children = vec![Vec::new(); f.blocks.len()];
    for b in 1..f.blocks.len() {
        if let Some(over) = tree.idom(b) {
            children[over].push(b);
        }
    }
    let slot_at = slot_addresses(f, defs);
    let escaped = escaping_slots(f, defs, &slot_at);
    let writes = f.blocks.iter().map(|b| writes_of(&b.instrs, defs, &slot_at, &escaped, pure_call)).collect();
    let mut walk = Walk {
        defs,
        preds: &preds,
        tree: &tree,
        children,
        slot_at,
        escaped,
        only_addresses: crate::opt::only_addresses(f),
        pure_call,
        writes,
        version: vec![0; defs.len()],
        slot_version: HashMap::default(),
        memory: 0,
        next: 1,
        known: HashMap::default(),
        alike: HashMap::default(),
        copies: HashMap::default(),
        answers: HashMap::default(),
        changed: false,
    };
    // Down the tree, with a stack of its own: it is as deep as the function is long.
    enum Step {
        Into(BlockId),
        OutOf(Undo),
    }
    let mut steps = vec![Step::Into(0)];
    while let Some(step) = steps.pop() {
        match step {
            Step::OutOf(undo) => walk.put_back(undo),
            Step::Into(b) => {
                let mut undo = Undo::default();
                walk.arrive(b, &mut undo);
                walk.block(f, b, &mut undo);
                steps.push(Step::OutOf(undo));
                steps.extend(walk.children[b].iter().rev().map(|&c| Step::Into(c)));
            }
        }
    }
    walk.changed
}

/// Each value that is an address at a known place in a slot.
pub(crate) fn slot_addresses(f: &IrFn, defs: &[usize]) -> HashMap<VReg, (SlotId, i64)> {
    let mut at: HashMap<VReg, (SlotId, i64)> = HashMap::default();
    loop {
        let before = at.len();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match *ins {
                Instr::SlotAddr { dst, slot } if defs[dst] == 1 => {
                    at.insert(dst, (slot, 0));
                }
                Instr::AddImm { dst, src, imm } if defs[dst] == 1 => {
                    if let Some(&(slot, from)) = at.get(&src) {
                        at.insert(dst, (slot, from.wrapping_add(imm)));
                    }
                }
                Instr::Copy { dst, src } if defs[dst] == 1 => {
                    if let Some(&place) = at.get(&src) {
                        at.insert(dst, place);
                    }
                }
                _ => {}
            }
        }
        if at.len() == before {
            return at;
        }
    }
}

/// The slots whose address goes anywhere but into a load, a store through it or a block copy: what is
/// in them may be read or written by anything that touches memory. So may a named local's of a
/// `--debug` build, which a debugger looks at.
pub(crate) fn escaping_slots(f: &IrFn, defs: &[usize], at: &HashMap<VReg, (SlotId, i64)>) -> HashSet<SlotId> {
    let mut out: HashSet<SlotId> = f.slots.iter().filter(|s| s.local.is_some()).map(|s| s.id).collect();
    for b in &f.blocks {
        for ins in &b.instrs {
            crate::codegen::emit::for_each_use(ins, |u| {
                let Some(&(slot, _)) = at.get(&u) else { return };
                let stays = match *ins {
                    Instr::Load { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } => true,
                    Instr::Store { val, .. } => val != u,
                    Instr::AddImm { dst, .. } | Instr::Copy { dst, .. } => defs[dst] == 1,
                    _ => false,
                };
                if !stays {
                    out.insert(slot);
                }
            });
        }
        crate::codegen::emit::for_each_term_use(&b.term, |u| {
            if let Some(&(slot, _)) = at.get(&u) {
                out.insert(slot);
            }
        });
    }
    out
}

fn writes_of(instrs: &[Instr], defs: &[usize], at: &HashMap<VReg, (SlotId, i64)>, escaped: &HashSet<SlotId>, pure_call: &dyn Fn(FnId) -> bool) -> Writes {
    let mut out = Writes::default();
    for ins in instrs {
        if let Some(d) = instr_def_any(ins)
            && defs[d] != 1
        {
            out.values.insert(d);
        }
        match written_to(ins, pure_call) {
            Written::Nothing => {}
            Written::Through(addr) => match at.get(&addr) {
                Some((slot, _)) if !escaped.contains(slot) => {
                    out.slots.insert(*slot);
                }
                _ => out.memory = true,
            },
            Written::Anywhere => out.memory = true,
        }
    }
    out
}

enum Written {
    Nothing,
    Through(VReg),
    /// Anything but the slots that do not escape.
    Anywhere,
}

fn written_to(ins: &Instr, pure_call: &dyn Fn(FnId) -> bool) -> Written {
    match *ins {
        Instr::Store { addr, .. } | Instr::WideStore { addr, .. } | Instr::StoreWhere { addr, .. } => Written::Through(addr),
        Instr::MemCopy { dst, .. } | Instr::MemZero { dst, .. } => Written::Through(dst),
        Instr::Call { fn_id, .. } if pure_call(fn_id) => Written::Nothing,
        // A prefetch changes nothing a program can see.
        Instr::Intrinsic { op: crate::builtins::Intrinsic::Prefetch, .. } => Written::Nothing,
        Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. } | Instr::Intrinsic { .. } => Written::Anywhere,
        _ => Written::Nothing,
    }
}

impl Walk<'_> {
    fn new_version(&mut self) -> u32 {
        self.next += 1;
        self.next
    }

    fn wrote_value(&mut self, v: VReg, undo: &mut Undo) {
        undo.versions.push((v, self.version[v]));
        self.version[v] = self.new_version();
    }

    fn wrote_slot(&mut self, slot: SlotId, undo: &mut Undo) {
        let new = self.new_version();
        undo.slots.push((slot, self.slot_version.insert(slot, new).unwrap_or(0)));
    }

    fn wrote_memory(&mut self, undo: &mut Undo) {
        undo.memory.get_or_insert(self.memory);
        self.memory = self.new_version();
    }

    /// Come to `b` from the block over it in the tree: what is written on any way between the two is
    /// not what it was.
    fn arrive(&mut self, b: BlockId, undo: &mut Undo) {
        let Some(over) = self.tree.idom(b) else { return };
        if self.preds[b][..] == [over] {
            return;
        }
        let mut all = Writes::default();
        let mut seen: HashSet<BlockId> = HashSet::default();
        let mut left: Vec<BlockId> = self.preds[b].iter().copied().filter(|&p| p != over).collect();
        let mut far = false;
        while let Some(p) = left.pop() {
            if !seen.insert(p) {
                continue;
            }
            if seen.len() > BETWEEN {
                far = true;
                break;
            }
            let w = &self.writes[p];
            all.values.extend(&w.values);
            all.slots.extend(&w.slots);
            all.memory |= w.memory;
            left.extend(self.preds[p].iter().filter(|&&q| q != over));
        }
        if far {
            // Anything may have been written.
            for v in 0..self.version.len() {
                if self.defs[v] != 1 {
                    self.wrote_value(v, undo);
                }
            }
            let slots: Vec<SlotId> = self.slot_version.keys().copied().collect();
            for s in slots {
                self.wrote_slot(s, undo);
            }
            self.wrote_memory(undo);
            // Those not numbered yet are told apart from here on.
            let all: HashSet<SlotId> = self.slot_at.values().map(|p| p.0).collect();
            for s in all {
                if !self.slot_version.contains_key(&s) {
                    self.wrote_slot(s, undo);
                }
            }
            return;
        }
        let (mut values, mut slots): (Vec<_>, Vec<_>) = (all.values.into_iter().collect(), all.slots.into_iter().collect());
        values.sort_unstable();
        slots.sort_unstable();
        for v in values {
            self.wrote_value(v, undo);
        }
        for s in slots {
            self.wrote_slot(s, undo);
        }
        if all.memory {
            self.wrote_memory(undo);
        }
    }

    fn put_back(&mut self, undo: Undo) {
        for (key, old) in undo.known.into_iter().rev() {
            match old {
                Some(v) => self.known.insert(key, v),
                None => self.known.remove(&key),
            };
        }
        for v in undo.alike {
            self.alike.remove(&v);
        }
        for v in undo.copies {
            self.copies.remove(&v);
        }
        for v in undo.answers {
            self.answers.remove(&v);
        }
        for (v, old) in undo.versions.into_iter().rev() {
            self.version[v] = old;
        }
        for (s, old) in undo.slots.into_iter().rev() {
            self.slot_version.insert(s, old);
        }
        if let Some(old) = undo.memory {
            self.memory = old;
        }
    }

    fn remember(&mut self, key: Key, v: VReg, b: BlockId, undo: &mut Undo) {
        let old = self.known.insert(key.clone(), (v, b));
        undo.known.push((key, old));
    }

    fn first_alike(&self, v: VReg) -> VReg {
        self.alike.get(&v).copied().unwrap_or(v)
    }

    /// What `v` is a copy of, as far back as it is still so.
    fn source(&self, mut v: VReg) -> VReg {
        for _ in 0..16 {
            match self.copies.get(&v) {
                Some(&(from, version)) if self.version[from] == version => v = from,
                _ => break,
            }
        }
        v
    }

    fn place(&self, addr: VReg) -> (Place, u32) {
        match self.slot_at.get(&addr) {
            Some(&(slot, at)) if !self.escaped.contains(&slot) => (Place::Own(slot, at), self.slot_version.get(&slot).copied().unwrap_or(0)),
            // An escaped slot is reached through many names, its own address among them.
            _ => {
                let addr = self.first_alike(addr);
                (Place::Through(addr, self.version[addr]), self.memory)
            }
        }
    }

    fn block(&mut self, f: &mut IrFn, b: BlockId, undo: &mut Undo) {
        let mut instrs = std::mem::take(&mut f.blocks[b].instrs);
        for ins in &mut instrs {
            // Copies are seen through.
            if !self.copies.is_empty() {
                let mut moved = false;
                let source = |v: VReg| self.source(v);
                crate::codegen::emit::for_each_use(ins, |u| moved |= source(u) != u);
                if moved {
                    remap_uses(ins, &source);
                    self.changed = true;
                }
            }
            self.one(f, b, ins, undo);
            // What it writes is written after all it reads is read.
            if let Some(d) = instr_def_any(ins)
                && self.defs[d] != 1
            {
                self.wrote_value(d, undo);
            }
        }
        f.blocks[b].instrs = instrs;
        let source = |v: VReg| self.source(v);
        match &mut f.blocks[b].term {
            crate::ir::Terminator::Branch { cond: v, .. } | crate::ir::Terminator::Ret(Some((v, _))) => {
                let from = source(*v);
                self.changed |= from != *v;
                *v = from;
            }
            _ => {}
        }
    }

    /// Number `i` of the row `v`, where it is known what was put there and that is still what it was;
    /// not looked for past the last `steps` changes of the row.
    fn number(&self, v: VReg, i: u8, steps: usize) -> Option<VReg> {
        let steps = steps.checked_sub(1)?;
        let (made, versions) = self.answers.get(&v)?;
        let still = |v: VReg, k: usize| (self.version[v] == versions[k]).then_some(v);
        match *made {
            Instr::Splat { src, .. } => still(src, 0),
            Instr::Math { op: MathOp::Put(at), args, .. } if at == i => still(args[1], 1),
            Instr::Math { op: MathOp::Put(_), args, .. } => self.number(still(args[0], 0)?, i, steps),
            Instr::Math { op: MathOp::Join, args, ty: IrTy::Wide { n, .. }, .. } => {
                let half = n / 2;
                let (k, i) = if i < half { (0, i) } else { (1, i - half) };
                let side = still(args[k], k)?;
                if half == 1 { Some(side) } else { self.number(side, i, steps) }
            }
            _ => None,
        }
    }

    /// Half `k` of the row `v`, and the row that `lo` and `hi` are the halves of.
    fn half(&self, v: VReg, k: usize) -> Option<VReg> {
        let (Instr::Math { op: MathOp::Join, args, .. }, versions) = self.answers.get(&v)? else { return None };
        (self.version[args[k]] == versions[k]).then_some(args[k])
    }

    fn whole(&self, lo: VReg, hi: VReg) -> Option<VReg> {
        let of = |v: VReg, k: u8| match self.answers.get(&v)? {
            (Instr::Math { op: MathOp::Half(at), args, .. }, versions) if *at == k && self.version[args[0]] == versions[0] => Some(args[0]),
            _ => None,
        };
        of(lo, 0).filter(|&row| of(hi, 1) == Some(row))
    }

    fn one(&mut self, f: &IrFn, b: BlockId, ins: &mut Instr, undo: &mut Undo) {
        let dst = instr_def_any(ins);
        let lasting = dst.filter(|&d| self.defs[d] == 1);
        // The opposite of a comparison is a comparison (of floats, only of equality: where either is a
        // NaN neither `<` nor `>=` holds).
        if let Instr::UnOp { dst, op: UnaryOp::Not, src, .. } = *ins
            && let Some((Instr::BinOp { op, lhs, rhs, ty, signed, .. }, versions)) = self.answers.get(&src)
            && *versions == [self.version[*lhs], self.version[*rhs]]
            && (*ty == IrTy::I64 || matches!(op, BinaryOp::Eq | BinaryOp::Ne))
        {
            *ins = Instr::BinOp { dst, op: opposite(*op), lhs: *lhs, rhs: *rhs, ty: *ty, signed: *signed };
            self.changed = true;
        }
        if let Instr::BinOp { dst, op, lhs, rhs, .. } = *ins
            && is_comparison(op)
            && lasting.is_some()
        {
            self.answers.insert(dst, (ins.clone(), [self.version[lhs], self.version[rhs]]));
            undo.answers.push(dst);
        }
        if let Instr::Math { dst, op: MathOp::Item(i), args, .. } = *ins
            && let Some(src) = self.number(args[0], i, 16)
            && f.vreg_types[src] == f.vreg_types[dst]
        {
            *ins = Instr::Copy { dst, src };
            self.changed = true;
        }
        let known = match *ins {
            Instr::Math { op: MathOp::Half(k), args, .. } => self.half(args[0], k as usize),
            Instr::Math { op: MathOp::Join, args, .. } => self.whole(args[0], args[1]),
            _ => None,
        };
        if let (Some(src), Some(dst)) = (known, dst)
            && f.vreg_types[src] == f.vreg_types[dst]
        {
            *ins = Instr::Copy { dst, src };
            self.changed = true;
        }
        if let Instr::Math { dst, op: MathOp::Join | MathOp::Put(_) | MathOp::Half(_), args, .. } = *ins
            && lasting.is_some()
        {
            self.answers.insert(dst, (ins.clone(), [self.version[args[0]], self.version[args[1]]]));
            undo.answers.push(dst);
        }
        if let Instr::Splat { dst, src, .. } = *ins
            && lasting.is_some()
        {
            self.answers.insert(dst, (ins.clone(), [self.version[src]; 2]));
            undo.answers.push(dst);
        }
        match *ins {
            Instr::Copy { dst, src } => {
                if lasting.is_some() && dst != src {
                    self.copies.insert(dst, (src, self.version[src]));
                    undo.copies.push(dst);
                }
            }
            Instr::Load { dst, addr, size, signed } => {
                let (place, version) = self.place(addr);
                let tag = mem_size_tag(size);
                // What was stored there last, cut to the width it was stored in.
                let stored = Key::Held(place, tag, None, version);
                if let Some(&(val, _)) = self.known.get(&stored)
                    && f.vreg_types[val] == f.vreg_types[dst]
                {
                    *ins = match size {
                        MemSize::B8 | MemSize::F32 | MemSize::F64 | MemSize::Row { .. } => Instr::Copy { dst, src: val },
                        _ => Instr::Trunc { dst, src: val, size, signed },
                    };
                    self.changed = true;
                    return self.one(f, b, ins, undo);
                }
                let key = Key::Held(place, tag, Some(signed), version);
                match self.known.get(&key) {
                    Some(&(before, _)) if f.vreg_types[before] == f.vreg_types[dst] => {
                        *ins = Instr::Copy { dst, src: before };
                        self.changed = true;
                        self.one(f, b, ins, undo);
                    }
                    _ => {
                        if let Some(d) = lasting {
                            self.remember(key, d, b, undo);
                        }
                    }
                }
            }
            Instr::Store { addr, val, size } => {
                match self.place(addr).0 {
                    Place::Own(slot, _) => self.wrote_slot(slot, undo),
                    Place::Through(..) => self.wrote_memory(undo),
                }
                if self.defs[val] == 1 {
                    let (place, version) = self.place(addr);
                    self.remember(Key::Held(place, mem_size_tag(size), None, version), val, b, undo);
                }
            }
            Instr::MemCopy { .. } | Instr::MemZero { .. } | Instr::WideStore { .. } | Instr::StoreWhere { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. } | Instr::Intrinsic { .. } => {
                match written_to(ins, self.pure_call) {
                    Written::Nothing => {}
                    Written::Through(addr) => match self.place(addr).0 {
                        Place::Own(slot, _) => self.wrote_slot(slot, undo),
                        Place::Through(..) => self.wrote_memory(undo),
                    },
                    Written::Anywhere => self.wrote_memory(undo),
                }
            }
            Instr::Call { dst, fn_id, ref args, .. } => {
                if !(self.pure_call)(fn_id) {
                    return self.wrote_memory(undo);
                }
                let Some(dst) = dst else { return };
                let args = args.iter().map(|&(a, _)| self.first_alike(a)).map(|a| (a, self.version[a])).collect();
                let key = Key::Called(fn_id, args);
                match self.known.get(&key) {
                    Some(&(before, _)) => {
                        *ins = Instr::Copy { dst, src: before };
                        self.changed = true;
                        self.one(f, b, ins, undo);
                    }
                    None => {
                        if lasting.is_some() {
                            self.remember(key, dst, b, undo);
                        }
                    }
                }
            }
            _ => {
                // By what its operands are, whichever of their names they go by here.
                let mut named = ins.clone();
                remap_uses(&mut named, &|v| self.first_alike(v));
                let Some((dst, expr)) = expr_key_of(&named) else { return };
                let mut versions = [0; 2];
                for (k, v) in expr.operands().enumerate() {
                    versions[k] = self.version[v];
                }
                let key = Key::Made(expr, versions);
                match self.known.get(&key) {
                    Some(&(before, made_in)) if before != dst => {
                        // The last steps to an address are the load's or the store's own.
                        let taken_in = self.only_addresses[dst]
                            && matches!(ins, Instr::BinOp { op: BinaryOp::Add, .. } | Instr::AddImm { .. } | Instr::ShlImm { shift: 1..=3, .. });
                        if !taken_in && (made_in == b || !cheap(ins)) {
                            *ins = Instr::Copy { dst, src: before };
                            self.changed = true;
                            return self.one(f, b, ins, undo);
                        }
                        // Made again, and known to be the same. The rest of the block has this one.
                        if lasting.is_some() {
                            let first = self.first_alike(before);
                            self.alike.insert(dst, first);
                            undo.alike.push(dst);
                            self.remember(key, dst, b, undo);
                        }
                    }
                    None if lasting.is_some() => self.remember(key, dst, b, undo),
                    _ => {}
                }
            }
        }
    }
}

/// Whether making it again costs no more than keeping it: an instruction that waits for nothing, or
/// one the instruction that uses it takes in.
fn cheap(ins: &Instr) -> bool {
    match ins {
        Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::SlotAddr { .. }
        | Instr::AddImm { .. }
        | Instr::ShlImm { .. }
        | Instr::Trunc { .. } => true,
        Instr::BinOp { op, .. } => is_comparison(*op) || *op == BinaryOp::BitAnd,
        Instr::UnOp { op, .. } => *op == UnaryOp::Not,
        Instr::Math { op, .. } => matches!(op, MathOp::Bits | MathOp::FromBits),
        _ => false,
    }
}
