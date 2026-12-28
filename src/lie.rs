//! A copy that is only read, read where it was copied from: `loop s in shapes`, `let s = shapes[i]` and
//! a record given by value to a function that was inlined each copy what they name, which the code after
//! them mostly reads a few fields of. Where nothing can have written the source between the copy and the
//! last read, the reads go to the source and the copy goes.

use crate::few::Few;
use crate::ir::*;
use crate::opt::{Calls, collect_used_vregs, count_defs, instr_def_any, reachable_preds_and_doms};
use crate::choices::ways_on;
use crate::types::FnId;
use crate::quick::{HashMap, HashSet};
use crate::ast::BinaryOp;

/// An address in a slot, and how far in where that is known.
type Place = (SlotId, Option<i64>);

/// Bytes `to..to + size` of a slot, filled from `off` past the value `root`.
struct Fill {
    block: BlockId,
    at: usize,
    to: i64,
    size: usize,
    root: VReg,
    off: i64,
}

/// What `f`'s slots are used for.
struct Uses {
    place: HashMap<VReg, Place>,
    fills: Vec<Vec<Fill>>,
    /// Where each slot is read, or a place in it worked out.
    met: Vec<Vec<(BlockId, usize)>>,
    /// Used for more than being copied to, read and pointed into.
    more: Vec<bool>,
    /// The address is held by something other than this function's own loads and stores.
    given: Vec<bool>,
}

pub(crate) fn read_where_it_lies(f: &mut IrFn, calls: &dyn Fn(FnId) -> Calls) -> bool {
    let copies = |f: &IrFn| f.blocks.iter().flat_map(|b| &b.instrs).filter(|i| matches!(i, Instr::MemCopy { .. })).count();
    let mut any = false;
    // One copy gone may leave another that is only read. Each time round takes one out at least.
    for _ in 0..copies(f) {
        if !once(f, calls) {
            break;
        }
        any = true;
    }
    any
}

fn once(f: &mut IrFn, calls: &dyn Fn(FnId) -> Calls) -> bool {
    let mut defs = count_defs(f);
    for &(p, _) in &f.params {
        defs[p] += 1;
    }
    let uses = uses_of(f, &defs);
    let slots: Vec<SlotId> = (0..f.slots.len()).filter(|&s| !uses.more[s] && !uses.fills[s].is_empty()).collect();
    if slots.is_empty() {
        return false;
    }
    let (_, doms) = reachable_preds_and_doms(f);
    for s in slots {
        let fills = &uses.fills[s];
        let (first, last) = (&fills[0], &fills[fills.len() - 1]);
        let (b, from, delta) = (first.block, last.at, first.off - first.to);
        if fills.iter().any(|w| w.block != b || w.root != first.root || w.off - w.to != delta) {
            continue;
        }
        let from_slot = uses.place.get(&first.root).map(|p| p.0);
        if from_slot == Some(s) {
            continue;
        }
        // Between the parts of one copy there is nothing but what works out where they are.
        let between = &f.blocks[b].instrs[first.at..from];
        if between.iter().any(|i| writes(i, from_slot, s, &uses, calls) || instr_def_any(i) == Some(first.root)) {
            continue;
        }
        let after = |block: BlockId, at: usize| if block == b { at > from } else { doms.dominates(b, block) };
        if !reads_follow(f, s, &uses, &after) || written_before_read(f, s, from_slot, (b, from), &uses, calls) {
            continue;
        }
        let sure = from_slot.is_some() || f.blocks[b].instrs[from + 1..].iter().any(|i| reads(i, s, &uses));
        let (root, start) = (first.root, first.at);
        go_to_source(f, s, (b, start, from), root, delta, sure, from_slot, &uses);
        return true;
    }
    false
}

/// Whether `ins` reads slot `s`.
fn reads(ins: &Instr, s: SlotId, uses: &Uses) -> bool {
    match *ins {
        Instr::Load { addr, .. } | Instr::WideLoad { addr, .. } | Instr::LoadWhere { addr, .. } => uses.place.get(&addr).is_some_and(|p| p.0 == s),
        Instr::MemCopy { src, .. } => uses.place.get(&src).is_some_and(|p| p.0 == s),
        _ => false,
    }
}

