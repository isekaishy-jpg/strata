//! Rows: arrays of numbers that fill whole registers (`crate::ir::row_type`), each one value from the
//! lowering on. The optimizer's passes move and share them as they do any value; here, after those, they
//! become the instructions on lanes that code is made from, with what only a row can gain done first.
//! `crate::wide` joins the arrays that are no rows, and the rows a program writes out by their items.

use crate::ast::BinaryOp;
use crate::codegen::emit::instr_def;
use crate::ir::*;
use crate::joined::writes_memory;
use crate::opt::{count_defs, instr_def_any, mem_size_bytes, remove_dead_redefinitions};
use crate::quick::HashMap;
use crate::wide::{Sum, new_value};

/// What one load of a row reads: from where, how many bytes, and as whole numbers of what size and sign
/// where it makes floats of them.
type Read = (Sum, i64, u8, Option<(MemSize, bool)>);

/// What is left of the groups joined, and rows, which the optimizer moved about as any value, made the
/// instructions on lanes that code is made from. Whether something was left that may be of no use now.
pub(crate) fn settle(f: &mut IrFn) -> bool {
    let rows = f.vreg_types.iter().any(|t| matches!(t, IrTy::Wide { .. }));
    let shorter = rows && by_their_comparisons(f) | by_known_amounts(f);
    let joined = crate::wide::widen(f);
    if !rows {
        return joined;
    }
    for ins in f.blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        *ins = match *ins {
            Instr::Load { dst, addr, size: size @ MemSize::Row { .. }, .. } => Instr::WideLoad { dst, addr, bytes: mem_size_bytes(size) as u8, whole: None },
            Instr::Store { addr, val, size: size @ MemSize::Row { .. } } => Instr::WideStore { addr, val, bytes: mem_size_bytes(size) as u8 },
            Instr::BinOp { dst, op, lhs, rhs, ty: ty @ IrTy::Wide { .. }, .. } => Instr::WideOp { dst, op, lhs, rhs, ty },
            Instr::Math { dst, op, args, ty: ty @ IrTy::Wide { .. } } => Instr::WideMath { dst, op, args, ty },
            _ => continue,
        };
    }
    shorter | joined | read_once(f)
}

/// An array read twice in a block, with nothing written between, is read once: each group reads for
/// itself.
fn read_once(f: &mut IrFn) -> bool {
    let defs = count_defs(f);
    let mut any = false;
    for b in &mut f.blocks {
        if b.instrs.iter().filter(|i| matches!(i, Instr::WideLoad { .. })).count() < 2 {
            continue;
        }
        let mut beside: HashMap<VReg, (Sum, i64)> = HashMap::default();
        let mut read: HashMap<Read, VReg> = HashMap::default();
        let of = |beside: &HashMap<VReg, (Sum, i64)>, v: VReg| beside.get(&v).cloned().unwrap_or((vec![v], 0));
        for ins in &mut b.instrs {
            match *ins {
                Instr::AddImm { dst, src, imm } if defs[dst] == 1 => {
                    let (base, off) = of(&beside, src);
                    beside.insert(dst, (base, off + imm));
                }
                Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } if defs[dst] == 1 => {
                    let ((mut base, off), (more, by)) = (of(&beside, lhs), of(&beside, rhs));
                    // (Addresses are sums of a few.)
                    if base.len() + more.len() <= 4 {
                        base.extend(more);
                        base.sort_unstable();
                        beside.insert(dst, (base, off + by));
                    }
                }
                Instr::WideLoad { dst, addr, bytes, whole } if defs[dst] == 1 => {
                    let (base, off) = of(&beside, addr);
                    match read.entry((base, off, bytes, whole)) {
                        std::collections::hash_map::Entry::Occupied(o) if f.vreg_types[*o.get()] == f.vreg_types[dst] => {
                            *ins = Instr::Copy { dst, src: *o.get() };
                            any = true;
                        }
                        std::collections::hash_map::Entry::Occupied(_) => {}
                        std::collections::hash_map::Entry::Vacant(v) => {
                            v.insert(dst);
                        }
                    }
                }
                _ if writes_memory(ins) => read.clear(),
                _ => {}
            }
            // An address that steps along is another from here on.
            if instr_def(ins).is_some_and(|d| defs[d] > 1) {
                beside.clear();
                read.clear();
            }
        }
    }
    any
}

/// The rows written out by their items, before the bytes read one after another are read as one
/// (`crate::joined::join_bytes`).
pub(crate) fn put_together(f: &mut IrFn) {
    if f.vreg_types.iter().any(|t| matches!(t, IrTy::Wide { .. })) {
        whole_again(f);
        in_words(f);
    }
}

