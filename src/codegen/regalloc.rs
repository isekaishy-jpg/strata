//! Register assignment for the x86-64 emitter.
//!
//! `assign_registers` decides which values live in registers. It works from exact
//! lifetimes: two values conflict only if one is written while the other is still needed.
//!
//! Every finished assignment is then checked by `check_assignment`, which uses none of
//! that analysis, so a mistake in it cannot hide itself.

use crate::ast::{BinaryOp, UnaryOp};
use crate::builtins::Intrinsic;
use crate::codegen::emit::{
    INLINE_BLOCK_BYTES, Loc, Made, for_each_term_use, for_each_use, instr_def,
};
use crate::codegen::x86_64::{Reg, Xmm};
use crate::ir::{BasicBlock, BlockId, Instr, IrFn, IrTy, Kind, MathOp, MemSize, TailTarget, Terminator, VReg};
use crate::types::FnId;
use crate::quick::HashMap;

// ------------------------------------------------------------------ registers

/// A set of registers, one bit each: the general ones by their number, then the float ones.
pub(super) type RegSet = u32;

pub(super) const fn general(r: Reg) -> RegSet {
    1 << r as u32
}

pub(super) const fn float(x: Xmm) -> RegSet {
    1 << (16 + x as u32)
}

const fn every(general_ones: &[Reg], float_ones: &[Xmm]) -> RegSet {
    let (mut set, mut i) = (0, 0);
    while i < general_ones.len() {
        set |= general(general_ones[i]);
        i += 1;
    }
    i = 0;
    while i < float_ones.len() {
        set |= float(float_ones[i]);
        i += 1;
    }
    set
}

/// Registers a call does not preserve. A value may be kept in one if it is not needed after a call
/// that happens while it is live, nor live at an instruction that works in that register
/// (`works_in`).
///
/// In the order they are offered. The argument registers come late, so a value with no reason to be
/// in one leaves them free, and RAX, where results arrive and leave, last.
pub(super) const VOLATILE_REGS: [Reg; 7] = [Reg::R10, Reg::R9, Reg::R8, Reg::R11, Reg::Rdx, Reg::Rcx, Reg::Rax];
pub(super) const VOLATILE_XMMS: [Xmm; 6] = [Xmm::Xmm4, Xmm::Xmm5, Xmm::Xmm3, Xmm::Xmm2, Xmm::Xmm1, Xmm::Xmm0];

/// Float registers that Windows has a call keep and Strata does not: a function of the program uses
/// them as it likes, and they are kept only in a call of foreign code. One that foreign code calls
/// (`IrFn::outside`) puts back those it or what it calls writes.
pub(super) const LENT_XMMS: [Xmm; 6] = [Xmm::Xmm6, Xmm::Xmm7, Xmm::Xmm8, Xmm::Xmm9, Xmm::Xmm10, Xmm::Xmm11];

/// General registers a call preserves. A function saves the ones it uses.
pub(super) const PRESERVED_REGS: [Reg; 7] = [Reg::Rbx, Reg::Rsi, Reg::Rdi, Reg::R12, Reg::R13, Reg::R14, Reg::R15];

/// Float registers every call preserves.
pub(super) const PRESERVED_XMMS: [Xmm; 4] = [
    Xmm::Xmm12,
    Xmm::Xmm13,
    Xmm::Xmm14,
    Xmm::Xmm15,
];

/// The registers the first four arguments are passed in, in order.
pub(super) const ARGUMENT_REGS: [Reg; 4] = [Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9];
pub(super) const ARGUMENT_XMMS: [Xmm; 4] = [Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm2, Xmm::Xmm3];

/// What a call of a function of the program leaves in an unknown state, by the function: the registers
/// its code writes and does not put back. Nothing for one not written yet, one that comes to call
/// itself say, of which every call loses `LOST_IN_ANY`.
#[derive(Default)]
pub(super) struct Lost(Vec<Option<RegSet>>);

impl Lost {
    pub(super) fn new(functions: usize) -> Self {
        Lost(vec![None; functions])
    }

    /// Function `id` is written, and writes these itself.
    pub(super) fn written(&mut self, id: FnId, registers: RegSet) {
        self.0[id] = Some(registers & LOST_IN_ANY);
    }

    pub(super) fn of(&self, id: FnId) -> RegSet {
        self.0.get(id).copied().flatten().unwrap_or(LOST_IN_ANY)
    }

    /// What is lost in the call `ins` is, the registers its arguments are put in among them, or nothing
    /// for another instruction.
    pub(super) fn by(&self, ins: &Instr) -> RegSet {
        match ins {
            Instr::Call { fn_id, args, .. } => {
                let passed = args.iter().take(4).enumerate().map(|(i, a)| if a.1 == IrTy::I64 { general(ARGUMENT_REGS[i]) } else { float(ARGUMENT_XMMS[i]) });
                passed.fold(self.of(*fn_id), |set, r| set | r)
            }
            Instr::CallExtern { .. } => LOST_IN_A_CALL,
            Instr::CallIndirect { .. } => LOST_IN_ANY,
            _ => 0,
        }
    }
}

/// What a call of foreign code leaves in an unknown state, as Windows lets it.
pub(super) const LOST_IN_A_CALL: RegSet = every(&VOLATILE_REGS, &VOLATILE_XMMS);

/// What a call of the program's own may: all else is put back by the function that writes it.
pub(super) const LOST_IN_ANY: RegSet = LOST_IN_A_CALL | every(&[], &LENT_XMMS);

/// Every register of floats: none keeps more than its lower 16 bytes over a call. Windows preserves no
/// more of them, and the caller clears the upper halves (`vzeroupper`).
const ALL_XMMS: RegSet = every(&[], &VOLATILE_XMMS) | every(&[], &LENT_XMMS) | every(&[], &PRESERVED_XMMS);

/// Where a float is put that an instruction needs in a register and that has none.
pub(super) const SCRATCH: Xmm = Xmm::Xmm5;

/// The same for a second, which only a function that keeps floats in its frame needs.
pub(super) const SECOND: Xmm = Xmm::Xmm4;
/// The most a copy that may lie over itself reads whole before it writes any, and what it holds it in
/// beside RAX and R11.
pub(super) const READ_FIRST: usize = 64;
pub(super) const HOLDS: [Xmm; 5] = [SCRATCH, SECOND, Xmm::Xmm3, Xmm::Xmm2, Xmm::Xmm1];

/// The registers through which a value kept in the frame is read and written. They hold values of
/// their own only in a function that keeps none of that kind in its frame.
pub(super) const FRAME_REGS: RegSet = every(&[Reg::Rax, Reg::R11], &[]);
pub(super) const FRAME_XMMS: RegSet = float(SCRATCH) | float(SECOND);

fn is_call(ins: &Instr) -> bool {
    matches!(ins, Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. })
}

/// The registers the emitter works in while it carries out one instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Works {
    /// It may write these before it has read every operand. No operand of the instruction and no
    /// value needed after it may be kept in one of them.
    pub(super) within: RegSet,
    /// Those of them its result may be kept in all the same: the last thing it does is put it there.
    pub(super) result: RegSet,
}

