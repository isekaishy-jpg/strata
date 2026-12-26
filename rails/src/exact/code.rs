//! A function's IR decoded once for running: its instructions in one flat list, each terminator
//! with the places it goes to as positions in that list (REFERENCE.md §12, "Speed: two engines").

use std::rc::Rc;

use strata::ir::{Instr, IrFn, IrTy, TailTarget, Terminator, VReg};

pub enum Op {
    I(Instr),
    Jump(usize),
    Branch { cond: VReg, then_at: usize, else_at: usize },
    Ret(Option<VReg>),
    Tail { target: TailTarget, args: Vec<(VReg, IrTy)> },
    Switch { val: VReg, lo: i64, targets: Vec<usize>, default: usize },
    /// The end of a block the code never leaves by a terminator: nothing reaches it.
    Unreached,
}

pub struct Code {
    pub name: Rc<str>,
    pub ops: Vec<Op>,
    pub params: Vec<VReg>,
    pub vregs: Vec<IrTy>,
    /// Each stack slot's size and what it holds.
    pub slots: Vec<(usize, Option<Rc<str>>)>,
    pub returns: bool,
}

pub fn decode(f: &IrFn) -> Code {
    // Where each block starts once laid out, by block number.
    let mut starts = vec![usize::MAX; f.blocks.iter().map(|b| b.id + 1).max().unwrap_or(0)];
    let mut at = 0;
    for b in &f.blocks {
        starts[b.id] = at;
        at += b.instrs.len() + 1;
    }
    let to = |b: usize| starts[b];
    let mut ops = Vec::with_capacity(at);
    for b in &f.blocks {
        ops.extend(b.instrs.iter().cloned().map(Op::I));
        ops.push(match &b.term {
            Terminator::None => Op::Unreached,
            Terminator::Jump(t) => Op::Jump(to(*t)),
            Terminator::Branch { cond, then_bb, else_bb } => Op::Branch { cond: *cond, then_at: to(*then_bb), else_at: to(*else_bb) },
            Terminator::Ret(v) => Op::Ret(v.map(|(r, _)| r)),
            Terminator::TailCall { target, args } => Op::Tail { target: *target, args: args.clone() },
            Terminator::Switch { val, lo, targets, default } => {
                Op::Switch { val: *val, lo: *lo, targets: targets.iter().map(|t| to(*t)).collect(), default: to(*default) }
            }
        });
    }
    Code {
        name: strata::diag::readable(&f.name).into(),
        ops,
        params: f.params.iter().map(|(r, _)| *r).collect(),
        vregs: f.vreg_types.clone(),
        slots: f.slots.iter().map(|s| (s.size, s.name.as_deref().map(Rc::from))).collect(),
        returns: f.ret_ty.is_some(),
    }
}
