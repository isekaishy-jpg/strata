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

/// A function's name as the program writes it: `m3_parse` is `parse`, `m3_Vec__push_mono12` is
/// `Vec.push` (a method's type and name joined by a dot, a generic function's instance named as
/// the function).
pub fn readable(name: &str) -> String {
    let mut bare = name;
    if let Some(rest) = name.strip_prefix('m') {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with('_') {
            bare = &rest[digits + 1..];
        }
    }
    if let Some(at) = bare.rfind("_mono")
        && at + 5 < bare.len()
        && bare[at + 5..].bytes().all(|c| c.is_ascii_digit())
    {
        bare = &bare[..at];
    }
    // A name the compiler made itself (`__strata_test_3`) is left as it is.
    if bare.starts_with("__") { bare.to_string() } else { bare.replace("__", ".") }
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
        name: readable(&f.name).into(),
        ops,
        params: f.params.iter().map(|(r, _)| *r).collect(),
        vregs: f.vreg_types.clone(),
        slots: f.slots.iter().map(|s| (s.size, s.name.as_deref().map(Rc::from))).collect(),
        returns: f.ret_ty.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::readable;

    #[test]
    fn names_lose_their_module_number() {
        assert_eq!(readable("m12_parse_line"), "parse_line");
        assert_eq!(readable("m3_Vec__push_mono12"), "Vec.push");
        assert_eq!(readable("m4_Mutex__lock"), "Mutex.lock");
        assert_eq!(readable("__strata_test_110"), "__strata_test_110");
        assert_eq!(readable("main"), "main");
        assert_eq!(readable("max"), "max");
        assert_eq!(readable("m_x"), "m_x");
    }
}