/// The registers the emitter works in for `ins`, whose values are had as `made` says: every one it
/// writes besides the result's own, and for a call those a call loses. The emitter checks each
/// instruction it writes against this, and stops at one it wrote that is not here. `framed`: some
/// whole numbers are kept in the frame, and read through `FRAME_REGS`.
pub(super) fn works_in(ins: &Instr, made: &[Made], framed: bool) -> Works {
    const RAX: RegSet = general(Reg::Rax);
    const RCX: RegSet = general(Reg::Rcx);
    const RDX: RegSet = general(Reg::Rdx);
    const R8: RegSet = general(Reg::R8);
    const R10: RegSet = general(Reg::R10);
    const R11: RegSet = general(Reg::R11);
    const X: RegSet = float(SCRATCH);
    // `r`, where the value may have no register of its own and is made in `r` to be used.
    let unless_kept = |v: VReg, r: RegSet| if matches!(made[v], Made::Small(_) | Made::Large | Made::Address) { r } else { 0 };
    // The same where a small constant is written into the instruction.
    let unless_written = |v: VReg, r: RegSet| if matches!(made[v], Made::Large | Made::Address) { r } else { 0 };
    // The same for an address, which an address in the frame already is.
    let unless_address = |v: VReg, r: RegSet| if matches!(made[v], Made::Small(_) | Made::Large) { r } else { 0 };
    // The address a block copy or clear goes to, for which neither of `FRAME_REGS` is left.
    let goes_to = |v: VReg| if made[v] == Made::Address || (made[v] == Made::Kept && !framed) { 0 } else { R10 };
    let constant = |v: VReg| matches!(made[v], Made::Float { .. });
    let works = |within: RegSet| Works { within, result: 0 };
    let ends_in = |within: RegSet, result: RegSet| Works { within, result };
    match *ins {
        // Lanes are put together and taken apart in the two scratch registers of floats.
        Instr::WideLoad { addr, .. } => works(unless_address(addr, R11) | X | float(SECOND)),
        Instr::WideStore { addr, .. } | Instr::LoadWhere { addr, .. } | Instr::StoreWhere { addr, .. } => works(unless_address(addr, R11) | X | float(SECOND)),
        Instr::WideOp { op: BinaryOp::Mul, ty: IrTy::Wide { of: Kind::I8 | Kind::U8, .. }, .. } => works(X | float(SECOND)),
        Instr::WideOp { .. } | Instr::Shuffle { .. } => works(X),
        Instr::WideMask { ty, .. } => works(if ty.single().is_some() { X } else { X | float(SECOND) }),
        Instr::WideMath { op: MathOp::Spread(..), args, .. } => works(unless_kept(args[0], RAX) | X | float(SECOND)),
        // A whole number goes in and out of a row through a general register.
        Instr::WideMath { op: MathOp::Join | MathOp::Put(_), args, .. } => works(unless_kept(args[0], RAX) | unless_kept(args[1], RAX) | X | float(SECOND)),
        Instr::WideMath { op: MathOp::Extend | MathOp::Word, args, .. } => works(unless_kept(args[0], RAX) | X | float(SECOND)),
        Instr::WideMath { op: MathOp::Up | MathOp::Down, args, .. } => works(unless_kept(args[1], RAX) | X | float(SECOND)),
        Instr::WideMath { .. } | Instr::WideSelect { .. } => works(X | float(SECOND)),
        Instr::Splat { src, .. } => works(unless_kept(src, RAX) | X | float(SECOND)),
        Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. }
        | Instr::Pos { .. }
        | Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::ExternAddr { .. }
        | Instr::SlotAddr { .. }
        | Instr::Copy { .. }
        | Instr::AddImm { .. }
        | Instr::ShlImm { .. }
        | Instr::ShrImm { .. }
        | Instr::FloatCast { .. }
        | Instr::Trunc { .. }
        // Where the numbers come and go is kept apart, as what a call loses is.
        | Instr::Taken { .. }
        | Instr::Give { .. } => works(0),
        Instr::Load { addr, .. } => works(unless_address(addr, R11)),
        Instr::Store { addr, val, size } => works(
            unless_address(addr, R11)
                | match made[val] {
                    Made::Float { stored: false, .. } => X,
                    _ if matches!(size, MemSize::F32 | MemSize::F64) => 0,
                    _ => unless_written(val, RAX),
                },
        ),
        // Sixteen bytes at a time, or thirty-two, through a float register, the last few through RAX. A long one
        // walks its pointers in R10 and R11 and counts in RCX.
        Instr::MemCopy { size: 0, .. } | Instr::MemZero { size: 0, .. } => works(0),
        Instr::MemCopy { size, .. } | Instr::MemZero { size, .. } if size > INLINE_BLOCK_BYTES => works(R10 | R11 | RCX | RAX | X),
        // Every piece of it is held at once, or it is asked which end to go from.
        Instr::MemCopy { dst, size, over: true, .. } if size <= READ_FIRST => {
            let (rows, rest) = (size / 16, (size % 16).count_ones() as usize);
            let general = if rest > 0 { RAX } else { 0 } | if rest > 1 { R11 } else { 0 };
            // `src` may be an address made in R11 whatever else is held.
            works(goes_to(dst) | R11 | general | HOLDS[..rows + rest.saturating_sub(2)].iter().fold(0, |all, &x| all | float(x)))
        }
        Instr::MemCopy { over: true, .. } => works(R10 | R11 | RCX | RAX | X),
        Instr::MemCopy { dst, src, size, over: false, .. } => works(
            goes_to(dst) | unless_address(src, R11) | if size % 16 == 0 { 0 } else { RAX } | if size < 16 { 0 } else { X },
        ),
        Instr::MemZero { dst, size } => {
            works(goes_to(dst) | if size % 16 == 0 { 0 } else { RAX } | if size < 16 { 0 } else { X })
        }
        Instr::MulImm { src, .. } => works(unless_kept(src, RAX)),
        // A division by a constant multiplies into RDX:RAX.
        Instr::DivImm { .. } => ends_in(RAX | RDX | R11, RAX | RDX | R11),
        Instr::Math { op, args, .. } => match op {
            MathOp::Popcnt | MathOp::Ctz | MathOp::Clz | MathOp::FromBits => works(unless_kept(args[0], RAX)),
            // One factor waits in RDX, or both are in RDX:RAX, which is where a division has its dividend.
            MathOp::MulHigh => ends_in(RDX | unless_kept(args[1], R11), RDX),
            MathOp::MulHighSigned => ends_in(RAX | RDX | unless_kept(args[1], R11), RAX | RDX),
            MathOp::DivWide => ends_in(RAX | RDX | unless_kept(args[2], R11), RAX | RDX),
            MathOp::Bools | MathOp::Mask => works(RAX | unless_kept(args[0], R11)),
            MathOp::Swap | MathOp::Sum => works(unless_kept(args[1], R11)),
            // Each read before the result is written.
            MathOp::AndNot => works(unless_kept(args[0], RAX) | unless_kept(args[1], R11)),
            // Worked out in RAX where it is not just before.
            MathOp::AddOver | MathOp::MulOver => works(RAX | unless_kept(args[1], R11)),
            MathOp::SubOver => works(unless_kept(args[0], RAX) | unless_kept(args[1], R11)),
            MathOp::Low | MathOp::MulOverUnsigned => ends_in(RAX | RDX | unless_kept(args[1], R11), RAX | RDX),
            MathOp::Carry | MathOp::Borrow => works(unless_kept(args[1], RAX) | unless_kept(args[2], R11 | RAX)),
            // The sign is taken apart from the rest.
            MathOp::CopySign => works(X),
            // Each way round, in the two scratch registers.
            MathOp::Min | MathOp::Max => works(X | float(SECOND)),
            // One of the three has to be in the result's register, and a constant in one at all.
            MathOp::Fma => works(if args.iter().any(|&a| constant(a)) { X } else { 0 }),
            MathOp::Bits => works(if constant(args[0]) { X } else { 0 }),
            _ => works(0),
        },
        Instr::UnOp { op, src, ty: IrTy::I64, .. } => match op {
            UnaryOp::Neg | UnaryOp::BitNot => works(0),
            _ => works(unless_kept(src, RAX)),
        },
        Instr::UnOp { .. } => works(0),
        Instr::BinOp { dst, lhs, rhs, ty: IrTy::I64, .. } if made[dst] == Made::Tested => works(unless_kept(lhs, RAX | R11) | unless_kept(rhs, RAX | R11)),
        // What is compared by `test` already.
        Instr::BinOp { lhs, .. } if made[lhs] == Made::Tested => works(0),
        Instr::BinOp { op, lhs, rhs, ty: IrTy::I64, .. } => match op {
            // Division takes its dividend in RDX:RAX and leaves the quotient in one and the
            // remainder in the other.
            BinaryOp::Div | BinaryOp::Mod => ends_in(RAX | RDX | unless_kept(rhs, R11), RAX | RDX),
            // A rotation by an amount that is not known takes it in CL.
            BinaryOp::Rotl64 | BinaryOp::Rotr64 | BinaryOp::Rotl32 | BinaryOp::Rotr32 => {
                works(if matches!(made[rhs], Made::Small(_)) { 0 } else { RCX })
            }
            BinaryOp::Shl | BinaryOp::Shr => works(unless_kept(lhs, RAX) | unless_kept(rhs, R11)),
            BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                works(unless_kept(lhs, RAX) | unless_written(rhs, R11 | RAX))
            }
            _ => works(unless_written(lhs, R11) | unless_written(rhs, R11)),
        },
        Instr::BinOp { dst, .. } if matches!(made[dst], Made::Lesser | Made::Greater) => works(0),
        Instr::BinOp { dst, .. } if matches!(made[dst], Made::Mask { .. }) => works(X),
        Instr::BinOp { dst, op, lhs, rhs, .. } => match op {
            // `x = 1.0 - x`: the constant cannot be read into the result's register.
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => works(if constant(lhs) && dst == rhs { X } else { 0 }),
            // Whether two floats are equal is in two flags, put together in R11.
            BinaryOp::Eq | BinaryOp::Ne => {
                works(if made[dst] == Made::Flags { 0 } else { R11 } | if constant(lhs) && constant(rhs) { X } else { 0 })
            }
            BinaryOp::Lt | BinaryOp::Le => works(if constant(rhs) { X } else { 0 }),
            _ => works(if constant(lhs) { X } else { 0 }),
        },
        // A float's mask is in `SCRATCH`. A whole number is put together in R11 where the other of the
        // two is in the result's register, and a constant waits there.
        Instr::Select { cond, .. } if matches!(made[cond], Made::Mask { .. } | Made::Lesser | Made::Greater) => works(X),
        Instr::Select { cond, .. } => works(R11 | unless_kept(cond, RAX)),
        Instr::IntToFloat { src, signed, .. } => works(if signed { unless_kept(src, RAX) } else { RAX | R11 }),
        Instr::FloatToInt { .. } => ends_in(RAX | R11 | X, RAX | R11),
        // What a call loses is kept apart (`LOST_IN_A_CALL`): its arguments may be there. Those
        // past the fourth go to the frame through RAX, and what is called waits in R11.
        Instr::Call { ref args, .. } | Instr::CallExtern { ref args, .. } => {
            let used = if args.len() > 4 { RAX } else { 0 };
            ends_in(used, used)
        }
        Instr::CallIndirect { ref args, .. } => {
            let used = R11 | if args.len() > 4 { RAX } else { 0 };
            ends_in(used, used)
        }
        Instr::Intrinsic { op, ref args, .. } => match op {
            Intrinsic::AtomicLoad { .. } => works(unless_address(args[0], R11)),
            Intrinsic::AtomicStore { order: crate::builtins::MemOrder::SeqCst, .. } => works(RCX | RAX),
            Intrinsic::AtomicStore { .. } => works(unless_address(args[0], R11) | unless_kept(args[1], RAX)),
            Intrinsic::AtomicXchg { .. } => ends_in(RCX | RAX, RAX),
            Intrinsic::AtomicCas { .. } => ends_in(RCX | RDX | RAX, RAX),
            Intrinsic::AtomicFetch { .. } => ends_in(RCX | RDX | R8 | RAX, RAX),
            // `cpuid` writes EAX to EDX (RBX is put back) and addresses its record through R8;
            // `xgetbv` takes ECX and both it and `rdtsc` give EDX:EAX.
            Intrinsic::Cpuid => works(RCX | RDX | R8 | RAX | R11 | general(Reg::Rbx)),
            Intrinsic::Xcr0 => ends_in(RCX | RDX | RAX, RAX),
            Intrinsic::Cycles => ends_in(RDX | RAX, RAX),
            Intrinsic::Prefetch => works(unless_kept(args[0], RAX)),
            Intrinsic::Fence { .. } | Intrinsic::SpinHint | Intrinsic::Keep | Intrinsic::Same | Intrinsic::Fault | Intrinsic::DebugBuild | Intrinsic::Checked => works(0),
        },
    }
}

/// The register each number a function gives back goes in.
fn given_in(vals: &[(VReg, IrTy)]) -> impl Iterator<Item = RegSet> {
    crate::given::registers(vals.iter().map(|v| v.1)).map(|r| match r {
        Ok(r) => general(r),
        Err(x) => float(x),
    })
}

/// Every register the code of `ins` may write, but its result's own.
pub(super) fn may_write(ins: &Instr, made: &[Made], framed: bool, lost: &Lost) -> RegSet {
    let given = if let Instr::Give { vals } = ins { vals.iter().zip(given_in(vals)).fold(0, |set, (_, r)| set | r) } else { 0 };
    works_in(ins, made, framed).within | given | lost.by(ins)
}

/// The registers of a set, for a message.
pub(super) fn named(set: RegSet) -> String {
    let general = VOLATILE_REGS.into_iter().chain(PRESERVED_REGS).chain([Reg::Rsp, Reg::Rbp]);
    let general = general.filter(|&r| set & self::general(r) != 0).map(|r| format!("{r:?}"));
    let float = VOLATILE_XMMS.into_iter().chain(LENT_XMMS).chain(PRESERVED_XMMS).filter(|&x| set & self::float(x) != 0).map(|x| format!("{x:?}"));
    general.chain(float).collect::<Vec<_>>().join(", ")
}

/// The registers the emitter works in at the end of a block, before it has read all that the end
/// reads. Nothing live there may be kept in one.
pub(super) fn end_works_in(term: &Terminator, made: &[Made]) -> RegSet {
    match term {
        Terminator::Switch { .. } => general(Reg::Rax) | general(Reg::R11),
        Terminator::Branch { cond, .. } if matches!(made[*cond], Made::Small(_) | Made::Large | Made::Address) => general(Reg::Rax),
        // As for a call.
        Terminator::TailCall { target, args } => {
            (if matches!(target, TailTarget::Indirect(_)) { general(Reg::R11) } else { 0 })
                | (if args.len() > 4 { general(Reg::Rax) } else { 0 })
        }
        _ => 0,
    }
}

