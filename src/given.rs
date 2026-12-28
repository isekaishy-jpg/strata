//! A small record given back in registers.
//!
//! A function that returns a record is lowered to write it through a pointer its caller passes
//! (`IrFn::has_sret`), which is what Windows does and what every pass before this one sees. One whose
//! record is a few numbers (`?T`, `str`, a slice, a pair, `T ! E`) is changed here, with every call of
//! it: it ends with `Instr::Give`, which puts each number in a register of its own, and a call is
//! followed by an `Instr::Taken` for each. Both sides still keep the record in memory as this leaves
//! them; the passes that take such memory apart then find nothing holds its address.
//!
//! A number to a register, and not eight bytes to one as C has it on Linux: two numbers of four bytes
//! written apart and read as one of eight are waited for.
//!
//! It is Strata's own rule (`CallConv::Strata`), made once the functions are written into their callers
//! and kept from everything outside: what foreign code calls is a wrapper that calls this way.

use crate::quick::{HashMap, HashSet};

use crate::ast::BinaryOp;
use crate::codegen::x86_64::{Reg, Xmm};
use crate::ir::{Gives, Instr, IrFn, IrProgram, IrTy, MathOp, MemSize, Part, StackSlot, Terminator, VReg};
use crate::opt::{count_defs, mem_size_bytes, reachable_preds_and_doms};
use crate::types::{Ty, TypeTable};

/// The registers the numbers come back in: those that are not floats, and those that are. More of the
/// first was measured to gain nothing.
pub(crate) const WHOLE: [Reg; 2] = [Reg::Rax, Reg::Rdx];
pub(crate) const FLOATS: [Xmm; 4] = [Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm2, Xmm::Xmm3];

/// Where each of these numbers goes: the next register of its kind.
pub(crate) fn registers(types: impl Iterator<Item = IrTy>) -> impl Iterator<Item = Result<Reg, Xmm>> {
    let (mut whole, mut floats) = (WHOLE.into_iter(), FLOATS.into_iter());
    types.map(move |ty| match ty {
        IrTy::I64 => Ok(whole.next().expect("no more than come back")),
        _ => Err(floats.next().expect("no more than come back")),
    })
}

pub(crate) fn type_of(size: MemSize) -> IrTy {
    match size {
        MemSize::F32 => IrTy::F32,
        MemSize::F64 => IrTy::F64,
        MemSize::Row { of, n } => IrTy::Wide { of, n },
        _ => IrTy::I64,
    }
}

/// Change the program. Gives which functions are not as they were.
pub(crate) fn give_in_registers(prog: &mut IrProgram) -> Vec<bool> {
    let gives: Vec<Option<Gives>> = prog.functions.iter().map(|f| f.gives.filter(|_| f.has_sret && !f.blocks.is_empty())).collect();
    let mut changed = vec![false; prog.functions.len()];
    for f in &mut prog.functions {
        changed[f.id] = change(f, &gives);
    }
    changed
}

fn new(f: &mut IrFn, ty: IrTy) -> VReg {
    f.vreg_types.push(ty);
    f.vreg_types.len() - 1
}

