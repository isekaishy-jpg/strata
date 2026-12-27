//! A local whose address is taken, up to where it is first taken: until then nothing else can reach
//! it, so that part of its life is lived in a slot of its own, which the passes after this one put in
//! registers. `s.tidy()` after a loop that works on `s` is the usual case: with the address given
//! away once, `s` would be in memory in the loop as well.

use crate::choices::ways_on;
use crate::few::Few;
use crate::ir::*;
use crate::opt::{collect_used_vregs, count_defs, mem_size_bytes};
use crate::quick::{HashMap, HashSet};

/// The largest slot this is done for: the largest that is taken apart into its fields.
const LARGEST: usize = 64;

/// Whether `ins` uses the address `v`, `off` bytes into a slot of `size`, for nothing but reading or
/// writing there or pointing further in.
fn plain_use(ins: &Instr, v: VReg, off: i64, size: usize, at: &HashMap<VReg, (SlotId, i64)>) -> bool {
    let within = |len: usize| off >= 0 && off as usize + len <= size;
    match *ins {
        Instr::Load { addr, size, .. } => addr == v && within(mem_size_bytes(size) as usize),
        Instr::Store { addr, val, size } => addr == v && val != v && within(mem_size_bytes(size) as usize),
        Instr::AddImm { dst, src, .. } => src == v && at.contains_key(&dst),
        Instr::MemZero { dst, size } => dst == v && within(size),
        Instr::MemCopy { dst, src, size, .. } => (dst == v) != (src == v) && within(size),
        _ => false,
    }
}

/// Whether anything was changed.
pub(crate) fn live_apart_first(f: &mut IrFn) -> bool {
    if f.blocks.len() < 2 || f.slots.is_empty() {
        return false;
    }
    if f.blocks.iter().enumerate().any(|(i, b)| b.id != i) {
        return false;
    }
    let defs = count_defs(f);
    let mut at: HashMap<VReg, (SlotId, i64)> = HashMap::default();
    let mut odd: HashSet<SlotId> = HashSet::default();
    loop {
        let before = at.len();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match *ins {
                Instr::SlotAddr { dst, slot } if defs[dst] == 1 => {
                    at.insert(dst, (slot, 0));
                }
                Instr::SlotAddr { slot, .. } => {
                    odd.insert(slot);
                }
                Instr::AddImm { dst, src, imm } if defs[dst] == 1 => {
                    if let Some(&(s, o)) = at.get(&src) {
                        at.insert(dst, (s, o + imm));
                    }
                }
                _ => {}
            }
        }
        if at.len() == before {
            break;
        }
    }
    // Where each slot's address first goes elsewhere in each block, by the instruction's place; the
    // block's end is its length.
    let mut goes: HashMap<SlotId, Vec<(BlockId, usize)>> = HashMap::default();
    let mut loads: HashSet<SlotId> = HashSet::default();
    let round = crate::made_for::in_loops(f);
    let mut used = Few::<4>::new();
    let given = |goes: &mut HashMap<SlotId, Vec<(BlockId, usize)>>, s: SlotId, b: BlockId, k: usize| {
        let list = goes.entry(s).or_default();
        if list.last().is_none_or(|l| l.0 != b) {
            list.push((b, k));
        }
    };
    for (b, bb) in f.blocks.iter().enumerate() {
        for (k, ins) in bb.instrs.iter().enumerate() {
            used.clear();
            collect_used_vregs(ins, &mut used);
            for &u in &used {
                let Some(&(s, o)) = at.get(&u) else { continue };
                if !plain_use(ins, u, o, f.slots[s].size, &at) {
                    given(&mut goes, s, b, k);
                } else if round[b] && matches!(ins, Instr::Load { .. }) {
                    loads.insert(s);
                }
            }
        }
        crate::codegen::emit::for_each_term_use(&bb.term, |u| {
            if let Some(&(s, _)) = at.get(&u) {
                given(&mut goes, s, b, bb.instrs.len());
            }
        });
    }
    let mut slots: Vec<SlotId> = goes.keys().copied().filter(|&s| loads.contains(&s) && !odd.contains(&s) && (1..=LARGEST).contains(&f.slots[s].size) && f.slots[s].local.is_none()).collect();
    slots.sort_unstable();
    let mut any = false;
    for s in slots {
        any |= apart(f, s, &goes[&s], &round);
    }
    any
}