/// For each value read from memory by the instruction it is for (`Made::Loaded`), the address it is
/// at: that instruction reads it, and not the load before it.
fn loaded_from(f: &IrFn, made: &[Made]) -> Vec<Option<VReg>> {
    let mut out = vec![None; made.len()];
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::Load { dst, addr, .. } | Instr::WideLoad { dst, addr, .. } = *ins
            && made[dst] == Made::Loaded
        {
            out[dst] = Some(addr);
        }
    }
    out
}

/// The operand `ins` reads after it has written its result's register, which the two must
/// therefore not share. A constant on the left of a subtraction or a division is read into the
/// result's register, there being no other free (unless the two are one value). Everything else reads its operands first, or checks
/// which of them the result's register holds.
fn read_after_result(ins: &Instr, made: &[Made]) -> Option<VReg> {
    match *ins {
        Instr::BinOp { dst, op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div, lhs, rhs, ty: IrTy::F32 | IrTy::F64, .. }
            if matches!(made[lhs], Made::Float { .. }) && dst != rhs =>
        {
            Some(rhs)
        }
        // Two constants: the one is read from memory once the other is in the result's register.
        _ => None,
    }
}

/// The operand of an instruction that the emitter can write into the instruction itself
/// when it is a small constant, so that the constant needs no register.
fn immediate_operand(ins: &Instr) -> Option<VReg> {
    match *ins {
        // A store writes a small constant straight into memory.
        Instr::Store { addr, val, size } if addr != val && !matches!(size, MemSize::F32 | MemSize::F64) => Some(val),
        Instr::BinOp { op, lhs, rhs, ty: IrTy::I64, .. }
            if lhs != rhs
                && matches!(
                    op,
                    BinaryOp::Add
                        | BinaryOp::Sub
                        | BinaryOp::Mul
                        | BinaryOp::BitAnd
                        | BinaryOp::BitOr
                        | BinaryOp::BitXor
                        | BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                        // A rotation's amount is taken modulo the width, which its low byte
                        // keeps whatever the constant.
                        | BinaryOp::Rotl64
                        | BinaryOp::Rotr64
                        | BinaryOp::Rotl32
                        | BinaryOp::Rotr32
                ) =>
        {
            Some(rhs)
        }
        _ => None,
    }
}

// ------------------------------------------------------------------ value sets

/// A set of values with constant-time insert, remove and test, whose members are listed in
/// time proportional to how many there are, not to how many values the function has. The
/// walk through a block keeps what is live in one, so a long function costs time in
/// proportion to its length.
struct SparseSet {
    dense: Vec<VReg>,
    pos: Vec<u32>,
    /// The same set a bit to a value, for taking the whole of it into a row of conflicts.
    bits: Vec<u64>,
}

impl SparseSet {
    fn new(n: usize) -> Self {
        SparseSet { dense: Vec::new(), pos: vec![u32::MAX; n], bits: vec![0; n.div_ceil(64)] }
    }
    fn has(&self, v: VReg) -> bool {
        self.pos[v] != u32::MAX
    }
    fn insert(&mut self, v: VReg) {
        if self.pos[v] == u32::MAX {
            self.pos[v] = self.dense.len() as u32;
            self.dense.push(v);
            self.bits[v / 64] |= 1 << (v % 64);
        }
    }
    fn remove(&mut self, v: VReg) {
        let p = self.pos[v];
        if p != u32::MAX {
            let last = *self.dense.last().unwrap();
            self.dense[p as usize] = last;
            self.pos[last] = p;
            self.dense.pop();
            self.pos[v] = u32::MAX;
            self.bits[v / 64] &= !(1 << (v % 64));
        }
    }
    fn clear(&mut self) {
        for &v in &self.dense {
            self.pos[v] = u32::MAX;
            self.bits[v / 64] = 0;
        }
        self.dense.clear();
    }
    fn members(&self) -> Vec<VReg> {
        self.dense.clone()
    }
}

/// A set of values, one bit each.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ValueSet {
    words: Vec<u64>,
}

impl ValueSet {
    pub(super) fn new(values: usize) -> Self {
        ValueSet { words: vec![0; values / 64 + 1] }
    }

    pub(super) fn insert(&mut self, v: VReg) {
        self.words[v / 64] |= 1 << (v % 64);
    }

    pub(super) fn remove(&mut self, v: VReg) {
        self.words[v / 64] &= !(1 << (v % 64));
    }

    pub(super) fn has(&self, v: VReg) -> bool {
        self.words[v / 64] >> (v % 64) & 1 == 1
    }

    pub(super) fn union_with(&mut self, other: &ValueSet) {
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a |= *b;
        }
    }

    /// The values in the set, in increasing order.
    pub(super) fn members(&self) -> Vec<VReg> {
        let mut out = Vec::new();
        for (w, &word) in self.words.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                out.push(w * 64 + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
        out
    }
}

/// For each block, in layout order, the blocks control can pass to next.
fn successors(f: &IrFn) -> Vec<Vec<usize>> {
    let max_id = f.blocks.iter().map(|b| b.id).max().unwrap_or(0);
    let mut index_of = vec![0usize; max_id + 1];
    for (i, b) in f.blocks.iter().enumerate() {
        index_of[b.id] = i;
    }
    f.blocks
        .iter()
        .map(|b| match b.term {
            Terminator::Jump(t) => vec![index_of[t]],
            Terminator::Branch { then_bb, else_bb, .. } => vec![index_of[then_bb], index_of[else_bb]],
            Terminator::Switch { ref targets, default, .. } => {
                let mut out: Vec<usize> = targets.iter().chain([&default]).map(|&t| index_of[t]).collect();
                out.sort_unstable();
                out.dedup();
                out
            }
            Terminator::None | Terminator::Ret(_) | Terminator::TailCall { .. } => Vec::new(),
        })
        .collect()
}

// ------------------------------------------------------------------ assignment

/// For each value, the values it may not share a place with.
///
/// A table of bits, a row for each value, while that is small enough to hold: a function that
/// keeps thousands of values live at once has a conflict for nearly every pair of them, and as
/// lists those were hundreds of megabytes, sorted list by list (BUG 338). A function with more
/// values than the table is allowed keeps lists.
pub(super) struct Conflicts {
    /// Words to a row of `bits`; 0 when `lists` is used.
    words: usize,
    bits: Vec<u64>,
    lists: Vec<Vec<u32>>,
}

impl Conflicts {
    /// The most memory the table of bits may take: 22,000 values or so.
    const TABLE_BYTES: usize = 64 << 20;

    fn new(n: usize) -> Conflicts {
        let words = n.div_ceil(64);
        if n * words * 8 <= Self::TABLE_BYTES {
            Conflicts { words, bits: vec![0; n * words], lists: Vec::new() }
        } else {
            Conflicts { words: 0, bits: Vec::new(), lists: vec![Vec::new(); n] }
        }
    }

    fn add(&mut self, a: VReg, b: VReg) {
        if a == b {
            return;
        }
        if self.words != 0 {
            self.bits[a * self.words + b / 64] |= 1 << (b % 64);
            self.bits[b * self.words + a / 64] |= 1 << (a % 64);
        } else {
            self.lists[a].push(b as u32);
            self.lists[b].push(a as u32);
        }
    }

    /// `d`, just written, conflicts with every value of `live` but itself and `except` (the
    /// value it is a copy of). In the table that is one row taken whole, the other half of
    /// each pair left to `finish`: a bit set in each of thousands of rows for every value
    /// written was most of the time of a function with thousands of values live at once.
    fn add_live(&mut self, d: VReg, live: &SparseSet, except: Option<VReg>) {
        if self.words == 0 {
            for &v in &live.dense {
                if Some(v) != except {
                    self.add(d, v);
                }
            }
            return;
        }
        let row = &mut self.bits[d * self.words..(d + 1) * self.words];
        // A pair already there with `except` or with `d` itself stays as it is.
        let keep = |row: &[u64], v: VReg| row[v / 64] >> (v % 64) & 1;
        let had_self = keep(row, d);
        let had_except = except.map(|v| keep(row, v));
        for (to, from) in row.iter_mut().zip(&live.bits) {
            *to |= *from;
        }
        let mut put = |v: VReg, bit: u64| row[v / 64] = row[v / 64] & !(1 << (v % 64)) | bit << (v % 64);
        put(d, had_self);
        if let (Some(v), Some(bit)) = (except, had_except) {
            put(v, bit);
        }
    }

    /// Every conflict is in. The table is made the same both ways round: sixty-four rows at a
    /// time, their bits gathered a column at a time into one word and that word put in the
    /// column's row, so that each row is written once for every sixty-four it conflicts with.
    /// Lists are put in order, each value once.
    fn finish(&mut self) {
        if let Some(n) = self.bits.len().checked_div(self.words) {
            let mut gathered = vec![0u64; n];
            for block in 0..self.words {
                let mut any = false;
                for k in 0..64 {
                    let r = block * 64 + k;
                    if r >= n {
                        break;
                    }
                    for (i, &word) in self.bits[r * self.words..(r + 1) * self.words].iter().enumerate() {
                        let mut left = word;
                        while left != 0 {
                            gathered[i * 64 + left.trailing_zeros() as usize] |= 1 << k;
                            left &= left - 1;
                            any = true;
                        }
                    }
                }
                if any {
                    for (c, word) in gathered.iter_mut().enumerate() {
                        if *word != 0 {
                            self.bits[c * self.words + block] |= *word;
                            *word = 0;
                        }
                    }
                }
            }
        }
        for list in &mut self.lists {
            list.sort_unstable();
            list.dedup();
        }
    }

    /// Each value `v` conflicts with, in rising order.
    pub(super) fn for_each(&self, v: VReg, mut f: impl FnMut(VReg)) {
        if self.words != 0 {
            for (i, &word) in self.bits[v * self.words..(v + 1) * self.words].iter().enumerate() {
                let mut left = word;
                while left != 0 {
                    f(i * 64 + left.trailing_zeros() as usize);
                    left &= left - 1;
                }
            }
        } else {
            self.lists[v].iter().for_each(|&u| f(u as usize));
        }
    }

    #[cfg(test)]
    fn count(&self, v: VReg) -> usize {
        let mut n = 0;
        self.for_each(v, |_| n += 1);
        n
    }
}

/// Which register each value is kept in, if any, and which preserved registers the
/// function therefore has to save.
pub(super) struct Assignment {
    /// For each value, the values it may not share a place with; the emitter uses it to share
    /// stack homes.
    pub(super) conflicts: Conflicts,
    /// The values that are kept on the stack in a home of their own, shared with nothing, and
    /// have no conflicts recorded: those that stay live across thousands of writes, past the
    /// few of them most used (BUG 338).
    pub(super) alone: Vec<bool>,
    pub(super) regs: Vec<Option<Reg>>,
    pub(super) saved_regs: Vec<Reg>,
    pub(super) xmms: Vec<Option<Xmm>>,
    pub(super) saved_xmms: Vec<Xmm>,
    /// The registers no value has because the emitter reads and writes the frame through them.
    pub(super) held_back: RegSet,
}