fn change(f: &mut IrFn, gives: &[Option<Gives>]) -> bool {
    let given_by = |ins: &Instr| match *ins {
        Instr::Call { fn_id, .. } => gives[fn_id],
        Instr::CallIndirect { gives, .. } => gives,
        _ => None,
    };
    let own = gives[f.id];
    if own.is_none() && !f.blocks.iter().flat_map(|b| &b.instrs).any(|i| given_by(i).is_some()) {
        return false;
    }
    if own.is_some() {
        // A function that goes round as a loop, where it called itself, hands itself the same place again.
        let at = f.params[0].0;
        for b in &mut f.blocks {
            b.instrs.retain(|i| !matches!(*i, Instr::Copy { dst, src } if dst == at && src == at));
        }
    }
    // What another function gives and this one gives on: the call and the return stay next to each
    // other, so that the call can still be a jump.
    let passed_on: Vec<Option<usize>> = match own {
        Some(own) => crate::opt::calls_given_on(f).into_iter().enumerate().map(|(b, at)| at.filter(|&at| given_by(&f.blocks[b].instrs[at]) == Some(own))).collect(),
        None => vec![None; f.blocks.len()],
    };
    // Each address a record is kept at, and what travels of it.
    let mut travels = Vec::new();
    let mut shift = 0;
    if let Some(own) = own {
        let (at, _) = f.params.remove(0);
        travels.push((at, own));
        f.has_sret = false;
        let slot = f.slots.len();
        f.slots.push(StackSlot { id: slot, size: own.size as usize, align: own.align as usize, name: None, local: None });
        // Where an address is made is the one place it is written.
        let first = if count_defs(f)[at] == 0 { at } else { new(f, IrTy::I64) };
        if first != at {
            f.blocks[0].instrs.insert(0, Instr::Copy { dst: at, src: first });
            shift += 1;
        }
        f.blocks[0].instrs.insert(0, Instr::SlotAddr { dst: first, slot });
        shift += 1;
        for b in 0..f.blocks.len() {
            if !matches!(f.blocks[b].term, Terminator::Ret(None)) {
                continue;
            }
            let mut vals = Vec::new();
            for &Part { off, size, .. } in own.parts() {
                let (addr, dst) = (new(f, IrTy::I64), new(f, type_of(size)));
                f.blocks[b].instrs.push(Instr::AddImm { dst: addr, src: at, imm: off as i64 });
                f.blocks[b].instrs.push(Instr::Load { dst, addr, size, signed: false });
                vals.push((dst, type_of(size)));
            }
            f.blocks[b].instrs.push(Instr::Give { vals });
        }
    }
    for (b, on) in passed_on.into_iter().enumerate() {
        let on = on.map(|at| if b == 0 { at + shift } else { at });
        let old = std::mem::take(&mut f.blocks[b].instrs);
        let mut out = Vec::with_capacity(old.len() + 8);
        for (k, mut ins) in old.into_iter().enumerate() {
            let Some(g) = given_by(&ins) else {
                out.push(ins);
                continue;
            };
            let (Instr::Call { args, .. } | Instr::CallIndirect { args, .. }) = &mut ins else { unreachable!("only a call gives a record") };
            let (to, _) = args.remove(0);
            travels.push((to, g));
            out.push(ins);
            let taken: Vec<(VReg, IrTy)> = g.parts().iter().map(|p| (new(f, type_of(p.size)), type_of(p.size))).collect();
            out.extend(taken.iter().enumerate().map(|(k, &(dst, _))| Instr::Taken { dst, from: place(&g, k), size: g.parts()[k].size }));
            if on == Some(k) {
                out.push(Instr::Give { vals: taken });
                f.blocks[b].term = Terminator::Ret(None);
                break;
            }
            for (&(val, _), &Part { off, size, .. }) in taken.iter().zip(g.parts()) {
                let addr = new(f, IrTy::I64);
                out.push(Instr::AddImm { dst: addr, src: to, imm: off as i64 });
                out.push(Instr::Store { addr, val, size });
            }
        }
        f.blocks[b].instrs = out;
    }
    one_size(f, travels);
    true
}

/// Which register number `k` of a record comes back in: its place among those of its kind.
fn place(g: &Gives, k: usize) -> u8 {
    let float = |k: usize| type_of(g.parts()[k].size) != IrTy::I64;
    (0..k).filter(|&i| float(i) == float(k)).count() as u8
}