/// Whole numbers joined are put together in general registers as far as eight bytes: into a row they go
/// one at a time, by the one part of the processor that also moves everything within a row.
fn in_words(f: &mut IrFn) {
    let defs = count_defs(f);
    let joins = |i: &Instr| matches!(i, Instr::Math { op: MathOp::Join, ty: IrTy::Wide { of, .. }, .. } if !of.is_float());
    for bi in 0..f.blocks.len() {
        if !f.blocks[bi].instrs.iter().any(joins) {
            continue;
        }
        // The register that has the bits of each row of eight bytes or fewer, and nothing above them.
        let mut word: HashMap<VReg, VReg> = HashMap::default();
        let mut out = Vec::with_capacity(f.blocks[bi].instrs.len());
        for ins in std::mem::take(&mut f.blocks[bi].instrs) {
            let Instr::Math { dst, op: MathOp::Join, args: [a, b, _], ty: ty @ IrTy::Wide { of, .. } } = ins else {
                out.push(ins);
                continue;
            };
            let half = ty.wide_bytes() / 2;
            if of.is_float() || half > 8 || defs[a] != 1 || defs[b] != 1 || defs[dst] != 1 {
                out.push(ins);
                continue;
            }
            // A number by itself has bits above its own, or may have.
            let mut bits = |v: VReg, out: &mut Vec<Instr>| match f.vreg_types[v] {
                IrTy::I64 if half == 8 => Some(v),
                IrTy::I64 => {
                    let dst = new_value(f, IrTy::I64);
                    out.push(Instr::Trunc { dst, src: v, size: of.one().0, signed: false });
                    Some(dst)
                }
                _ => word.get(&v).copied(),
            };
            let (Some(lo), Some(hi)) = (bits(a, &mut out), bits(b, &mut out)) else {
                out.push(ins);
                continue;
            };
            if half == 8 {
                out.push(Instr::Math { dst, op: MathOp::Join, args: [lo, hi, lo], ty });
                continue;
            }
            let (up, both) = (new_value(f, IrTy::I64), new_value(f, IrTy::I64));
            out.push(Instr::ShlImm { dst: up, src: hi, shift: 8 * half as u8 });
            out.push(Instr::BinOp { dst: both, op: BinaryOp::BitOr, lhs: lo, rhs: up, ty: IrTy::I64, signed: false });
            word.insert(dst, both);
            // For what takes it as a row.
            out.push(Instr::Math { dst, op: MathOp::Word, args: [both; 3], ty });
        }
        f.blocks[bi].instrs = out;
    }
}

/// A row every number of which was put in one after another is put together two and two. Within a block,
/// as `by_their_comparisons`.
fn whole_again(f: &mut IrFn) -> bool {
    let defs = count_defs(f);
    let puts = |i: &Instr| matches!(i, Instr::Math { op: MathOp::Put(_), .. });
    let mut any = false;
    for bi in 0..f.blocks.len() {
        if !f.blocks[bi].instrs.iter().any(puts) {
            continue;
        }
        // What each row has been given, by its number, as it is by now; and the value a variable has.
        let mut given: HashMap<VReg, Vec<Option<VReg>>> = HashMap::default();
        let mut now_is: HashMap<VReg, VReg> = HashMap::default();
        let mut out = Vec::with_capacity(f.blocks[bi].instrs.len());
        for ins in std::mem::take(&mut f.blocks[bi].instrs) {
            let Instr::Math { dst, op: MathOp::Put(i), args: [row, v, _], ty: ty @ IrTy::Wide { of, n } } = ins else {
                let copied = if let Instr::Copy { src, .. } = ins { given.get(&src).cloned() } else { None };
                if let Some(d) = instr_def_any(&ins) {
                    given.remove(&d);
                    now_is.remove(&d);
                    if let Instr::Copy { src, .. } = ins
                        && defs[src] == 1
                    {
                        now_is.insert(d, src);
                    }
                    if let Some(has) = copied {
                        given.insert(d, has);
                    }
                }
                out.push(ins);
                continue;
            };
            // Not through the variable, so that nothing is left to read what it was on the way.
            let row = now_is.get(&row).copied().unwrap_or(row);
            let ins = Instr::Math { dst, op: MathOp::Put(i), args: [row, v, row], ty };
            let mut has = given.get(&row).cloned().unwrap_or_else(|| vec![None; n as usize]);
            has[i as usize] = (defs[v] == 1).then_some(v);
            if let Some(mut now) = has.iter().copied().collect::<Option<Vec<VReg>>>() {
                let mut len = 1;
                while now.len() > 2 {
                    len *= 2;
                    let part = IrTy::Wide { of, n: len };
                    now = now
                        .chunks(2)
                        .map(|two| {
                            let dst = new_value(f, part);
                            out.push(Instr::Math { dst, op: MathOp::Join, args: [two[0], two[1], two[0]], ty: part });
                            dst
                        })
                        .collect();
                }
                out.push(Instr::Math { dst, op: MathOp::Join, args: [now[0], now[1], now[0]], ty });
                any = true;
            } else {
                out.push(ins);
            }
            now_is.remove(&dst);
            given.insert(dst, has);
        }
        f.blocks[bi].instrs = out;
    }
    if any {
        // The rows on the way there.
        remove_dead_redefinitions(f);
    }
    any
}