/// Where each value is found at each point of a function. The emitter asks per
/// instruction, so an assignment that moves a value partway through its life can be added
/// without changing how instructions are emitted. Today every value has one place.
pub(super) struct Placement {
    locs: Vec<Loc>,
}

impl Placement {
    pub(super) fn one_place_per_value(locs: Vec<Loc>) -> Self {
        Placement { locs }
    }

    /// The place of every value while instruction `index` of `block` runs. An `index` one
    /// past the last instruction means the block's ending.
    pub(super) fn at(&self, _block: BlockId, _index: usize) -> &[Loc] {
        &self.locs
    }
}

/// The registers in the order they are offered: those a call loses, then those it preserves.
const OFFERED_REGS: [RegSet; 14] = {
    let (mut out, mut i) = ([0; 14], 0);
    while i < 14 {
        out[i] = general(if i < 7 { VOLATILE_REGS[i] } else { PRESERVED_REGS[i - 7] });
        i += 1;
    }
    out
};
const OFFERED_XMMS: [RegSet; 16] = {
    let (mut out, mut i) = ([0; 16], 0);
    while i < 16 {
        out[i] = float(if i < 6 { VOLATILE_XMMS[i] } else if i < 12 { LENT_XMMS[i - 6] } else { PRESERVED_XMMS[i - 12] });
        i += 1;
    }
    out
};