/// A `T ! E` has its value and its error in one place, and they need not be of one size or kind. Each is
/// read and written here as the one number that travels, so that the place is one value.
fn one_size(f: &mut IrFn, travels: Vec<(VReg, Gives)>) {
    let defs = count_defs(f);
    // Where each address is: the slot, and how far into it.
    let mut at: Vec<Option<(usize, i64)>> = vec![None; f.vreg_types.len()];
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        match *ins {
            Instr::SlotAddr { dst, slot } if defs[dst] == 1 => at[dst] = Some((slot, 0)),
            Instr::AddImm { dst, src, imm } if defs[dst] == 1 => at[dst] = at[src].map(|(s, o)| (s, o + imm)),
            _ => {}
        }
    }
    // What travels, by where it is kept.
    let mut kept: HashMap<(usize, i64), Part> = HashMap::default();
    for pair in travels {
        if let Some((slot, 0)) = at[pair.0] {
            for part in pair.1.parts().iter().filter(|p| !matches!(p.size, MemSize::Row { .. })) {
                kept.insert((slot, part.off as i64), *part);
            }
        }
    }
    let clear = clear_before(f, &defs, &at, &kept);
    for (b, clear) in clear.iter().enumerate() {
        for (k, ins) in std::mem::take(&mut f.blocks[b].instrs).into_iter().enumerate() {
            let (addr, size) = match ins {
                Instr::Load { addr, size, .. } | Instr::Store { addr, size, .. } => (addr, size),
                _ => {
                    f.blocks[b].instrs.push(ins);
                    continue;
                }
            };
            let part = at.get(addr).copied().flatten().and_then(|place| kept.get(&place)).filter(|p| p.size != size && mem_size_bytes(size) <= mem_size_bytes(p.size));
            let (whole, kind) = (|size: MemSize| type_of(size) == IrTy::I64, |size: MemSize| type_of(size));
            match (ins, part.copied()) {
                (Instr::Load { dst, signed, .. }, Some(p)) => {
                    let mut v = new(f, kind(p.size));
                    let mut out = vec![Instr::Load { dst: v, addr, size: p.size, signed: false }];
                    if !whole(p.size) {
                        let bits = new(f, IrTy::I64);
                        out.push(Instr::Math { dst: bits, op: MathOp::Bits, args: [v; 3], ty: kind(p.size) });
                        v = bits;
                    }
                    out.push(match whole(size) {
                        true => Instr::Trunc { dst, src: v, size, signed },
                        false => Instr::Math { dst, op: MathOp::FromBits, args: [v; 3], ty: kind(size) },
                    });
                    f.blocks[b].instrs.extend(out);
                }
                // The rest of the place stays as it was: this may be some bytes of the larger number,
                // written through its address. One made anew has cleared it (`ir.rs`, `clear_shared`).
                (Instr::Store { val, .. }, Some(p)) if p.shared => {
                    let mut v = val;
                    let mut out = Vec::new();
                    if !whole(size) {
                        let bits = new(f, IrTy::I64);
                        out.push(Instr::Math { dst: bits, op: MathOp::Bits, args: [v; 3], ty: kind(size) });
                        v = bits;
                    }
                    if mem_size_bytes(size) < mem_size_bytes(p.size) {
                        let low = new(f, IrTy::I64);
                        out.push(Instr::Trunc { dst: low, src: v, size, signed: false });
                        v = low;
                    }
                    if mem_size_bytes(size) < mem_size_bytes(p.size) && !clear.contains(&k) {
                        let mut old = new(f, kind(p.size));
                        out.push(Instr::Load { dst: old, addr, size: p.size, signed: false });
                        if !whole(p.size) {
                            let bits = new(f, IrTy::I64);
                            out.push(Instr::Math { dst: bits, op: MathOp::Bits, args: [old; 3], ty: kind(p.size) });
                            old = bits;
                        }
                        let [mask, rest, both] = [(); 3].map(|_| new(f, IrTy::I64));
                        out.push(Instr::ConstInt { dst: mask, val: -1 << (8 * mem_size_bytes(size)) });
                        out.push(Instr::BinOp { dst: rest, op: BinaryOp::BitAnd, lhs: old, rhs: mask, ty: IrTy::I64, signed: false });
                        out.push(Instr::BinOp { dst: both, op: BinaryOp::BitOr, lhs: rest, rhs: v, ty: IrTy::I64, signed: false });
                        v = both;
                    }
                    if !whole(p.size) {
                        let made = new(f, kind(p.size));
                        out.push(Instr::Math { dst: made, op: MathOp::FromBits, args: [v; 3], ty: kind(p.size) });
                        v = made;
                    }
                    out.push(Instr::Store { addr, val: v, size: p.size });
                    f.blocks[b].instrs.extend(out);
                }
                (ins, _) => f.blocks[b].instrs.push(ins),
            }
        }
    }
}