/// Slot `s`, whose address goes elsewhere first at `goes` in those blocks, given one of its own up to there.
fn apart(f: &mut IrFn, s: SlotId, goes: &[(BlockId, usize)], round: &[bool]) -> bool {
    let n = f.blocks.len();
    let first = |b: BlockId| goes.iter().find(|g| g.0 == b).map(|g| g.1);
    // The blocks it may be known elsewhere in from their start on.
    let mut known = vec![false; n];
    let mut left: Vec<BlockId> = goes.iter().map(|g| g.0).collect();
    let mut seen = vec![false; n];
    while let Some(b) = left.pop() {
        if std::mem::replace(&mut seen[b], true) {
            continue;
        }
        for &t in &ways_on(&f.blocks[b].term) {
            known[t] = true;
            left.push(t);
        }
    }
    // Up to where in each block it is not.
    let until = |b: BlockId, len: usize| if known[b] { 0 } else { first(b).unwrap_or(len) };
    let defs = count_defs(f);
    let mut at: HashMap<VReg, i64> = HashMap::default();
    loop {
        let before = at.len();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match *ins {
                Instr::SlotAddr { dst, slot } if slot == s => {
                    at.insert(dst, 0);
                }
                Instr::AddImm { dst, src, imm } if defs[dst] == 1 => {
                    if let Some(&o) = at.get(&src) {
                        at.insert(dst, o + imm);
                    }
                }
                _ => {}
            }
        }
        if at.len() == before {
            break;
        }
    }
    // What is read and written of it before, and whether any of that is read in a loop.
    let mut kinds: Vec<(i64, MemSize)> = Vec::new();
    let (mut worth, mut whole) = (false, true);
    for (b, bb) in f.blocks.iter().enumerate() {
        for ins in &bb.instrs[..until(b, bb.instrs.len())] {
            match *ins {
                Instr::Load { addr, size, .. } if at.contains_key(&addr) => {
                    worth |= round.get(b).is_some_and(|&r| r);
                    kinds.push((at[&addr], size));
                }
                Instr::Store { addr, size, .. } if at.contains_key(&addr) => kinds.push((at[&addr], size)),
                Instr::MemZero { dst, .. } if at.contains_key(&dst) => {}
                Instr::MemCopy { dst, src, .. } if at.contains_key(&dst) || at.contains_key(&src) => whole = false,
                _ => {}
            }
        }
    }
    if !worth {
        return false;
    }
    let once: Vec<(i64, MemSize)> = kinds.iter().copied().fold(Vec::new(), |mut l, k| {
        if !l.contains(&k) {
            l.push(k);
        }
        l
    });
    let size = f.slots[s].size;
    // One number, which is loaded and stored as itself.
    let one = match once[..] {
        [(0, k)] if whole && mem_size_bytes(k) as usize == size => Some(k),
        _ => None,
    };
    let own = f.slots.len();
    let StackSlot { align, name, .. } = f.slots[s].clone();
    f.slots.push(StackSlot { id: own, size, align, name, local: None });
    let mut types = std::mem::take(&mut f.vreg_types);
    let mut fresh = |ty: IrTy| {
        types.push(ty);
        types.len() - 1
    };
    fn hand_over(out: &mut Vec<Instr>, fresh: &mut dyn FnMut(IrTy) -> VReg, own: SlotId, s: SlotId, size: usize, one: Option<MemSize>) {
        let (from, to) = (fresh(IrTy::I64), fresh(IrTy::I64));
        out.push(Instr::SlotAddr { dst: from, slot: own });
        out.push(Instr::SlotAddr { dst: to, slot: s });
        let Some(k) = one else {
            out.push(Instr::MemCopy { dst: to, src: from, size, over: false, by_32: false });
            return;
        };
        let v = fresh(match k {
            MemSize::F64 => IrTy::F64,
            MemSize::F32 => IrTy::F32,
            MemSize::Row { of, n } => IrTy::Wide { of, n },
            _ => IrTy::I64,
        });
        out.push(Instr::Load { dst: v, addr: from, size: k, signed: false });
        out.push(Instr::Store { addr: to, val: v, size: k });
    }
    let mut between: Vec<(BlockId, BlockId)> = Vec::new();
    for b in (0..n).filter(|&b| !known[b]) {
        let old = std::mem::take(&mut f.blocks[b].instrs);
        let to = until(b, old.len());
        let at_end = first(b) == Some(old.len());
        let mut out = Vec::with_capacity(old.len() + 8);
        for (k, mut ins) in old.into_iter().enumerate() {
            if k == to {
                hand_over(&mut out, &mut fresh, own, s, size, one);
            }
            if k < to {
                let mut own_at = |v: &mut VReg| {
                    let Some(&imm) = at.get(v) else { return };
                    *v = fresh(IrTy::I64);
                    out.push(Instr::SlotAddr { dst: *v, slot: own });
                    if imm != 0 {
                        let src = std::mem::replace(v, fresh(IrTy::I64));
                        out.push(Instr::AddImm { dst: *v, src, imm });
                    }
                };
                match &mut ins {
                    Instr::Load { addr, .. } | Instr::Store { addr, .. } => own_at(addr),
                    Instr::MemZero { dst, .. } => own_at(dst),
                    Instr::MemCopy { dst, src, .. } => {
                        own_at(dst);
                        own_at(src);
                    }
                    _ => {}
                }
            }
            out.push(ins);
        }
        // Given away by the way out of the block; or on the way to a block where it may be already.
        let ways = ways_on(&f.blocks[b].term);
        let into: Vec<BlockId> = ways.iter().copied().filter(|&t| known[t]).collect();
        match first(b) {
            Some(_) if at_end => hand_over(&mut out, &mut fresh, own, s, size, one),
            Some(_) => {}
            None if into.is_empty() => {}
            None if into.len() == ways.len() => hand_over(&mut out, &mut fresh, own, s, size, one),
            None => between.extend(into.into_iter().map(|t| (b, t))),
        }
        f.blocks[b].instrs = out;
    }
    for (b, t) in between {
        let id = f.blocks.len();
        let mut out = Vec::new();
        hand_over(&mut out, &mut fresh, own, s, size, one);
        f.blocks.push(BasicBlock { id, instrs: out, term: Terminator::Jump(t) });
        if let Terminator::Branch { then_bb, else_bb, .. } = &mut f.blocks[b].term {
            for to in [then_bb, else_bb] {
                if *to == t {
                    *to = id;
                }
            }
        }
    }
    f.vreg_types = types;
    true
}