/// Choose registers for the values of one function, whose values are had as `made` says.
///
/// Every register is offered first. The emitter reads and writes a value kept in the frame through
/// registers of its own (`FRAME_REGS`, `FRAME_XMMS`), so where one kind of value does not all fit, the
/// registers for that kind are taken again without those.
///
/// Two values conflict when one is written while the other is live. Values are taken in
/// order of how much they are used, counting a use inside a loop as ten outside it, and
/// each is given a register that none of its conflicts holds. A value that finds none is
/// left to the emitter, which keeps it on the stack or recomputes it.
pub(super) fn assign_registers(f: &IrFn, made: &[Made], lost: &Lost) -> Assignment {
    let n = f.vreg_types.len();
    let nb = f.blocks.len();
    let mut out = Assignment {
        conflicts: Conflicts::new(0),
        alone: vec![false; n],
        regs: vec![None; n],
        saved_regs: Vec::new(),
        xmms: vec![None; n],
        saved_xmms: Vec::new(),
        held_back: 0,
    };
    // One of no values at all still puts back what the calls in it lose.
    if nb == 0 {
        return out;
    }
    let succs = successors(f);
    let is_float = |v: VReg| f.vreg_types[v].in_xmm();

    // A jump to an earlier block closes a loop around everything in between.
    let mut depth = vec![0i32; nb];
    for (i, targets) in succs.iter().enumerate() {
        for &t in targets {
            if t <= i {
                for d in &mut depth[t..=i] {
                    *d += 1;
                }
            }
        }
    }
    let block_weight: Vec<f64> = depth.iter().map(|&d| 10f64.powi(d.min(3))).collect();

    // What each block reads before writing, and what it writes. Only a value that some block
    // reads before writing can be live across a block boundary, so only those values get a
    // place in the per-block sets below: most values live inside one block, and sets as large
    // as the whole function for every block would cost time and memory that grow with the
    // square of its length.
    let mut reads_l: Vec<Vec<VReg>> = vec![Vec::new(); nb];
    let mut writes_l: Vec<Vec<VReg>> = vec![Vec::new(); nb];
    let mut written_in: Vec<usize> = vec![usize::MAX; n];
    let mut read_in: Vec<usize> = vec![usize::MAX; n];
    let mut weight = vec![0f64; n];
    let mut written = vec![false; n];
    let mut small_constant = vec![false; n];
    // A value whose single write is a 64-bit constant: the emitter writes it again wherever it
    // is used when it has no register (`find_remat`).
    let mut constant = vec![false; n];
    for &(p, _) in &f.params {
        written[p] = true;
    }
    for (i, bb) in f.blocks.iter().enumerate() {
        for ins in &bb.instrs {
            for_each_use(ins, |u| {
                if written_in[u] != i && read_in[u] != i {
                    read_in[u] = i;
                    reads_l[i].push(u);
                }
                weight[u] += block_weight[i];
            });
            if let Some(d) = instr_def(ins) {
                if written_in[d] != i {
                    written_in[d] = i;
                    writes_l[i].push(d);
                }
                weight[d] += block_weight[i];
                // Only a value whose single write is a constant counts as one.
                small_constant[d] = !written[d]
                    && matches!(ins, Instr::ConstInt { val, .. } if i32::try_from(*val).is_ok());
                constant[d] = !written[d] && matches!(ins, Instr::ConstInt { .. }) && f.vreg_types[d] == IrTy::I64;
                written[d] = true;
            }
        }
        for_each_term_use(&bb.term, |u| {
            if written_in[u] != i && read_in[u] != i {
                read_in[u] = i;
                reads_l[i].push(u);
            }
            weight[u] += block_weight[i];
        });
    }
    let mut global_of: Vec<Option<usize>> = vec![None; n];
    let mut globals: Vec<VReg> = Vec::new();
    for list in &reads_l {
        for &v in list {
            if global_of[v].is_none() {
                global_of[v] = Some(globals.len());
                globals.push(v);
            }
        }
    }
    let ng = globals.len();
    let mut reads = vec![ValueSet::new(ng); nb];
    let mut writes = vec![ValueSet::new(ng); nb];
    for i in 0..nb {
        for &v in &reads_l[i] {
            reads[i].insert(global_of[v].unwrap());
        }
        for &v in &writes_l[i] {
            if let Some(g) = global_of[v] {
                writes[i].insert(g);
            }
        }
    }

    // Exact lifetimes: a value is live out of a block if some later path reads it first.
    let mut live_in = vec![ValueSet::new(ng); nb];
    let mut live_out = vec![ValueSet::new(ng); nb];
    loop {
        let mut changed = false;
        for i in (0..nb).rev() {
            let mut live = ValueSet::new(ng);
            for &t in &succs[i] {
                live.union_with(&live_in[t]);
            }
            let mut entering = live.clone();
            for v in writes[i].members() {
                entering.remove(v);
            }
            entering.union_with(&reads[i]);
            if entering != live_in[i] || live != live_out[i] {
                live_in[i] = entering;
                live_out[i] = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // A constant written again where it is used costs one instruction, so a register is worth
    // giving it only over a short reach, such as a loop it bounds. One that stays live across
    // more writes than that is left to be written at each use, and kept out of the conflicts:
    // sharing one constant over a long function would otherwise give it a conflict with every
    // value written in between (BUG 269).
    let mut reach = vec![0usize; n];
    let mut seen_in = vec![usize::MAX; n];
    let mut def_at = vec![usize::MAX; n];
    let mut last_at = vec![0usize; n];
    let mut seen: Vec<VReg> = Vec::new();
    let mut writes_before: Vec<usize> = Vec::new();
    for (i, bb) in f.blocks.iter().enumerate() {
        writes_before.clear();
        let mut count = 0;
        for ins in &bb.instrs {
            writes_before.push(count);
            count += usize::from(instr_def(ins).is_some());
        }
        writes_before.push(count);
        seen.clear();
        // The first mention of `v` in block `i`: where it is written and last read start empty.
        fn note(v: VReg, i: usize, seen_in: &mut [usize], def_at: &mut [usize], last_at: &mut [usize], seen: &mut Vec<VReg>) {
            if seen_in[v] != i {
                seen_in[v] = i;
                def_at[v] = usize::MAX;
                last_at[v] = 0;
                seen.push(v);
            }
        }
        for (k, ins) in bb.instrs.iter().enumerate() {
            for_each_use(ins, |u| {
                note(u, i, &mut seen_in, &mut def_at, &mut last_at, &mut seen);
                last_at[u] = k;
            });
            if let Some(d) = instr_def(ins) {
                note(d, i, &mut seen_in, &mut def_at, &mut last_at, &mut seen);
                def_at[d] = k;
                last_at[d] = last_at[d].max(k);
            }
        }
        for_each_term_use(&bb.term, |u| {
            note(u, i, &mut seen_in, &mut def_at, &mut last_at, &mut seen);
            last_at[u] = bb.instrs.len();
        });
        let live_after = |v: VReg| global_of[v].is_some_and(|g| live_out[i].has(g));
        for &c in &seen {
            let start = if def_at[c] == usize::MAX { 0 } else { def_at[c] };
            let end = if live_after(c) { bb.instrs.len() } else { last_at[c].max(start) };
            reach[c] += writes_before[end] - writes_before[start];
        }
        // Live through the block without being mentioned in it.
        for g in live_out[i].members() {
            let c = globals[g];
            if seen_in[c] != i && live_in[i].has(g) {
                reach[c] += count;
            }
        }
    }
    const CONSTANT_REACH: usize = 512;
    let mut never: Vec<bool> =
        (0..n).map(|v| made[v].never_kept() || (constant[v] && reach[v] > CONSTANT_REACH)).collect();
    // Any other value that stays live across thousands of writes conflicts with each of them,
    // and a function that keeps thousands of values at once (a table built in one long
    // function, a `main` that sets up hundreds of things before using them) has thousands of
    // such values: the conflicts were the values written times the values kept, hundreds of
    // megabytes of them (BUG 338). The few most used keep their chance of a register. The rest
    // would not have had one: each is kept on the stack in a home of its own and, like an
    // address, out of `live`, so that what is written while it lives conflicts only with the
    // values that can matter to it.
    const LONG_REACH: usize = 2048;
    const LONG_KEPT: usize = 64;
    let mut long: Vec<VReg> = (0..n).filter(|&v| !never[v] && reach[v] > LONG_REACH).collect();
    if long.len() > LONG_KEPT {
        long.sort_by(|&a, &b| weight[b].partial_cmp(&weight[a]).unwrap().then(a.cmp(&b)));
        for &v in &long[LONG_KEPT..] {
            out.alone[v] = true;
            never[v] = true;
        }
    }
    let never = &never[..];

    // Conflicts, and the volatile registers each value has to stay out of.
    let mut conflicts = Conflicts::new(n);
    let mut barred = vec![0 as RegSet; n];
    // Those it has to stay out of besides, where some values are kept in the frame.
    let mut barred_framed: Vec<RegSet> = vec![0; n];
    // The registers a value would ideally be kept in: first the one it arrives in, as a parameter
    // or what a call gives; then the one it has to be in at the last thing to use it, a call it is
    // an argument of or a return.
    let mut arrives: Vec<Option<RegSet>> = vec![None; n];
    let mut leaves: Vec<Option<RegSet>> = vec![None; n];
    let argument = |idx: usize, ty: IrTy| if ty == IrTy::I64 { general(ARGUMENT_REGS[idx]) } else { float(ARGUMENT_XMMS[idx]) };
    let answer = |ty: IrTy| if ty == IrTy::I64 { general(Reg::Rax) } else { float(Xmm::Xmm0) };
    for (idx, &(p, ty)) in f.params.iter().enumerate().take(4) {
        arrives[p] = Some(argument(idx, ty));
    }
    fn conflict(conflicts: &mut Conflicts, a: VReg, b: VReg) {
        conflicts.add(a, b);
    }
    // Parameters are all written on entry, one after another from the incoming registers.
    // A value marked `never` gets no register and no stack home (it is an address worked out
    // again wherever it is used), so what it conflicts with matters to nothing. It is kept out
    // of `live`: a function with thousands of addresses live at once would otherwise record a
    // conflict with each of them at every instruction, a cost that grows with the square of
    // its length.
    let live_at_entry: Vec<VReg> =
        live_in[0].members().into_iter().map(|g| globals[g]).filter(|&v| !never[v]).collect();
    for &(p, _) in &f.params {
        for &(q, _) in &f.params {
            conflict(&mut conflicts, p, q);
        }
        for &v in &live_at_entry {
            conflict(&mut conflicts, p, v);
        }
    }
    let mut live = SparseSet::new(n);
    let loaded_from = loaded_from(f, made);
    let read = |live: &mut SparseSet, u: VReg| {
        for v in [Some(u), loaded_from[u]].into_iter().flatten() {
            if !never[v] {
                live.insert(v)
            }
        }
    };
    for (i, bb) in f.blocks.iter().enumerate() {
        live.clear();
        for g in live_out[i].members() {
            if !never[globals[g]] {
                live.insert(globals[g]);
            }
        }
        for_each_term_use(&bb.term, |u| read(&mut live, u));
        match &bb.term {
            Terminator::TailCall { args, .. } => {
                for (idx, &(v, ty)) in args.iter().enumerate().take(4) {
                    leaves[v].get_or_insert(argument(idx, ty));
                }
            }
            Terminator::Ret(Some((v, ty))) => {
                leaves[*v].get_or_insert(answer(*ty));
            }
            _ => {}
        }
        let working = end_works_in(&bb.term, made);
        if working != 0 {
            for &v in &live.dense {
                barred[v] |= working;
            }
        }
        // What a call gave back in registers, and all of it moved at once.
        let mut taken: Vec<VReg> = Vec::new();
        for ins in bb.instrs.iter().rev() {
            // `live` holds what is needed after this instruction.
            let result = instr_def(ins);
            if let Some(d) = result {
                let copied = if let Instr::Copy { src, .. } = ins { Some(*src) } else { None };
                conflicts.add_live(d, &live, copied);
                live.remove(d);
            }
            if !matches!(ins, Instr::Taken { .. }) {
                taken.clear();
            }
            if let Instr::Taken { dst, from, .. } = *ins {
                taken.iter().for_each(|&v| conflict(&mut conflicts, dst, v));
                taken.push(dst);
                let from = from as usize;
                arrives[dst].get_or_insert(if is_float(dst) { float(crate::given::FLOATS[from]) } else { general(crate::given::WHOLE[from]) });
            }
            if let Instr::Give { vals } = ins {
                for (&(v, _), r) in vals.iter().zip(given_in(vals)) {
                    leaves[v].get_or_insert(r);
                }
            }
            if is_call(ins) {
                let lost = lost.by(ins);
                for v in live.members() {
                    barred[v] |= if f.vreg_types[v].ymm() { lost | ALL_XMMS } else { lost };
                }
                if let Some(d) = result {
                    arrives[d].get_or_insert(answer(f.vreg_types[d]));
                }
            }
            if let Instr::Call { args, .. } | Instr::CallExtern { args, .. } | Instr::CallIndirect { args, .. } = ins
            {
                for (idx, &(v, ty)) in args.iter().enumerate().take(4) {
                    // Only if the call is the last thing to need it.
                    if !live.has(v) {
                        leaves[v].get_or_insert(argument(idx, ty));
                    }
                }
            }
            for_each_use(ins, |u| read(&mut live, u));
            // `live` now holds what is needed before it, operands included.
            let working = works_in(ins, made, false);
            let framed = works_in(ins, made, true);
            if framed.within != 0 {
                for &v in &live.dense {
                    barred[v] |= working.within;
                    barred_framed[v] |= framed.within;
                }
                if let Some(d) = result {
                    barred[d] |= working.within & !working.result;
                }
            }
            if let (Some(d), Some(u)) = (result, read_after_result(ins, made)) {
                conflict(&mut conflicts, d, u);
            }
        }
    }
    conflicts.finish();

    // A small constant that is only ever written into the instructions that use it has no
    // need of a register.
    let mut only_immediate = small_constant.clone();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            let allowed = immediate_operand(ins);
            for_each_use(ins, |u| {
                if Some(u) != allowed {
                    only_immediate[u] = false;
                }
            });
        }
        for_each_term_use(&bb.term, |u| only_immediate[u] = false);
    }

    // A value would like the register of something it is copied to or from, or of the
    // operand its result replaces: then the move between them disappears.
    let mut partners: Vec<Vec<VReg>> = vec![Vec::new(); n];
    let mut passed_back = leaves.clone();
    for bb in f.blocks.iter().rev() {
        for ins in bb.instrs.iter().rev() {
            let pair = match *ins {
                Instr::Copy { dst, src }
                | Instr::AddImm { dst, src, .. }
                | Instr::ShlImm { dst, src, .. }
                | Instr::ShrImm { dst, src, .. }
                | Instr::UnOp { dst, src, .. }
                | Instr::Select { dst, no: src, .. } => Some((dst, src)),
                Instr::BinOp { dst, lhs, .. } => Some((dst, lhs)),
                // Written over one of its operands, the sum most often.
                Instr::Math { dst, op: MathOp::Fma, args, .. } | Instr::WideMath { dst, op: MathOp::Fma, args, .. } => Some((dst, args[2])),
                Instr::Math { dst, op: MathOp::Swap, args, .. } => Some((dst, args[0])),
                _ => None,
            };
            if let Some((a, b)) = pair {
                partners[a].push(b);
                partners[b].push(a);
                // Most instructions on whole numbers change a register in place, so what is made
                // from a value in one step would best be made where it was: the wish for a register
                // goes back along a chain of them. One on floats gives its answer anywhere.
                if passed_back[b].is_none() && is_float(a) == is_float(b) && (!is_float(a) || matches!(ins, Instr::Copy { .. })) {
                    passed_back[b] = passed_back[a];
                }
            }
        }
    }

    let mut order: Vec<VReg> = (0..n).filter(|&v| written[v] && !never[v] && !only_immediate[v]).collect();
    for &v in &order {
        if small_constant[v] {
            weight[v] *= 0.5; // without a register it is still only one instruction away
        }
    }
    order.sort_by(|&a, &b| weight[b].partial_cmp(&weight[a]).unwrap().then(a.cmp(&b)));

    // A value neither given a register nor made where it is used is kept in the frame. One that is
    // read and never written, on a path that is never taken, is as well.
    let mut in_frame = [false; 2];
    for v in 0..n {
        if out.alone[v] || (read_in[v] != usize::MAX && !written[v] && !never[v]) {
            in_frame[is_float(v) as usize] = true;
        }
    }
    // The choice for each value: a set of one register, or none.
    let mut choice = vec![0 as RegSet; n];
    // What this function may leave written over. One that foreign code calls puts back what the calls
    // in it lose besides.
    let free_to_lose = if f.outside { LOST_IN_A_CALL } else { LOST_IN_ANY };
    let lost_within = f.blocks.iter().flat_map(|b| &b.instrs).fold(0, |set, i| set | lost.by(i)) & !free_to_lose;
    let mut saved: RegSet;
    'again: loop {
        choice.fill(0);
        saved = lost_within;
        let held_back = if in_frame[0] { FRAME_REGS } else { 0 } | if in_frame[1] { FRAME_XMMS } else { 0 };
        for &v in &order {
            let is_float = is_float(v);
            let mut taken = barred[v] | held_back | if in_frame[0] { barred_framed[v] } else { 0 };
            // Where a value lives that has yet to be given a register, and would stay where it arrives.
            let mut wanted = 0;
            conflicts.for_each(v, |u| {
                taken |= choice[u];
                if choice[u] == 0 {
                    wanted |= arrives[u].unwrap_or(0);
                }
            });
            let free = |r: &RegSet| taken & r == 0;
            let (volatile, preserved) = if is_float { if f.outside { (&OFFERED_XMMS[..6], &OFFERED_XMMS[6..]) } else { (&OFFERED_XMMS[..12], &OFFERED_XMMS[12..]) } } else { (&OFFERED_REGS[..7], &OFFERED_REGS[7..]) };
            let pick = arrives[v]
                .filter(free)
                .or_else(|| leaves[v].filter(free))
                .or_else(|| partners[v].iter().filter(|&&p| f.vreg_types[p].in_xmm() == is_float).map(|&p| choice[p]).find(|c| *c != 0 && free(c)))
                .or_else(|| passed_back[v].filter(free))
                // A volatile register costs nothing to use, least of all one that nothing has to leave for it.
                .or_else(|| volatile.iter().copied().find(|r| free(r) && wanted & r == 0))
                .or_else(|| volatile.iter().copied().find(free))
                // Then a preserved one this function already saves.
                .or_else(|| preserved.iter().copied().find(|r| saved & r != 0 && free(r)))
                .or_else(|| preserved.iter().copied().find(free));
            match pick {
                Some(r) => {
                    choice[v] = r;
                    saved |= r & !free_to_lose;
                }
                // A constant is made again where it is used; anything else goes to the frame.
                None if constant[v] => {}
                None => {
                    if !std::mem::replace(&mut in_frame[is_float as usize], true) {
                        continue 'again;
                    }
                }
            }
        }
        break;
    }
    for (v, &chosen) in choice.iter().enumerate() {
        if chosen != 0 {
            let r = chosen.trailing_zeros() as usize;
            if r < 16 {
                out.regs[v] = Some(VOLATILE_REGS.into_iter().chain(PRESERVED_REGS).find(|&x| x as usize == r).expect("a register offered"));
            } else {
                out.xmms[v] = Some(VOLATILE_XMMS.into_iter().chain(LENT_XMMS).chain(PRESERVED_XMMS).find(|&x| x as usize + 16 == r).expect("a register offered"));
            }
        }
    }
    out.saved_regs = PRESERVED_REGS.into_iter().filter(|&r| saved & general(r) != 0).collect();
    out.saved_xmms = LENT_XMMS.into_iter().chain(PRESERVED_XMMS).filter(|&x| saved & float(x) != 0).collect();
    out.held_back = if in_frame[0] { FRAME_REGS } else { 0 } | if in_frame[1] { FRAME_XMMS } else { 0 };
    out.conflicts = conflicts;
    out
}

// ------------------------------------------------------------------ the check

/// The places values are kept, as the checker sees them. Two values in the same place
/// overwrite each other. A value that is recomputed at each use has no place.
struct Places {
    /// For each value, its place number, if it has one.
    of: Vec<Option<usize>>,
    /// For each place number, the values kept there.
    holders: Vec<Vec<VReg>>,
}