/// For each block, the stores in it into a place of `kept` that two numbers share which come to it clear:
/// all of it was set to 0 on every way there, and nothing has been written to it since.
fn clear_before(f: &IrFn, defs: &[usize], at: &[Option<(usize, i64)>], kept: &HashMap<(usize, i64), Part>) -> Vec<HashSet<usize>> {
    let mut found = vec![HashSet::default(); f.blocks.len()];
    let shared: Vec<((usize, i64), MemSize)> = kept.iter().filter(|(_, p)| p.shared).map(|(&place, p)| (place, p.size)).collect();
    if shared.is_empty() {
        return found;
    }
    // What others hold the address of, they may write.
    let slot_at = crate::once::slot_addresses(f, defs);
    let given = crate::once::escaping_slots(f, defs, &slot_at);
    let mut zero = HashSet::default();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        match *ins {
            Instr::ConstInt { dst, val: 0 } if defs[dst] == 1 => _ = zero.insert(dst),
            Instr::ConstFloat { dst, val } if defs[dst] == 1 && val.to_bits() == 0 => _ = zero.insert(dst),
            _ => {}
        }
    }
    let (preds, _) = reachable_preds_and_doms(f);
    for (place, size) in shared.into_iter().filter(|((slot, _), _)| !given.contains(slot)) {
        // Whether it is clear after `ins`, where it was as `clear` says before.
        let after = |ins: &Instr, clear: bool| match *ins {
            Instr::Store { addr, val, size: s } if at.get(addr) == Some(&Some(place)) => s == size && zero.contains(&val),
            Instr::Store { addr: to, .. } | Instr::WideStore { addr: to, .. } | Instr::StoreWhere { addr: to, .. } | Instr::MemCopy { dst: to, .. } | Instr::MemZero { dst: to, .. } => {
                let (from, to) = (place.1, at.get(to).copied().flatten());
                let len = match *ins {
                    Instr::Store { size, .. } => mem_size_bytes(size),
                    _ => i64::MAX / 4,
                };
                clear && to.is_none_or(|(slot, off)| slot != place.0 || off + len <= from || off >= from + mem_size_bytes(size))
            }
            _ => clear,
        };
        let ends = |b: usize, clear: bool| f.blocks[b].instrs.iter().fold(clear, |clear, ins| after(ins, clear));
        let mut out = vec![true; f.blocks.len()];
        let comes = |b: usize, out: &[bool]| b != 0 && preds[b].iter().all(|&p| out[p]);
        loop {
            let mut changed = false;
            for b in 0..f.blocks.len() {
                let now = ends(b, comes(b, &out));
                changed |= now != out[b];
                out[b] = now;
            }
            if !changed {
                break;
            }
        }
        for (b, found) in found.iter_mut().enumerate() {
            let mut clear = comes(b, &out);
            for (k, ins) in f.blocks[b].instrs.iter().enumerate() {
                if clear && matches!(*ins, Instr::Store { addr, .. } if at.get(addr) == Some(&Some(place))) {
                    found.insert(k);
                }
                clear = after(ins, clear);
            }
        }
    }
    found
}

/// How a record of type `ty` comes back: the numbers it is made of, or nothing for one that is not a
/// few numbers.
pub(crate) fn gives(types: &TypeTable, ty: &Ty) -> Option<Gives> {
    // One set apart in memory by its alignment is larger than its numbers.
    if !ty.is_aggregate() || types.size_of(ty) > 32 || types.align_of(ty) > 8 {
        return None;
    }
    let mut parts = Vec::new();
    take_apart(types, ty, 0, &mut parts)?;
    let floats = parts.iter().filter(|p| type_of(p.size) != IrTy::I64).count();
    if parts.is_empty() || parts.len() > FLOATS.len() || parts.len() - floats > WHOLE.len() {
        return None;
    }
    let mut g = Gives { parts: [parts[0]; 4], count: parts.len() as u8, size: types.size_of(ty) as u8, align: types.align_of(ty) as u8 };
    g.parts[..parts.len()].copy_from_slice(&parts);
    Some(g)
}