fn uses_of(f: &IrFn, defs: &[usize]) -> Uses {
    let mut place: HashMap<VReg, Place> = HashMap::default();
    let mut from: HashMap<VReg, (VReg, i64)> = HashMap::default();
    loop {
        let before = place.len();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            let found = match *ins {
                Instr::SlotAddr { slot, .. } => Some((slot, Some(0))),
                Instr::Copy { src, .. } => place.get(&src).copied(),
                Instr::AddImm { src, imm, .. } => place.get(&src).map(|&(s, at)| (s, at.map(|a| a + imm))),
                Instr::BinOp { op: BinaryOp::Add, lhs, rhs, .. } => match (place.get(&lhs), place.get(&rhs)) {
                    (Some(&(s, _)), None) | (None, Some(&(s, _))) => Some((s, None)),
                    _ => None,
                },
                _ => None,
            };
            if let (Some(found), Some(d)) = (found, instr_def_any(ins))
                && defs[d] == 1
            {
                place.entry(d).or_insert(found);
            }
            if let Instr::AddImm { dst, src, imm } = *ins
                && defs[dst] == 1
                && defs[src] == 1
            {
                from.insert(dst, (src, imm));
            }
        }
        if place.len() == before {
            break;
        }
    }
    let n = f.slots.len();
    let mut fills: Vec<Vec<Fill>> = (0..n).map(|_| Vec::new()).collect();
    // What a debugger shows stays where it is.
    let mut more: Vec<bool> = f.slots.iter().map(|s| s.local.is_some()).collect();
    let mut given = vec![false; n];
    let mut used = Few::<4>::new();
    for (bi, b) in f.blocks.iter().enumerate() {
        for (at, ins) in b.instrs.iter().enumerate() {
            used.clear();
            collect_used_vregs(ins, &mut used);
            for &u in &used {
                let Some(&(s, off)) = place.get(&u) else { continue };
                match *ins {
                    Instr::Load { .. } | Instr::WideLoad { .. } | Instr::LoadWhere { .. } => {}
                    Instr::Copy { dst, .. } | Instr::AddImm { dst, .. } | Instr::BinOp { dst, .. } if place.get(&dst).is_some_and(|p| p.0 == s) => {}
                    Instr::Store { addr, val, .. } if addr == u && val != u => more[s] = true,
                    Instr::WideStore { addr, val, .. } | Instr::StoreWhere { addr, val, .. } if addr == u && val != u => more[s] = true,
                    Instr::MemZero { .. } => more[s] = true,
                    Instr::MemCopy { dst, src, size, .. } => {
                        if dst == u && src == u {
                            more[s] = true;
                        } else if dst == u {
                            let Some(to) = off.filter(|&o| o >= 0 && o as usize + size <= f.slots[s].size) else {
                                more[s] = true;
                                continue;
                            };
                            let (mut root, mut sum) = (src, 0);
                            while let Some(&(r, by)) = from.get(&root) {
                                (root, sum) = (r, sum + by);
                            }
                            fills[s].push(Fill { block: bi, at, to, size, root, off: sum });
                        }
                    }
                    _ => {
                        more[s] = true;
                        given[s] = true;
                    }
                }
            }
        }
        crate::codegen::emit::for_each_term_use(&b.term, |u| {
            if let Some(&(s, _)) = place.get(&u) {
                more[s] = true;
                given[s] = true;
            }
        });
    }
    // An address that has no known place, as one with two values, is anyone's.
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::SlotAddr { dst, slot } = *ins
            && !place.contains_key(&dst)
        {
            more[slot] = true;
            given[slot] = true;
        }
    }
    let mut met = vec![Vec::new(); n];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (at, ins) in b.instrs.iter().enumerate() {
            let (Instr::Load { addr: v, .. }
            | Instr::WideLoad { addr: v, .. }
            | Instr::LoadWhere { addr: v, .. }
            | Instr::MemCopy { src: v, .. }
            | Instr::Copy { dst: v, .. }
            | Instr::AddImm { dst: v, .. }
            | Instr::BinOp { dst: v, .. }) = *ins
            else {
                continue;
            };
            if let Some(&(s, _)) = place.get(&v) {
                met[s].push((bi, at));
            }
        }
    }
    Uses { place, fills, met, more, given }
}