/// Places are numbered as registers are in a `RegSet`, and stack homes after them.
const REGISTER_PLACES: usize = 32;

impl Places {
    fn new(locs: &[Loc]) -> Result<Places, String> {
        let mut of = vec![None; locs.len()];
        let mut holders: Vec<Vec<VReg>> = vec![Vec::new(); REGISTER_PLACES];
        let mut stack_homes: HashMap<i32, usize> = HashMap::default();
        for (v, loc) in locs.iter().enumerate() {
            let place = match *loc {
                Loc::Reg(r) if !VOLATILE_REGS.contains(&r) && !PRESERVED_REGS.contains(&r) => {
                    return Err(format!("v{v} is in {r:?}, which is not an assignable register"));
                }
                Loc::Reg(r) => Some(r as usize),
                Loc::Xmm(x) => Some(16 + x as usize),
                Loc::Stack(disp) => {
                    let next = holders.len();
                    let place = *stack_homes.entry(disp).or_insert(next);
                    if place == next {
                        holders.push(Vec::new());
                    }
                    Some(place)
                }
                Loc::FrameAddr(_) | Loc::Imm(_) | Loc::Float(_) | Loc::Loaded | Loc::Passed => None,
            };
            if let Some(p) = place {
                holders[p].push(v);
                of[v] = Some(p);
            }
        }
        Ok(Places { of, holders })
    }

    /// The place numbers of a set of registers.
    fn of_set(set: RegSet) -> impl Iterator<Item = usize> {
        (0..REGISTER_PLACES).filter(move |&i| set >> i & 1 == 1)
    }
}

/// Check a finished assignment for one function.
///
/// The check follows the code in the order it runs and tracks, for every value, whether the
/// place it is kept in has been overwritten since the value was last written: by another
/// value, by a call, or by an instruction using the register as working space. Reading a
/// value in that state is an error.
///
/// A value that some path reads without ever writing is not reported: nothing overwrote it.
pub(super) fn check_assignment(f: &IrFn, locs: &[Loc], made: &[Made], framed: bool, lost: &Lost) -> Result<(), String> {
    let n = f.vreg_types.len();
    if f.blocks.is_empty() || n == 0 {
        return Ok(());
    }
    let places = Places::new(locs)?;
    // Only places that something can overwrite are followed: every register, and a stack
    // home shared by more than one value. Each is followed by which of its values it still
    // holds correctly, so the work at each instruction is per place, not per value.
    let mut track: Vec<Option<usize>> = vec![None; places.holders.len()];
    let mut tracked = 0;
    for (pl, holders) in places.holders.iter().enumerate() {
        if pl < REGISTER_PLACES || holders.len() > 1 {
            track[pl] = Some(tracked);
            tracked += 1;
        }
    }
    let loaded_from = loaded_from(f, made);
    let ck = Checker { places: &places, track: &track, made, framed, loaded_from: &loaded_from, lost, types: &f.vreg_types };
    let succs = successors(f);
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); f.blocks.len()];
    for (i, targets) in succs.iter().enumerate() {
        for &t in targets {
            preds[t].push(i);
        }
    }

    let mut errors: Vec<String> = Vec::new();

    // On entry the parameters are moved from the registers they arrive in to where the
    // function keeps them, in an order that loses none of them.
    let mut entry = vec![Held::Any; tracked];
    for &(p, _) in &f.params {
        ck.write(&mut entry, p, None);
    }

    // What a place holds correctly only shrinks along a path until it is written again,
    // and merging paths keeps what both hold, so repeating until nothing changes reaches
    // a fixed answer.
    let mut at_end: Vec<Vec<Held>> = vec![vec![Held::Any; tracked]; f.blocks.len()];
    let mut at_start: Vec<Vec<Held>> = vec![vec![Held::Any; tracked]; f.blocks.len()];
    loop {
        let mut changed = false;
        for i in 0..f.blocks.len() {
            let mut state = if i == 0 { entry.clone() } else { vec![Held::Any; tracked] };
            for &p in &preds[i] {
                for (a, b) in state.iter_mut().zip(&at_end[p]) {
                    *a = a.meet(*b);
                }
            }
            at_start[i] = state.clone();
            ck.run_block(&mut state, &f.blocks[i], None);
            if state != at_end[i] {
                at_end[i] = state;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for (i, block) in f.blocks.iter().enumerate() {
        let mut state = at_start[i].clone();
        ck.run_block(&mut state, block, Some(&mut errors));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        let shown = errors.len().min(4);
        let more = if errors.len() > shown { format!(" (and {} more)", errors.len() - shown) } else { String::new() };
        Err(format!("{}{more}", errors[..shown].join("; ")))
    }
}

/// Which of a place's values it still holds correctly. `Any`: nothing has been written
/// there on any path yet. Otherwise at most two values: the one just written, and the
/// source of a copy that shares the place.
///
/// A set is always written one way: its values in rising order, none twice, the unused
/// entries zero. `check_assignment` repeats until no block's state changes and compares
/// states with `==`, so one set written two ways would look like a change every time round
/// (BUG 278: a value copied to itself was held as `[v, v]` on one path and `[v]` on another,
/// and the check never ended).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Any,
    These([VReg; 2], u8),
}

impl Held {
    /// Nothing: the place was overwritten.
    fn none() -> Held {
        Held::These([0; 2], 0)
    }

    /// `v` alone.
    fn one(v: VReg) -> Held {
        Held::These([v, 0], 1)
    }

    /// `v` and `same`, which is `v` alone when they are one value.
    fn two(v: VReg, same: VReg) -> Held {
        match v.cmp(&same) {
            std::cmp::Ordering::Equal => Held::one(v),
            std::cmp::Ordering::Less => Held::These([v, same], 2),
            std::cmp::Ordering::Greater => Held::These([same, v], 2),
        }
    }

    /// The values written there: none where nothing has been, though `has` is true of every value.
    fn written(&self) -> &[VReg] {
        match self {
            Held::Any => &[],
            Held::These(vs, k) => &vs[..*k as usize],
        }
    }

    fn has(self, v: VReg) -> bool {
        match self {
            Held::Any => true,
            Held::These(vs, k) => vs[..k as usize].contains(&v),
        }
    }

    /// What both paths hold. The values kept stay in the order they were in, so the result
    /// is written the one way too.
    fn meet(self, other: Held) -> Held {
        match (self, other) {
            (Held::Any, x) | (x, Held::Any) => x,
            (Held::These(vs, k), b) => {
                let mut out = [0; 2];
                let mut m = 0u8;
                for &v in &vs[..k as usize] {
                    if b.has(v) {
                        out[m as usize] = v;
                        m += 1;
                    }
                }
                Held::These(out, m)
            }
        }
    }
}

struct Checker<'a> {
    places: &'a Places,
    track: &'a [Option<usize>],
    made: &'a [Made],
    framed: bool,
    loaded_from: &'a [Option<VReg>],
    lost: &'a Lost,
    types: &'a [IrTy],
}

