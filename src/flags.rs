//! What the processor's flags say besides its answers: whether a number passed 64 bits, and the carry.
//!
//! - Whether a sum or a product fits is asked by the arithmetic that works it out (`MathOp::asks`),
//!   where the two are put next to each other, with what goes by the answer right after.
//! - `x + (a < b)` is an addition with the carry of the comparison, and `x - (a < b)` one that takes
//!   it away, which is how a number of several words is added.
//!
//! It is done last, beside what else decides how instructions are written: no other pass sees a
//! `Sum`, a `Low`, a `Carry` or a `Borrow`.

use crate::ast::BinaryOp;
use crate::codegen::emit::{count_uses, for_each_term_use, for_each_use};
use crate::ir::{BasicBlock, Instr, IrFn, IrTy, MathOp, VReg};
use crate::opt::{count_defs, instr_def_any};

pub(crate) fn use_flags(f: &mut IrFn) {
    let (defs, uses) = (count_defs(f), count_uses(f));
    // Which values are a 1 and which a 0.
    let mut constant: Vec<Option<i64>> = vec![None; defs.len()];
    for i in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::ConstInt { dst, val } = *i
            && defs[dst] == 1
        {
            constant[dst] = Some(val);
        }
    }
    for b in &mut f.blocks {
        carries(b, &defs, &uses, &constant);
        overflows(b, &defs, &uses);
    }
}

fn carries(b: &mut BasicBlock, defs: &[usize], uses: &[usize], constant: &[Option<i64>]) {
    for k in 0..b.instrs.len() {
        let Instr::BinOp { dst, op: op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs, ty: IrTy::I64, .. } = b.instrs[k] else { continue };
        let made = |v: VReg| b.instrs[..k].iter().rposition(|i| instr_def_any(i) == Some(v)).filter(|_| defs[v] == 1 && uses[v] == 1);
        let carry = |v: VReg| {
            let mut at = made(v)?;
            // `if a < b { 1 } else { 0 }` is the comparison, and with the two the other way round its
            // opposite.
            let mut turned = false;
            if let Instr::Select { cond, yes, no, .. } = b.instrs[at] {
                turned = match (constant[yes], constant[no]) {
                    (Some(1), Some(0)) => false,
                    (Some(0), Some(1)) => true,
                    _ => return None,
                };
                at = made(cond)?;
            }
            let Instr::BinOp { op, lhs, rhs, ty: IrTy::I64, signed: false, .. } = b.instrs[at] else { return None };
            let (x, y) = match (op, turned) {
                (BinaryOp::Lt, false) | (BinaryOp::Ge, true) => (lhs, rhs),
                (BinaryOp::Gt, false) | (BinaryOp::Le, true) => (rhs, lhs),
                _ => return None,
            };
            (defs[x] == 1 && defs[y] == 1).then_some((x, y))
        };
        let found = match carry(rhs) {
            Some(c) => Some((c, lhs)),
            None if op == BinaryOp::Add => carry(lhs).map(|c| (c, rhs)),
            None => None,
        };
        let Some(((x, y), to)) = found else { continue };
        let op = if op == BinaryOp::Add { MathOp::Carry } else { MathOp::Borrow };
        b.instrs[k] = Instr::Math { dst, op, args: [to, x, y], ty: IrTy::I64 };
    }
}

fn overflows(b: &mut BasicBlock, defs: &[usize], uses: &[usize]) {
    let mut k = 0;
    while k < b.instrs.len() {
        let here = k;
        k += 1;
        let Instr::Math { dst, op, args: [x, y, _], .. } = b.instrs[here] else { continue };
        if !op.asks() || [dst, x, y].iter().any(|&v| defs[v] != 1) {
            continue;
        }
        // Down to the first that goes by it.
        let reads = |i: &Instr, v: VReg| {
            let mut any = false;
            for_each_use(i, |u| any |= u == v);
            any
        };
        let first = (here + 1..b.instrs.len()).find(|&i| reads(&b.instrs[i], dst));
        let mut by_end = false;
        for_each_term_use(&b.term, |u| by_end |= u == dst);
        if first.is_none() && !by_end {
            continue;
        }
        let to = first.unwrap_or(b.instrs.len());
        let ask = b.instrs.remove(here);
        b.instrs.insert(to - 1, ask);
        let at = to - 1;
        // And what works the number out right before it, if nothing reads that in between.
        let is_it = |i: &Instr| {
            let wanted = match op {
                MathOp::AddOver => BinaryOp::Add,
                MathOp::MulOver | MathOp::MulOverUnsigned => BinaryOp::Mul,
                _ => return false,
            };
            matches!(*i, Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, .. } if op == wanted && defs[dst] == 1 && ((lhs, rhs) == (x, y) || (lhs, rhs) == (y, x)))
        };
        let Some(number) = b.instrs[..at].iter().rposition(is_it) else { continue };
        let made = instr_def_any(&b.instrs[number]).expect("a number");
        if uses[made] == 0 || b.instrs[number + 1..at].iter().any(|i| reads(i, made)) {
            continue;
        }
        let it = b.instrs.remove(number);
        b.instrs.insert(
            at - 1,
            match op {
                MathOp::AddOver => Instr::Math { dst: made, op: MathOp::Sum, args: [x, y, x], ty: IrTy::I64 },
                MathOp::MulOverUnsigned => Instr::Math { dst: made, op: MathOp::Low, args: [x, y, x], ty: IrTy::I64 },
                _ => it,
            },
        );
    }
}

/// Whether the product at `at` is worked out with its unsigned high half, right before it.
fn low_of_mulx(instrs: &[Instr], at: usize) -> bool {
    let high = instrs[..at].iter().rposition(|i| !i.is_mark());
    high.is_some_and(|h| matches!(instrs[h], Instr::Math { op: MathOp::MulHigh, .. }) && crate::joined::low_half(instrs, h).is_some_and(|(low, _)| low == at))
}

/// Whether the instruction before the question at `k` has left its answer in the flags.
pub(crate) fn answered(instrs: &[Instr], k: usize) -> bool {
    let Instr::Math { op, args: [x, y, _], .. } = instrs[k] else { return false };
    let Some(at) = instrs[..k].iter().rposition(|i| !i.is_mark()) else { return false };
    let before = &instrs[at];
    let same = |a: VReg, b: VReg| (a, b) == (x, y) || (a, b) == (y, x);
    match (op, before) {
        // The low half of an unsigned product comes from `mulx`, which leaves the flags as they were.
        (MathOp::MulOver, &Instr::BinOp { op: BinaryOp::Mul, lhs, rhs, ty: IrTy::I64, .. }) => same(lhs, rhs) && !low_of_mulx(instrs, at),
        (MathOp::AddOver, &Instr::Math { op: MathOp::Sum, args, .. }) | (MathOp::MulOverUnsigned, &Instr::Math { op: MathOp::Low, args, .. }) => same(args[0], args[1]),
        _ => false,
    }
}