/// Whether `ins` may write what was copied into slot `own`: from slot `from`, or from anywhere.
fn writes(ins: &Instr, from: Option<SlotId>, own: SlotId, uses: &Uses, calls: &dyn Fn(FnId) -> Calls) -> bool {
    // What others hold the address of, they may write.
    let reached = from.is_none_or(|s| uses.given[s]);
    let to = |addr: VReg| match uses.place.get(&addr) {
        Some(&(s, _)) => s != own && (from == Some(s) || (from.is_none() && uses.given[s])),
        None => reached,
    };
    match *ins {
        Instr::Store { addr, .. } | Instr::WideStore { addr, .. } | Instr::StoreWhere { addr, .. } => to(addr),
        Instr::MemCopy { dst, .. } | Instr::MemZero { dst, .. } => to(dst),
        Instr::Call { fn_id, .. } => reached && calls(fn_id) == Calls::Acts,
        Instr::CallExtern { .. } | Instr::CallIndirect { .. } | Instr::Intrinsic { .. } => reached,
        _ => false,
    }
}

/// Whether slot `s` is read only after its copy, and in the bytes that were copied, and what works out
/// where in it a read is comes after the copy too, unless that is known.
fn reads_follow(f: &IrFn, s: SlotId, uses: &Uses, after: &dyn Fn(BlockId, usize) -> bool) -> bool {
    let fills = &uses.fills[s];
    let whole = fills.len() == 1 && fills[0].to == 0 && fills[0].size == f.slots[s].size;
    let held = |off: i64, len: i64| fills.iter().any(|w| off >= w.to && off + len <= w.to + w.size as i64);
    uses.met[s].iter().all(|&(bi, at)| {
        let (addr, len) = match f.blocks[bi].instrs[at] {
            Instr::Load { addr, size, .. } => (addr, crate::opt::mem_size_bytes(size)),
            Instr::WideLoad { addr, bytes, .. } | Instr::LoadWhere { addr, bytes, .. } => (addr, bytes as i64),
            Instr::MemCopy { src, size, .. } => (src, size as i64),
            Instr::Copy { dst, .. } | Instr::AddImm { dst, .. } | Instr::BinOp { dst, .. } => {
                return uses.place[&dst].1.is_some() || after(bi, at);
            }
            _ => unreachable!("those are noted alone"),
        };
        after(bi, at) && uses.place[&addr].1.map_or(whole, |o| held(o, len))
    })
}

/// Whether on some way from the copy, which ends at `end`, to a read of slot `s` the source may be written.
fn written_before_read(f: &IrFn, s: SlotId, from: Option<SlotId>, end: (BlockId, usize), uses: &Uses, calls: &dyn Fn(FnId) -> Calls) -> bool {
    let read = || uses.met[s].iter().filter(|&&(b, at)| reads(&f.blocks[b].instrs[at], s, uses));
    // All read in the block it is made in, as most are, and after it: what comes after the last read does not matter.
    if read().all(|r| r.0 == end.0) {
        let Some(last) = read().map(|r| r.1).max() else { return false };
        let written = f.blocks[end.0].instrs[end.1 + 1..last].iter().position(|i| writes(i, from, s, uses, calls));
        return written.is_some_and(|k| read().any(|r| r.1 > end.1 + 1 + k));
    }
    // Come to with the source as it was, and come to with it written.
    let mut seen = vec![[false; 2]; f.blocks.len()];
    let mut go: Vec<(BlockId, usize, bool)> = vec![(end.0, end.1 + 1, false)];
    while let Some((b, start, mut written)) = go.pop() {
        for ins in &f.blocks[b].instrs[start..] {
            if written && reads(ins, s, uses) {
                return true;
            }
            written |= writes(ins, from, s, uses, calls);
        }
        for t in ways_on(&f.blocks[b].term) {
            // Back at the copy it is made anew.
            if t != end.0 && t < f.blocks.len() && !std::mem::replace(&mut seen[t][written as usize], true) {
                go.push((t, 0, written));
            }
        }
    }
    false
}