impl Checker<'_> {
    fn slot(&self, v: VReg) -> Option<usize> {
        self.places.of[v].and_then(|p| self.track[p])
    }

    fn holds(&self, state: &[Held], v: VReg) -> bool {
        let there = |v: VReg| self.slot(v).is_none_or(|t| state[t].has(v));
        there(v) && self.loaded_from[v].is_none_or(there)
    }

    fn clobber(&self, state: &mut [Held], place: usize) {
        if let Some(t) = self.track[place] {
            state[t] = Held::none();
        }
    }

    /// `v` was just written; `same_value` still reads correctly from the shared place.
    fn write(&self, state: &mut [Held], v: VReg, same_value: Option<VReg>) {
        if let Some(t) = self.slot(v) {
            state[t] = match same_value {
                Some(s) => Held::two(v, s),
                None => Held::one(v),
            };
        }
    }

    fn run_block(&self, state: &mut [Held], block: &BasicBlock, mut errors: Option<&mut Vec<String>>) {
        for (k, ins) in block.instrs.iter().enumerate() {
            let result = instr_def(ins);
            // Working registers are overwritten first: an operand kept in one is lost.
            let working = works_in(ins, self.made, self.framed);
            for place in Places::of_set(working.within) {
                self.clobber(state, place);
                if let (Some(d), Some(e)) = (result, errors.as_deref_mut())
                    && working.result >> place & 1 == 0
                    && self.places.of[d] == Some(place) {
                        e.push(format!(
                            "block {} instruction {k} keeps its result v{d} in a register it uses as working space",
                            block.id
                        ));
                    }
            }
            for_each_use(ins, |u| {
                if !self.holds(state, u)
                    && let Some(e) = errors.as_deref_mut() {
                        e.push(format!("block {} instruction {k} reads v{u} after its place was overwritten", block.id));
                    }
            });
            if is_call(ins) {
                for place in Places::of_set(self.lost.by(ins)) {
                    self.clobber(state, place);
                }
                for place in Places::of_set(ALL_XMMS) {
                    if self.track[place].is_some_and(|t| state[t].written().iter().any(|&v| self.types[v].ymm())) {
                        self.clobber(state, place);
                    }
                }
            }
            if let (Some(d), Some(u), Some(e)) = (result, read_after_result(ins, self.made), errors.as_deref_mut())
                && self.places.of[d].is_some()
                && self.places.of[d] == self.places.of[u]
            {
                e.push(format!("block {} instruction {k} reads v{u} after it has written its result v{d} there", block.id));
            }
            if let Some(d) = result {
                let same_value = match *ins {
                    Instr::Copy { src, .. } if self.places.of[src] == self.places.of[d] && self.holds(state, src) => {
                        Some(src)
                    }
                    _ => None,
                };
                self.write(state, d, same_value);
            }
        }
        for place in Places::of_set(end_works_in(&block.term, self.made)) {
            self.clobber(state, place);
        }
        for_each_term_use(&block.term, |u| {
            if !self.holds(state, u)
                && let Some(e) = errors.as_deref_mut() {
                    e.push(format!("the end of block {} reads v{u} after its place was overwritten", block.id));
                }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn function(values: usize, blocks: Vec<BasicBlock>) -> IrFn {
        IrFn {
pure_fn: false,
            ends: false, instead: None,
            id: 0,
            name: "t".to_string(),
            params: Vec::new(),
            ret_ty: Some(IrTy::I64),
            has_sret: false,
            gives: None,
            outside: false,
            slots: Vec::new(),
            scopes: Vec::new(),
            blocks,
            vreg_types: vec![IrTy::I64; values],
        }
    }

    fn block(id: usize, instrs: Vec<Instr>, term: Terminator) -> BasicBlock {
        BasicBlock { id, instrs, term }
    }

    fn constant(dst: VReg, val: i64) -> Instr {
        Instr::ConstInt { dst, val }
    }

    fn add(dst: VReg, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    fn call(dst: VReg, args: &[VReg]) -> Instr {
        Instr::Call {
            dst: Some(dst),
            fn_id: 0,
            args: args.iter().map(|&a| (a, IrTy::I64)).collect(),
            ret_ty: Some(IrTy::I64),
        }
    }

    fn ret(v: VReg) -> Terminator {
        Terminator::Ret(Some((v, IrTy::I64)))
    }

    /// The table the emitter would build: a register where one was assigned, and
    /// otherwise a stack home of the value's own.
    fn table(a: &Assignment) -> Vec<Loc> {
        (0..a.regs.len())
            .map(|v| match (a.regs[v], a.xmms[v]) {
                (Some(r), _) => Loc::Reg(r),
                (_, Some(x)) => Loc::Xmm(x),
                _ => Loc::Stack(-8 * (v as i32 + 1)),
            })
            .collect()
    }

    fn assign(f: &IrFn) -> Assignment {
        assign_registers(f, &crate::codegen::emit::made(f), &Lost::default())
    }

    fn check(f: &IrFn, locs: &[Loc]) -> Result<(), String> {
        let framed = locs.iter().zip(&f.vreg_types).any(|(l, ty)| matches!(l, Loc::Stack(_)) && *ty == IrTy::I64);
        check_assignment(f, locs, &crate::codegen::emit::made(f), framed, &Lost::default())
    }

    // ---- constants

    /// v0 = a 64-bit constant, then `between` values written, each from the one before, then
    /// v0 read once more.
    fn constant_across(between: usize) -> IrFn {
        let n = between + 3;
        let mut instrs = vec![constant(0, 0x1234_5678_9ABC), constant(1, 1)];
        for k in 0..between {
            instrs.push(add(k + 2, k + 1, k + 1));
        }
        instrs.push(add(n - 1, between + 1, 0));
        function(n, vec![block(0, instrs, ret(n - 1))])
    }

    #[test]
    fn a_constant_kept_over_a_short_reach_may_have_a_register() {
        let a = assign(&constant_across(20));
        assert!(a.regs[0].is_some());
        assert!(a.conflicts.count(0) >= 20);
    }

    #[test]
    fn a_constant_kept_over_a_long_reach_is_written_where_it_is_used() {
        // BUG 269: it would conflict with every value written in between.
        let a = assign(&constant_across(2000));
        assert!(a.regs[0].is_none());
        assert!(a.conflicts.count(0) == 0);
    }

    // ---- the check

    #[test]
    fn accepts_values_in_separate_registers() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rdi)];
        assert_eq!(check(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_value_read_after_its_register_was_reused() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rdi)];
        let err = check(&f, &locs).unwrap_err();
        assert!(err.contains("reads v0"), "{err}");
    }

    #[test]
    fn accepts_a_stack_home_shared_by_values_that_never_overlap() {
        // v0 is last read before v2 is written, so the two may share a home.
        let f = function(
            4,
            vec![block(0, vec![constant(0, 1), add(1, 0, 0), constant(2, 2), add(3, 1, 2)], ret(3))],
        );
        let locs = [Loc::Stack(-8), Loc::Reg(Reg::Rbx), Loc::Stack(-8), Loc::Reg(Reg::Rsi)];
        assert_eq!(check(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_two_values_sharing_one_stack_home() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Stack(-16), Loc::Stack(-16), Loc::Reg(Reg::Rdi)];
        assert!(check(&f, &locs).unwrap_err().contains("reads v0"));
    }

    #[test]
    fn accepts_a_copy_sharing_its_source_register() {
        let f = function(
            3,
            vec![block(0, vec![constant(0, 1), Instr::Copy { dst: 1, src: 0 }, add(2, 0, 1)], ret(2))],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_copy_source_read_after_the_copy_was_changed() {
        // v1 = v0, then v1 is given a new value in the shared register, then v0 is read.
        let f = function(
            3,
            vec![block(
                0,
                vec![constant(0, 1), Instr::Copy { dst: 1, src: 0 }, constant(1, 5), add(2, 0, 1)],
                ret(2),
            )],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert!(check(&f, &locs).unwrap_err().contains("reads v0"));
    }

    #[test]
    fn rejects_an_overwrite_that_only_shows_on_the_second_pass_of_a_loop() {
        // v0 is set before the loop. The loop body reads it, then reuses its register.
        let f = function(
            3,
            vec![
                block(0, vec![constant(0, 1)], Terminator::Jump(1)),
                block(
                    1,
                    vec![add(1, 0, 0), constant(2, 9)],
                    Terminator::Branch { cond: 1, then_bb: 1, else_bb: 2 },
                ),
                block(2, vec![], ret(1)),
            ],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rbx)];
        let err = check(&f, &locs).unwrap_err();
        assert!(err.contains("block 1") && err.contains("reads v0"), "{err}");
    }

    fn compare(dst: VReg, op: BinaryOp, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    /// The check, on a thread of its own: `None` if it has not ended in ten seconds.
    fn check_within_time(f: IrFn, locs: Vec<Loc>) -> Option<Result<(), String>> {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(check(&f, &locs));
        });
        receive.recv_timeout(std::time::Duration::from_secs(10)).ok()
    }

    /// `x |= 0` before a counted loop that adds to `x` on one of two ways round, as the
    /// optimizer leaves it: v0 is `x`, copied to itself; v11 is `x + 1`, made in `x`'s register
    /// and copied back. The loop is entered from block 6, numbered after its latch (block 2),
    /// and the latch is reached from block 7, which leaves `x` alone, and block 8, which writes it.
    fn loop_with(first: Vec<Instr>, back: Vec<Instr>) -> (IrFn, Vec<Loc>) {
        let f = function(
            12,
            vec![
                block(0, first, Terminator::Branch { cond: 2, then_bb: 4, else_bb: 5 }),
                block(1, vec![compare(5, BinaryOp::Lt, 3, 4)], Terminator::Branch { cond: 5, then_bb: 7, else_bb: 3 }),
                block(2, vec![Instr::AddImm { dst: 6, src: 3, imm: 1 }, Instr::Copy { dst: 3, src: 6 }], Terminator::Jump(1)),
                block(3, vec![constant(7, 0)], ret(7)),
                block(4, vec![constant(8, 1)], Terminator::Jump(6)),
                block(5, vec![constant(8, 1)], Terminator::Jump(6)),
                block(6, vec![constant(3, 0), Instr::Copy { dst: 4, src: 8 }], Terminator::Jump(1)),
                block(
                    7,
                    vec![constant(9, 1), compare(10, BinaryOp::Eq, 3, 9)],
                    Terminator::Branch { cond: 10, then_bb: 2, else_bb: 8 },
                ),
                block(8, back, Terminator::Jump(2)),
            ],
        );
        // `x` and `x + 1` share a register; every other value has a home of its own.
        let mut locs: Vec<Loc> = (0..12i32).map(|v| Loc::Stack(-8 * (v + 1))).collect();
        locs[0] = Loc::Reg(Reg::Rbx);
        locs[11] = Loc::Reg(Reg::Rbx);
        (f, locs)
    }

    #[test]
    fn the_check_ends_when_a_value_is_copied_to_itself() {
        // BUG 278: `[v0, v0]` from the self-copy met `[v0]` from the loop, the same set written
        // two ways, and each time round the check took one for a change from the other.
        let (f, locs) = loop_with(
            vec![constant(1, 1), constant(0, 1), Instr::Copy { dst: 0, src: 0 }, compare(2, BinaryOp::Ge, 0, 1)],
            vec![Instr::AddImm { dst: 11, src: 0, imm: 1 }, Instr::Copy { dst: 0, src: 11 }],
        );
        assert_eq!(check_within_time(f, locs), Some(Ok(())), "the check did not end");
    }

    #[test]
    fn the_check_ends_when_two_values_are_copied_each_way() {
        // The same set from copies made in opposite directions: `v0 = v11` on the way in,
        // `v11 = v0` on the way round, both in one register.
        let (f, locs) = loop_with(
            vec![constant(1, 1), constant(11, 1), Instr::Copy { dst: 0, src: 11 }, compare(2, BinaryOp::Ge, 0, 1)],
            vec![Instr::Copy { dst: 11, src: 0 }],
        );
        assert_eq!(check_within_time(f, locs), Some(Ok(())), "the check did not end");
    }

    #[test]
    fn one_set_of_held_values_is_written_one_way() {
        assert!(Held::two(3, 3) == Held::one(3));
        assert!(Held::two(3, 7) == Held::two(7, 3));
        // Meeting keeps what both hold, whichever is asked first.
        assert!(Held::two(3, 7).meet(Held::one(3)) == Held::one(3).meet(Held::two(3, 7)));
        assert!(Held::two(3, 7).meet(Held::two(7, 3)) == Held::two(3, 7));
        assert!(Held::one(3).meet(Held::one(7)) == Held::none());
    }

    #[test]
    fn accepts_register_reuse_after_the_last_read() {
        let f = function(
            4,
            vec![block(0, vec![constant(0, 1), add(1, 0, 0), constant(2, 3), add(3, 1, 2)], ret(3))],
        );
        // v2 reuses v0's register once v0 is no longer read.
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rdi)];
        assert_eq!(check(&f, &locs), Ok(()));
    }

    #[test]
    fn ignores_a_value_that_one_path_never_writes() {
        let f = function(
            2,
            vec![
                block(0, vec![constant(0, 1)], Terminator::Branch { cond: 0, then_bb: 1, else_bb: 2 }),
                block(1, vec![constant(1, 7)], Terminator::Jump(2)),
                block(2, vec![], ret(1)),
            ],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_register_that_is_not_assignable() {
        let f = function(1, vec![block(0, vec![constant(0, 1)], ret(0))]);
        let err = check(&f, &[Loc::Reg(Reg::Rbp)]).unwrap_err();
        assert!(err.contains("not an assignable register"), "{err}");
    }

    #[test]
    fn values_recomputed_at_each_use_have_no_place_to_overwrite() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Imm(1), Loc::Imm(2), Loc::Reg(Reg::Rbx)];
        assert_eq!(check(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_volatile_register_read_after_a_call() {
        // v0 is needed after the call, so it cannot be in a register the call destroys.
        let f = function(3, vec![block(0, vec![constant(0, 1), call(1, &[]), add(2, 0, 1)], ret(2))]);
        let bad = [Loc::Reg(Reg::R10), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert!(check(&f, &bad).unwrap_err().contains("reads v0"));
        let good = [Loc::Reg(Reg::Rdi), Loc::Reg(Reg::R10), Loc::Reg(Reg::Rsi)];
        assert_eq!(check(&f, &good), Ok(()));
    }

    #[test]
    fn a_wide_value_needed_after_a_call_has_no_register() {
        // v1, 32 bytes, is read before the call and stored after it: no register keeps its upper half.
        let f_ty = IrTy::floats;
        let mut f = function(3, vec![block(0, vec![constant(0, 1 << 40), Instr::WideLoad { dst: 1, addr: 0, bytes: 32, whole: None }, call(2, &[]), Instr::WideStore { addr: 0, val: 1, bytes: 32 }], ret(2))]);
        f.vreg_types[1] = f_ty(false, 4);
        assert_eq!(assign(&f).xmms[1], None);
        let kept = |x| [Loc::Reg(Reg::Rbx), Loc::Xmm(x), Loc::Reg(Reg::Rsi)];
        assert!(check(&f, &kept(Xmm::Xmm12)).unwrap_err().contains("reads v1"));
        // 16 bytes are kept whole.
        f.vreg_types[1] = f_ty(false, 2);
        assert_eq!(check(&f, &kept(Xmm::Xmm12)), Ok(()));
        assert!(assign(&f).xmms[1].is_some());
    }

    #[test]
    fn a_call_takes_no_register_a_wide_value_is_not_yet_in() {
        // v3 is set on one path of two after a call, in the register v4, 32 bytes, has later.
        let f_ty = IrTy::floats;
        let mut f = function(6, vec![
            block(0, vec![constant(0, 1 << 40), call(1, &[])], Terminator::Branch { cond: 1, then_bb: 1, else_bb: 2 }),
            block(1, vec![Instr::Load { dst: 3, addr: 0, size: MemSize::F64, signed: false }], Terminator::Jump(2)),
            block(2, vec![
                Instr::Store { addr: 0, val: 3, size: MemSize::F64 },
                Instr::WideLoad { dst: 4, addr: 0, bytes: 32, whole: None },
                Instr::WideStore { addr: 0, val: 4, bytes: 32 },
            ], ret(0)),
        ]);
        f.vreg_types[3] = IrTy::F64;
        f.vreg_types[4] = f_ty(false, 4);
        let mut locs = [Loc::Imm(0); 6];
        (locs[0], locs[1], locs[3], locs[4]) = (Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Xmm(Xmm::Xmm12), Loc::Xmm(Xmm::Xmm12));
        assert_eq!(check(&f, &locs), Ok(()));
    }

    #[test]
    fn accepts_a_call_argument_kept_in_any_volatile_register() {
        // Arguments are moved into place in a safe order, so one may wait in any of them.
        let f = function(2, vec![block(0, vec![constant(0, 1), call(1, &[0])], ret(1))]);
        for r in VOLATILE_REGS {
            assert_eq!(check(&f, &[Loc::Reg(r), Loc::Reg(Reg::Rbx)]), Ok(()), "{r:?}");
        }
    }

    fn rotation(dst: VReg, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op: BinaryOp::Rotl64, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    fn divide(dst: VReg, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op: BinaryOp::Div, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    #[test]
    fn rejects_values_kept_in_the_register_a_rotation_or_division_needs() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 0x2_0000_0000), rotation(2, 0, 1)], ret(2))]);
        // The value being rotated would be lost when the amount is loaded into CL.
        let lost = [Loc::Reg(Reg::Rcx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert!(check(&f, &lost).unwrap_err().contains("reads v0"));
        // The result cannot be built in the register that holds the amount.
        let result = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rcx)];
        assert!(check(&f, &result).unwrap_err().contains("working space"));
        let fine = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rdx)];
        assert_eq!(check(&f, &fine), Ok(()));

        let g = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), divide(2, 0, 1)], ret(2))]);
        let divisor = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rdx), Loc::Reg(Reg::Rsi)];
        assert!(check(&g, &divisor).unwrap_err().contains("reads v1"));
        let fine = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rcx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check(&g, &fine), Ok(()));
    }

    #[test]
    fn the_assignment_keeps_values_out_of_the_registers_a_rotation_or_division_needs() {
        // Six values are live at the rotation and the division, enough to reach the argument
        // registers. The check fails if any of them was put where those instructions work.
        let mut instrs: Vec<Instr> = (0..6).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        instrs.push(rotation(6, 0, 1));
        instrs.push(divide(7, 2, 3));
        let mut sum = 7;
        for (k, v) in [0usize, 1, 2, 3, 4, 5, 6].into_iter().enumerate() {
            instrs.push(add(8 + k, sum, v));
            sum = 8 + k;
        }
        let f = function(15, vec![block(0, instrs, ret(sum))]);
        let a = assign(&f);
        assert!(a.regs.iter().take(6).all(|r| r.is_some()));
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_parameter_stays_in_the_register_it_arrives_in() {
        let mut f = function(3, vec![block(0, vec![add(2, 0, 1)], ret(2))]);
        f.params = vec![(0, IrTy::I64), (1, IrTy::I64)];
        let a = assign(&f);
        assert_eq!((a.regs[0], a.regs[1]), (Some(Reg::Rcx), Some(Reg::Rdx)));
        assert!(a.saved_regs.is_empty());
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_value_last_used_as_an_argument_is_made_in_that_argument_register() {
        let f = function(
            4,
            vec![block(
                0,
                vec![constant(0, 0x100_0000_0000), constant(1, 0x200_0000_0000), constant(2, 0x300_0000_0000), call(3, &[0, 1, 2])],
                ret(3),
            )],
        );
        let a = assign(&f);
        assert_eq!((a.regs[0], a.regs[1], a.regs[2]), (Some(Reg::Rcx), Some(Reg::Rdx), Some(Reg::R8)));
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn an_argument_needed_after_its_call_is_not_kept_in_an_argument_register() {
        let f = function(
            3,
            vec![block(0, vec![constant(0, 0x100_0000_0000), call(1, &[0]), add(2, 0, 1)], ret(2))],
        );
        let a = assign(&f);
        assert!(PRESERVED_REGS.contains(&a.regs[0].unwrap()), "{:?}", a.regs[0]);
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn rejects_a_value_kept_in_a_block_copy_working_register() {
        // v2 is read after the copy, which walks a pointer in R10.
        let f = function(
            4,
            vec![block(
                0,
                vec![constant(0, 1), constant(1, 2), constant(2, 3), Instr::MemCopy { dst: 0, src: 1, size: 16, over: false, by_32: false }, add(3, 2, 2)],
                ret(3),
            )],
        );
        let bad = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::R10), Loc::Reg(Reg::Rdi)];
        assert!(check(&f, &bad).unwrap_err().contains("reads v2"));
        let good = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::R8), Loc::Reg(Reg::Rdi)];
        assert_eq!(check(&f, &good), Ok(()));
    }

    #[test]
    fn accepts_parameters_kept_in_each_others_incoming_registers() {
        // The moves on entry are ordered, so even a full swap is sound.
        let mut f = function(3, vec![block(0, vec![add(2, 0, 1)], ret(2))]);
        f.params = vec![(0, IrTy::I64), (1, IrTy::I64)];
        let swapped = [Loc::Reg(Reg::Rdx), Loc::Reg(Reg::Rcx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check(&f, &swapped), Ok(()));
    }

    // ---- the assignment

    #[test]
    fn values_live_together_get_different_registers() {
        let f = function(3, vec![block(0, vec![constant(0, 0x100_0000_0000), constant(1, 0x200_0000_0000), add(2, 0, 1)], ret(2))]);
        let a = assign(&f);
        assert!(a.regs[0].is_some() && a.regs[1].is_some());
        assert_ne!(a.regs[0], a.regs[1]);
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_value_needed_after_a_call_gets_a_preserved_register() {
        let f = function(3, vec![block(0, vec![constant(0, 0x100_0000_0000), call(1, &[]), add(2, 0, 1)], ret(2))]);
        let a = assign(&f);
        assert!(PRESERVED_REGS.contains(&a.regs[0].unwrap()), "{:?}", a.regs[0]);
        assert_eq!(a.saved_regs, vec![a.regs[0].unwrap()]);
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn values_that_never_cross_a_call_use_volatile_registers_and_save_nothing() {
        let f = function(3, vec![block(0, vec![constant(0, 0x100_0000_0000), constant(1, 0x200_0000_0000), add(2, 0, 1)], ret(2))]);
        let a = assign(&f);
        for v in 0..3 {
            assert!(VOLATILE_REGS.contains(&a.regs[v].unwrap()), "v{v} in {:?}", a.regs[v]);
        }
        assert!(a.saved_regs.is_empty());
    }

    #[test]
    fn a_register_is_reused_once_its_value_is_no_longer_needed() {
        // Thirty values, each needed only until the next is made, fit in one register:
        // a result may take over the register of an operand that is no longer needed.
        let mut instrs = vec![constant(0, 0x100_0000_0000)];
        for v in 1..30 {
            instrs.push(add(v, v - 1, v - 1));
        }
        let f = function(30, vec![block(0, instrs, ret(29))]);
        let a = assign(&f);
        let mut used: Vec<Reg> = a.regs.iter().map(|r| r.expect("every value fits")).collect();
        used.sort_by_key(|r| *r as u8);
        used.dedup();
        // The last is returned, so it is the register a result is returned in.
        assert_eq!(used, [Reg::Rax]);
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn more_values_than_registers_still_passes_the_check() {
        // Twenty values are all needed after the call, far more than there are registers.
        let mut instrs: Vec<Instr> = (0..20).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        instrs.push(call(20, &[]));
        let mut sum = 20;
        for v in 0..20 {
            instrs.push(add(21 + v, sum, v));
            sum = 21 + v;
        }
        let f = function(41, vec![block(0, instrs, ret(sum))]);
        let a = assign(&f);
        let kept = (0..20).filter(|&v| a.regs[v].is_some()).count();
        assert!(kept > 0 && kept <= PRESERVED_REGS.len(), "{kept}");
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_loop_value_wins_a_register_over_values_outside_the_loop() {
        // Block 1 is a loop. Ten values are made before it and read after it, and one value
        // is updated inside it. With all of them needed across the loop's call, the value
        // used inside the loop must be among those that get a register.
        let mut before: Vec<Instr> = (0..10).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        before.push(constant(10, 0x100_0000_0000));
        let body = vec![call(11, &[]), add(10, 10, 11)];
        let mut after = Vec::new();
        let mut sum = 10;
        for v in 0..10 {
            after.push(add(12 + v, sum, v));
            sum = 12 + v;
        }
        let f = function(
            22,
            vec![
                block(0, before, Terminator::Jump(1)),
                block(1, body, Terminator::Branch { cond: 10, then_bb: 1, else_bb: 2 }),
                block(2, after, ret(sum)),
            ],
        );
        let a = assign(&f);
        assert!(a.regs[10].is_some(), "the loop value was left without a register");
        assert_eq!(check(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn bug661_a_function_of_no_values_puts_back_what_its_calls_lose() {
        let calls = Instr::Call { dst: None, fn_id: 0, args: Vec::new(), ret_ty: None };
        let mut f = function(0, vec![block(0, vec![calls], Terminator::Ret(None))]);
        f.outside = true;
        assert_eq!(assign(&f).saved_xmms, LENT_XMMS);
        f.outside = false;
        assert_eq!(assign(&f).saved_xmms, []);
    }

    #[test]
    fn the_same_function_always_gets_the_same_assignment() {
        let mut instrs: Vec<Instr> = (0..12).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        instrs.push(call(12, &[0, 1]));
        for v in 0..11 {
            instrs.push(add(13 + v, v, v + 1));
        }
        let f = function(24, vec![block(0, instrs, ret(23))]);
        let (a, b) = (assign(&f), assign(&f));
        assert_eq!(a.regs, b.regs);
        assert_eq!(a.saved_regs, b.saved_regs);
    }
}