/// A row shifted by an amount that is known takes it in the instruction.
fn by_known_amounts(f: &mut IrFn) -> bool {
    let defs = count_defs(f);
    let shifts = |i: &Instr| matches!(i, Instr::Math { op: MathOp::Up | MathOp::Down, .. });
    if !f.blocks.iter().flat_map(|b| &b.instrs).any(shifts) {
        return false;
    }
    let mut known: HashMap<VReg, u8> = HashMap::default();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::ConstInt { dst, val: val @ 0..64 } = *ins
            && defs[dst] == 1
        {
            known.insert(dst, val as u8);
        }
    }
    let mut any = false;
    for ins in f.blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        if let Instr::Math { op: op @ (MathOp::Up | MathOp::Down), args, .. } = ins
            && let Some(&by) = known.get(&args[1])
        {
            *op = if *op == MathOp::Up { MathOp::UpBy(by) } else { MathOp::DownBy(by) };
            args[1] = args[0];
            args[2] = args[0];
            any = true;
        }
    }
    any
}

/// A row of `bool`s just made of a comparison's bits is asked for its bits again, or chooses: the bits
/// and the comparison are still there. Within a block, where what made it stands before and once.
fn by_their_comparisons(f: &mut IrFn) -> bool {
    let defs = count_defs(f);
    let types = &f.vreg_types;
    let mut any = false;
    for b in &mut f.blocks {
        let mut made: HashMap<VReg, Instr> = HashMap::default();
        for ins in &mut b.instrs {
            let bits_of = |v: VReg| match made.get(&v) {
                Some(&Instr::Math { op: MathOp::Bools, args, .. }) if defs[args[0]] == 1 => Some(args[0]),
                _ => None,
            };
            match *ins {
                Instr::Math { dst, op: MathOp::Mask, args, ty: IrTy::Wide { .. } } => {
                    if let Some(&Instr::Math { op: MathOp::Holds(op), args: [lhs, rhs, _], .. }) = made.get(&args[0])
                        && defs[lhs] == 1
                        && defs[rhs] == 1
                    {
                        *ins = Instr::WideMask { dst, op, lhs, rhs, ty: types[lhs] };
                        any = true;
                    }
                }
                Instr::Math { dst, op: MathOp::Mask, args, .. } => {
                    if let Some(src) = bits_of(args[0]) {
                        *ins = Instr::Copy { dst, src };
                        any = true;
                    }
                }
                Instr::WideSelect { dst, op: BinaryOp::Ne, args: [l, r, yes, no], ty } => {
                    let zero = matches!(made.get(&r), Some(Instr::Splat { src, .. }) if matches!(made.get(src), Some(Instr::ConstFloat { val: 0.0, .. } | Instr::ConstInt { val: 0, .. })));
                    // The `bool`s, which may have been made as wide as what is chosen.
                    let bools = match made.get(&l) {
                        Some(&Instr::Math { op: MathOp::Spread(MemSize::B1, false) | MathOp::Extend, args, .. }) => args[0],
                        _ => l,
                    };
                    let compared = match made.get(&bools) {
                        Some(&Instr::Math { op: MathOp::Holds(op), args: [lhs, rhs, _], .. }) => Some((op, lhs, rhs)),
                        _ => match bits_of(bools).and_then(|bits| made.get(&bits)) {
                            Some(&Instr::WideMask { op, lhs, rhs, .. }) => Some((op, lhs, rhs)),
                            _ => None,
                        },
                    };
                    if zero
                        && let Some((op, lhs, rhs)) = compared
                        && types[lhs].items() == ty.items()
                        && types[lhs].wide_bytes() == ty.wide_bytes()
                        && defs[lhs] == 1
                        && defs[rhs] == 1
                    {
                        *ins = Instr::WideSelect { dst, op, args: [lhs, rhs, yes, no], ty };
                        any = true;
                    }
                }
                _ => {}
            }
            if let Some(d) = instr_def(ins)
                && defs[d] == 1
                && matches!(ins, Instr::Math { op: MathOp::Bools | MathOp::Holds(_) | MathOp::Extend | MathOp::Spread(..), .. } | Instr::WideMask { .. } | Instr::Splat { .. } | Instr::ConstFloat { .. } | Instr::ConstInt { .. })
            {
                made.insert(d, ins.clone());
            }
        }
    }
    any
}