/// Take out the copy into slot `s`, from `at.1` to `at.2` of block `at.0`, and read `root + delta` instead.
/// Unless it is `sure` to be read, a byte of it is, so that a copy through an address that is none stops
/// the program where it did. `from`: the slot the source is in, if it is known to be in one.
#[allow(clippy::too_many_arguments)]
fn go_to_source(f: &mut IrFn, s: SlotId, at: (BlockId, usize, usize), root: VReg, delta: i64, sure: bool, from: Option<SlotId>, uses: &Uses) {
    let types = &mut f.vreg_types;
    let mut fresh = || {
        types.push(IrTy::I64);
        types.len() - 1
    };
    let base = fresh();
    let known = |v: VReg| uses.place.get(&v).filter(|p| p.0 == s).and_then(|p| p.1);
    let mine: HashSet<VReg> = uses.place.iter().filter(|(_, p)| p.0 == s && p.1.is_some()).map(|(&v, _)| v).collect();
    for (bi, b) in f.blocks.iter_mut().enumerate() {
        let old = std::mem::take(&mut b.instrs);
        let mut out = Vec::with_capacity(old.len() + 4);
        for (k, mut ins) in old.into_iter().enumerate() {
            if let Instr::MemCopy { dst, .. } = ins
                && uses.place.get(&dst).is_some_and(|p| p.0 == s)
            {
                if (bi, k) == (at.0, at.1) {
                    out.push(Instr::AddImm { dst: base, src: root, imm: delta });
                }
                if (bi, k) == (at.0, at.2) && !sure {
                    let (to, byte) = (fresh(), fresh());
                    out.push(Instr::AddImm { dst: to, src: base, imm: uses.fills[s][0].to });
                    out.push(Instr::Load { dst: byte, addr: to, size: MemSize::B1, signed: false });
                }
                continue;
            }
            // Where a place that is known is read, or a place that is not is worked out from one.
            let moves = match ins {
                Instr::Load { addr, .. } | Instr::WideLoad { addr, .. } | Instr::LoadWhere { addr, .. } => mine.contains(&addr),
                Instr::MemCopy { src, .. } => mine.contains(&src),
                Instr::Copy { dst, .. } | Instr::AddImm { dst, .. } | Instr::BinOp { dst, .. } => uses.place.get(&dst).is_some_and(|p| p.0 == s && p.1.is_none()),
                _ => false,
            };
            if moves {
                let mut to = |v: &mut VReg| {
                    if let Some(off) = known(*v) {
                        let a = fresh();
                        out.push(Instr::AddImm { dst: a, src: base, imm: off });
                        *v = a;
                    }
                };
                match &mut ins {
                    Instr::Load { addr, .. } | Instr::WideLoad { addr, .. } | Instr::LoadWhere { addr, .. } => to(addr),
                    Instr::Copy { src, .. } | Instr::AddImm { src, .. } => to(src),
                    Instr::BinOp { lhs, rhs, .. } => {
                        to(lhs);
                        to(rhs);
                    }
                    _ => {}
                }
            }
            if let Instr::MemCopy { dst, src, over, .. } = &mut ins
                && uses.place.get(src).is_some_and(|p| p.0 == s)
            {
                if let Some(off) = known(*src) {
                    let a = fresh();
                    out.push(Instr::AddImm { dst: a, src: base, imm: off });
                    *src = a;
                }
                // Out of a slot of its own the copy lay over nothing. Out of the source it may, where that can
                // be the same memory: in one slot, or through an address that a slot's may have become.
                *over |= match (uses.place.get(dst), from) {
                    (Some(to), Some(from)) => to.0 == from,
                    (Some(to), None) => uses.given[to.0],
                    (None, Some(from)) => uses.given[from],
                    (None, None) => true,
                };
            }
            out.push(ins);
        }
        b.instrs = out;
    }
}