/// How each half of a 16-byte value given in two registers is read and written. A half that is one number and room
/// left over goes as that number: a `?i64` whose byte was just written, read as eight bytes, would be waited for.
pub(crate) fn halves(types: &TypeTable, ty: &Ty) -> [(IrTy, MemSize); 2] {
    let mut parts = Vec::new();
    let known = take_apart(types, ty, 0, &mut parts).is_some();
    [0, 8].map(|at| {
        let mut here = parts.iter().filter(|p| (at..at + 8).contains(&p.off));
        match (here.next(), here.next()) {
            (Some(p), None) if known && p.off == at && !p.shared && mem_size_bytes(p.size) <= 8 => (type_of(p.size), p.size),
            _ => (IrTy::I64, MemSize::B8),
        }
    })
}

fn take_apart(types: &TypeTable, ty: &Ty, off: usize, out: &mut Vec<Part>) -> Option<()> {
    if out.len() > 4 || off > 32 {
        return None;
    }
    let part = |off: usize, size: MemSize| Part { off: off as u8, size, shared: false };
    match ty.base() {
        Ty::Void => {}
        Ty::Slice(_) | Ty::Interface(_) => out.extend([part(off, MemSize::B8), part(off + 8, MemSize::B8)]),
        Ty::Optional(inner) if !ty.is_optional_pointer() => {
            take_apart(types, inner, off, out)?;
            out.push(part(off + types.opt_flag_offset(ty.base()), MemSize::B1));
        }
        // One row, in one register.
        Ty::Array { elem, len } if let Some(row) = crate::ir::row_type(*len, elem.base()).filter(|r| r.wide_bytes() == types.size_of(ty)) => {
            out.push(part(off, row.row_size()));
        }
        Ty::Array { elem, len } if *len <= 4 => {
            for i in 0..*len {
                take_apart(types, elem, off + i * types.size_of(elem), out)?;
            }
        }
        Ty::Struct(id) => {
            let s = &types.structs[*id];
            // What is kept in one place with something else, or in some bits of it, is not a number by
            // itself.
            if s.overlay || s.fields.iter().any(|f| f.bits.is_some()) {
                return None;
            }
            for field in &s.fields {
                take_apart(types, &field.ty, off + field.offset, out)?;
            }
        }
        Ty::ErrorUnion { ok, err } => {
            out.push(part(off, tag_size(types.tag_size(ty.base()))));
            one_of(types, &[(ok, 0), (err, 0)], off + types.error_payload_offset(ty.base()), out)?;
        }
        Ty::Union(id) => {
            let u = &types.unions[*id];
            out.push(part(off, tag_size(types.tag_size(ty.base()))));
            let mut kinds = Vec::new();
            for v in &u.variants {
                match &v.payload_tys[..] {
                    [] => {}
                    [one] => kinds.push((one, v.payload_offsets[0])),
                    _ => return None,
                }
            }
            one_of(types, &kinds, off, out)?;
        }
        Ty::Array { .. } => return None,
        _ => out.push(part(off, crate::ir::mem_size_of(ty.base()))),
    }
    Some(())
}

/// Values of which there is one at a time, in one place: the one of most numbers, whose first has to be
/// as large as any other that stands alone.
fn one_of(types: &TypeTable, kinds: &[(&Ty, usize)], off: usize, out: &mut Vec<Part>) -> Option<()> {
    let mut all = Vec::new();
    for &(ty, at) in kinds {
        let mut parts = Vec::new();
        take_apart(types, ty, off + at, &mut parts)?;
        if !parts.is_empty() {
            all.push(parts);
        }
    }
    let Some(most) = (0..all.len()).max_by_key(|&i| (all[i].len(), all[i].iter().map(|p| mem_size_bytes(p.size)).max(), std::cmp::Reverse(i))) else { return Some(()) };
    let mut whole = all.swap_remove(most);
    for other in &all {
        let [o] = other[..] else { return None };
        // (A number is no part of a row's register.)
        if whole.iter().chain([&o]).any(|p| matches!(p.size, MemSize::Row { .. })) {
            return None;
        }
        let first = &mut whole[0];
        if o.off != first.off || mem_size_bytes(o.size) > mem_size_bytes(first.size) {
            return None;
        }
        first.shared |= o.size != first.size;
    }
    out.extend(whole);
    Some(())
}

fn tag_size(bytes: usize) -> MemSize {
    match bytes {
        1 => MemSize::B1,
        2 => MemSize::B2,
        4 => MemSize::B4,
        _ => MemSize::B8,
    }
}
