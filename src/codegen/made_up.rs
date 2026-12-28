//! The register allocator run against its own checks, on functions made up at random: every kind of
//! instruction, in blocks that jump anywhere, with few values at once and with many more than there
//! are registers. No program is run. Each function is assigned registers and written, and one of two
//! checks stops at a mistake: `regalloc::check_assignment`, which follows every value through every
//! path to see that nothing is written over it, and `emit::hold_to`, which holds the code written
//! for each instruction to the registers it is said to work in.

use crate::ast::{BinaryOp, UnaryOp};
use crate::builtins::{AtomicRmw, Intrinsic, MemOrder};
use crate::ir::*;

/// splitmix64: the same functions on every run.
struct Rand(u64);

impl Rand {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    fn yes(&mut self) -> bool {
        self.below(2) == 1
    }
}

struct Maker {
    r: Rand,
    types: Vec<IrTy>,
    /// The values already written somewhere before here, which is where an operand is taken from.
    written: Vec<VReg>,
}

const INTS: [IrTy; 1] = [IrTy::I64];

impl Maker {
    /// A value of one of `types` to read; one is written just before where there is none.
    fn read(&mut self, types: &[IrTy], out: &mut Vec<Instr>) -> VReg {
        let there: Vec<VReg> = self.written.iter().copied().filter(|&v| types.contains(&self.types[v])).collect();
        if there.is_empty() || self.r.below(12) == 0 {
            let ty = self.r.of(types);
            let dst = self.new_value(ty);
            out.push(self.constant(dst));
            self.written.push(dst);
            return dst;
        }
        // Most often one of the last few, so that lives are of every length.
        if self.r.yes() { there[there.len() - 1 - self.r.below(there.len().min(4))] } else { self.r.of(&there) }
    }

    fn int(&mut self, out: &mut Vec<Instr>) -> VReg {
        self.read(&INTS, out)
    }

    fn new_value(&mut self, ty: IrTy) -> VReg {
        self.types.push(ty);
        self.types.len() - 1
    }

    /// Where a result goes: a new value, or now and then one written already.
    fn result(&mut self, ty: IrTy) -> VReg {
        let there: Vec<VReg> = self.written.iter().copied().filter(|&v| self.types[v] == ty).collect();
        if !there.is_empty() && self.r.below(5) == 0 { self.r.of(&there) } else { self.new_value(ty) }
    }

    fn constant(&mut self, dst: VReg) -> Instr {
        if self.types[dst] == IrTy::I64 {
            Instr::ConstInt { dst, val: self.r.of(&[0, 1, -1, 7, 300, i64::MIN, 0x1234_5678_9ABC, 1 << 31]) }
        } else {
            Instr::ConstFloat { dst, val: self.r.of(&[0.0, -0.0, 1.0, 0.1, 1e300, f64::NAN, f64::INFINITY]) }
        }
    }

    fn arguments(&mut self, out: &mut Vec<Instr>) -> Vec<(VReg, IrTy)> {
        let most = self.r.of(&[0, 2, 4, 4, 7]);
        (0..self.r.below(most + 1))
            .map(|_| {
                let v = self.read(&[IrTy::I64, IrTy::I64, IrTy::F64, IrTy::F32], out);
                (v, self.types[v])
            })
            .collect()
    }

    fn answer(&mut self) -> (Option<VReg>, Option<IrTy>) {
        let ty = self.r.of(&[None, Some(IrTy::I64), Some(IrTy::F64), Some(IrTy::F32)]);
        (ty.map(|ty| self.result(ty)), ty)
    }

    fn instruction(&mut self, slots: usize, out: &mut Vec<Instr>) {
        let float = self.r.of(&[IrTy::F64, IrTy::F64, IrTy::F32]);
        let compares = [BinaryOp::Eq, BinaryOp::Ne, BinaryOp::Lt, BinaryOp::Le, BinaryOp::Gt, BinaryOp::Ge];
        let sizes = [MemSize::B1, MemSize::B2, MemSize::B4, MemSize::B8, MemSize::B8];
        let signed = self.r.yes();
        let made = match self.r.below(45) {
            0 => {
                let dst = self.result(self.types.last().copied().unwrap_or(IrTy::I64));
                self.constant(dst)
            }
            1 => Instr::SlotAddr { dst: self.new_value(IrTy::I64), slot: self.r.below(slots) },
            2 => {
                let src = self.read(&[IrTy::I64, IrTy::F64, IrTy::F32], out);
                Instr::Copy { src, dst: self.result(self.types[src]) }
            }
            3..=5 => {
                let addr = self.int(out);
                let (size, ty) = match self.r.below(3) {
                    0 => (MemSize::F64, IrTy::F64),
                    1 => (MemSize::F32, IrTy::F32),
                    _ => (self.r.of(&sizes), IrTy::I64),
                };
                Instr::Load { addr, size, signed, dst: self.result(ty) }
            }
            6..=8 => {
                let (addr, val) = (self.int(out), self.read(&[IrTy::I64, IrTy::F64, IrTy::F32], out));
                let size = match self.types[val] {
                    IrTy::F64 => MemSize::F64,
                    IrTy::F32 => MemSize::F32,
                    IrTy::I64 => self.r.of(&sizes),
                    IrTy::Wide { .. } => unreachable!("a made-up program has no lanes"),
                };
                Instr::Store { addr, val, size }
            }
            9 => Instr::MemCopy { dst: self.int(out), src: self.int(out), size: self.r.of(&[0, 1, 8, 15, 16, 24, 40, 63, 64, 65, 128, 129, 400]), over: self.r.of(&[false, true]), by_32: self.r.of(&[false, true]) },
            10 => Instr::MemZero { dst: self.int(out), size: self.r.of(&[0, 1, 8, 15, 16, 24, 40, 128, 129, 400]) },
            11 | 12 => Instr::AddImm { src: self.int(out), imm: self.r.of(&[0, 1, -8, 100_000]), dst: self.result(IrTy::I64) },
            13 => Instr::MulImm { src: self.int(out), imm: self.r.of(&[3, -7, 1000]), dst: self.result(IrTy::I64) },
            14 => Instr::DivImm {
                src: self.int(out),
                divisor: self.r.of(&[2, 3, 7, 10, 64, 641]),
                signed,
                rem: self.r.yes(),
                dst: self.result(IrTy::I64),
            },
            15 => Instr::ShlImm { src: self.int(out), shift: self.r.below(64) as u8, dst: self.result(IrTy::I64) },
            16 => Instr::ShrImm { src: self.int(out), shift: self.r.below(64) as u8, signed, dst: self.result(IrTy::I64) },
            17..=20 => {
                let op = self.r.of(&[
                    BinaryOp::Add, BinaryOp::Sub, BinaryOp::Mul, BinaryOp::BitAnd, BinaryOp::BitOr, BinaryOp::BitXor, BinaryOp::Shl, BinaryOp::Shr,
                    BinaryOp::Div, BinaryOp::Mod, BinaryOp::Rotl64, BinaryOp::Rotr32, BinaryOp::Eq, BinaryOp::Lt, BinaryOp::Ge,
                ]);
                Instr::BinOp { op, lhs: self.int(out), rhs: self.int(out), ty: IrTy::I64, signed, dst: self.result(IrTy::I64) }
            }
            21..=24 => {
                let op = self.r.of(&[BinaryOp::Add, BinaryOp::Sub, BinaryOp::Mul, BinaryOp::Div]);
                Instr::BinOp { op, lhs: self.read(&[float], out), rhs: self.read(&[float], out), ty: float, signed: true, dst: self.result(float) }
            }
            25 => Instr::BinOp {
                op: self.r.of(&compares),
                lhs: self.read(&[float], out),
                rhs: self.read(&[float], out),
                ty: float,
                signed: true,
                dst: self.result(IrTy::I64),
            },
            26 => {
                let op = self.r.of(&[UnaryOp::Neg, UnaryOp::BitNot, UnaryOp::Not]);
                Instr::UnOp { op, src: self.int(out), ty: IrTy::I64, dst: self.result(IrTy::I64) }
            }
            27 => Instr::UnOp { op: UnaryOp::Neg, src: self.read(&[float], out), ty: float, dst: self.result(float) },
            28 => Instr::IntToFloat { src: self.int(out), signed, dst: self.result(float) },
            29 => Instr::FloatToInt { src: self.read(&[float], out), size: self.r.of(&sizes), signed, dst: self.result(IrTy::I64) },
            30 => {
                let to_f32 = self.r.yes();
                let (from, to) = if to_f32 { (IrTy::F64, IrTy::F32) } else { (IrTy::F32, IrTy::F64) };
                Instr::FloatCast { src: self.read(&[from], out), to_f32, dst: self.result(to) }
            }
            40..=44 => {
                let whole = self.r.of(&[MathOp::MulHighSigned, MathOp::DivWide, MathOp::Swap, MathOp::Bools, MathOp::Mask, MathOp::AndNot, MathOp::AddOver, MathOp::SubOver, MathOp::MulOver, MathOp::MulOverUnsigned, MathOp::Sum, MathOp::Low, MathOp::Carry, MathOp::Borrow]);
                let of = |ty: IrTy| (ty, if ty == IrTy::I64 { [MathOp::Popcnt, MathOp::Clz, MathOp::MulHigh, whole] } else { [MathOp::Fma; 4] });
                let (ty, ops) = match self.r.below(8) {
                    0 => of(IrTy::I64),
                    1 => (float, [MathOp::Bits, MathOp::FromBits, MathOp::Bits, MathOp::FromBits]),
                    2 | 3 => (float, [MathOp::Sqrt, MathOp::Abs, MathOp::Floor, MathOp::Even]),
                    4 => (float, [MathOp::CopySign, MathOp::Min, MathOp::Max, MathOp::Min]),
                    _ => of(float),
                };
                let op = self.r.of(&ops);
                let takes = if op == MathOp::FromBits { IrTy::I64 } else { ty };
                let mut args = [self.read(&[takes], out); 3];
                for a in args.iter_mut().take(op.takes()).skip(1) {
                    *a = self.read(&[takes], out);
                }
                if matches!(op, MathOp::MulHigh | MathOp::MulHighSigned) && self.r.yes() {
                    // With the low half right after it.
                    let high = self.new_value(ty);
                    self.written.push(high);
                    out.push(Instr::Math { dst: high, op, args, ty });
                    return out.push(Instr::BinOp { dst: self.result(ty), op: BinaryOp::Mul, lhs: args[1], rhs: args[0], ty, signed });
                }
                Instr::Math { dst: self.result(op.gives(ty)), op, args, ty }
            }
            31 => Instr::Trunc { src: self.int(out), size: self.r.of(&sizes), signed, dst: self.result(IrTy::I64) },
            32 => {
                let args = self.arguments(out);
                let callee = self.int(out);
                if self.r.below(3) == 0 {
                    // A record that comes back in registers, and all of it taken at once.
                    out.push(Instr::CallIndirect { dst: None, callee, args, ret_ty: None, gives: None });
                    let (mut whole, mut floats) = (0, 0);
                    for n in 0..1 + self.r.below(4) {
                        let ty = if n < 2 { self.r.of(&[IrTy::I64, IrTy::I64, IrTy::F64, IrTy::F32]) } else { IrTy::F64 };
                        let n = if ty == IrTy::I64 { &mut whole } else { &mut floats };
                        *n += 1;
                        let from = *n - 1;
                        out.push(Instr::Taken { dst: self.new_value(ty), from, size: MemSize::B8 });
                    }
                    return;
                }
                let (dst, ret_ty) = self.answer();
                match self.r.below(3) {
                    0 => Instr::Call { dst, fn_id: 0, args, ret_ty },
                    1 => Instr::CallExtern { dst, extern_id: 0, args, ret_ty },
                    _ => Instr::CallIndirect { dst, callee, args, ret_ty, gives: None },
                }
            }
            // A choice by the comparison just before it, the two compared being the two chosen from now
            // and then, or of whole numbers by any value.
            33 | 34 => {
                let (lhs, rhs) = (self.read(&[float], out), self.read(&[float], out));
                let (mut yes, mut no) = (self.read(&[float], out), self.read(&[float], out));
                match self.r.below(4) {
                    0 => (yes, no) = (lhs, rhs),
                    1 => (yes, no) = (rhs, lhs),
                    _ => {}
                }
                let cond = self.new_value(IrTy::I64);
                out.push(Instr::BinOp { dst: cond, op: self.r.of(&compares), lhs, rhs, ty: float, signed: true });
                Instr::Select { dst: self.result(float), cond, yes, no }
            }
            35 | 36 => {
                let (yes, no, any) = (self.int(out), self.int(out), self.int(out));
                let ty = self.r.of(&[IrTy::I64, IrTy::I64, float]);
                let (lhs, rhs) = (self.read(&[ty], out), self.read(&[ty], out));
                let cond = match self.r.below(4) {
                    0 => any,
                    1 => {
                        // Whether two numbers share a bit.
                        let (zero, bits, cond) = (self.new_value(IrTy::I64), self.new_value(IrTy::I64), self.new_value(IrTy::I64));
                        out.push(Instr::ConstInt { dst: zero, val: 0 });
                        out.push(Instr::BinOp { dst: bits, op: BinaryOp::BitAnd, lhs: yes, rhs: any, ty: IrTy::I64, signed });
                        out.push(Instr::BinOp { dst: cond, op: self.r.of(&compares), lhs: bits, rhs: zero, ty: IrTy::I64, signed });
                        cond
                    }
                    _ => {
                        let cond = self.new_value(IrTy::I64);
                        out.push(Instr::BinOp { dst: cond, op: self.r.of(&compares), lhs, rhs, ty, signed });
                        cond
                    }
                };
                if self.r.yes() {
                    let first = self.new_value(IrTy::I64);
                    out.push(Instr::Select { dst: first, cond, yes: no, no: any });
                    self.written.push(first);
                }
                Instr::Select { dst: self.result(IrTy::I64), cond, yes, no }
            }
            // A number read from memory by what it is for, or one written there, its address worked out on
            // the way there.
            38 | 39 => {
                let (base, index) = (self.int(out), self.int(out));
                let mut addr = base;
                if self.r.yes() {
                    let (shifted, sum) = (self.new_value(IrTy::I64), self.new_value(IrTy::I64));
                    out.push(Instr::ShlImm { dst: shifted, src: index, shift: 3 });
                    out.push(Instr::BinOp { dst: sum, op: BinaryOp::Add, lhs: base, rhs: shifted, ty: IrTy::I64, signed });
                    addr = sum;
                }
                if self.r.yes() {
                    let further = self.new_value(IrTy::I64);
                    out.push(Instr::AddImm { dst: further, src: addr, imm: 16 });
                    addr = further;
                }
                let ty = self.r.of(&[IrTy::I64, IrTy::I64, float]);
                let loaded = self.new_value(ty);
                // The other of the two: a value, or a constant or the address of a slot, made where it is used.
                let other = match self.r.below(3) {
                    0 => self.read(&[ty], out),
                    k => {
                        let other = self.new_value(ty);
                        out.push(if ty == IrTy::I64 && k == 1 { Instr::SlotAddr { dst: other, slot: self.r.below(slots) } } else { self.constant(other) });
                        other
                    }
                };
                let size = match ty {
                    IrTy::I64 => MemSize::B8,
                    IrTy::F32 => MemSize::F32,
                    IrTy::F64 => MemSize::F64,
                    IrTy::Wide { .. } => unreachable!("a made-up program has no lanes"),
                };
                if self.r.below(3) == 0 {
                    return out.push(Instr::Store { addr, val: other, size });
                }
                out.push(Instr::Load { dst: loaded, addr, size, signed });
                let (lhs, rhs) = if self.r.yes() { (loaded, other) } else { (other, loaded) };
                let op = self.r.of(&[BinaryOp::Eq, BinaryOp::Lt, BinaryOp::Add, BinaryOp::Sub, BinaryOp::Mul]);
                let answer = if matches!(op, BinaryOp::Eq | BinaryOp::Lt) { IrTy::I64 } else { ty };
                Instr::BinOp { dst: self.result(answer), op, lhs, rhs, ty, signed }
            }
            _ => {
                let (bytes, order) = (self.r.of(&[1, 2, 4, 8]), self.r.of(&[MemOrder::Relaxed, MemOrder::SeqCst]));
                let (op, operands, answers) = match self.r.below(8) {
                    0 => (Intrinsic::AtomicLoad { bytes, signed, order }, 1, true),
                    1 => (Intrinsic::AtomicStore { bytes, order }, 2, false),
                    2 => (Intrinsic::AtomicXchg { bytes, signed, order }, 2, true),
                    3 => (Intrinsic::AtomicCas { bytes, signed, order }, 3, true),
                    4 => (Intrinsic::AtomicFetch { op: self.r.of(&[AtomicRmw::Add, AtomicRmw::Sub, AtomicRmw::Or]), bytes, signed, order }, 2, true),
                    5 => (Intrinsic::AtomicFetch { op: AtomicRmw::Add, bytes, signed, order }, 2, true),
                    6 => (Intrinsic::Cpuid, 3, false),
                    _ => (self.r.of(&[Intrinsic::Xcr0, Intrinsic::Cycles]), 0, true),
                };
                let args = (0..operands).map(|_| self.int(out)).collect();
                Instr::Intrinsic { op, args, dst: answers.then(|| self.result(IrTy::I64)) }
            }
        };
        if let Some(d) = super::emit::instr_def(&made)
            && !self.written.contains(&d)
        {
            self.written.push(d);
        }
        out.push(made);
    }
}

fn made_up(seed: u64) -> IrFn {
    let mut m = Maker { r: Rand(seed), types: Vec::new(), written: Vec::new() };
    let params: Vec<(VReg, IrTy)> = (0..m.r.below(7))
        .map(|_| {
            let ty = m.r.of(&[IrTy::I64, IrTy::I64, IrTy::F64, IrTy::F32]);
            let v = m.new_value(ty);
            m.written.push(v);
            (v, ty)
        })
        .collect();
    let slots = (0..3).map(|id| StackSlot { id, size: 512, align: 8, name: None, local: None }).collect();
    let (count, longest) = (1 + m.r.below(7), m.r.of(&[3, 10, 60]));
    let mut blocks = Vec::new();
    for id in 0..count {
        let mut instrs = Vec::new();
        for _ in 0..m.r.below(longest) {
            m.instruction(3, &mut instrs);
        }
        let to = |m: &mut Maker| m.r.below(count);
        let term = match m.r.below(8) {
            0 | 1 => {
                let v = m.read(&[IrTy::I64, IrTy::F64, IrTy::F32], &mut instrs);
                Terminator::Ret(Some((v, m.types[v])))
            }
            2 if m.r.yes() => {
                let all = [IrTy::I64, IrTy::F64, IrTy::F32];
                let vals: Vec<VReg> = (0..1 + m.r.below(4)).map(|n| m.read(if n < 2 { &all } else { &all[1..] }, &mut instrs)).collect();
                let vals = vals.into_iter().map(|v| (v, m.types[v])).collect();
                instrs.push(Instr::Give { vals });
                Terminator::Ret(None)
            }
            2 => Terminator::Jump(to(&mut m)),
            3 => Terminator::Switch { val: m.int(&mut instrs), lo: 3, targets: (0..5).map(|_| to(&mut m)).collect(), default: to(&mut m) },
            4 => {
                let args = m.arguments(&mut instrs);
                let args = args.into_iter().take(params.len().max(4)).collect();
                let target = if m.r.yes() { TailTarget::Direct(0) } else { TailTarget::Indirect(m.int(&mut instrs)) };
                Terminator::TailCall { target, args }
            }
            // With the comparison next to it, as most are, or a value from anywhere.
            _ => {
                let cond = if m.r.yes() {
                    let (lhs, rhs) = (m.int(&mut instrs), m.int(&mut instrs));
                    let dst = m.new_value(IrTy::I64);
                    instrs.push(Instr::BinOp { dst, op: BinaryOp::Lt, lhs, rhs, ty: IrTy::I64, signed: m.r.yes() });
                    dst
                } else {
                    m.int(&mut instrs)
                };
                Terminator::Branch { cond, then_bb: to(&mut m), else_bb: to(&mut m) }
            }
        };
        blocks.push(BasicBlock { id, instrs, term });
    }
    IrFn { pure_fn: false, ends: false, instead: None, id: 0, name: format!("made_up_{seed}"), params, ret_ty: None, has_sret: false, gives: None, outside: false, slots, scopes: Vec::new(), blocks, vreg_types: m.types }
}

#[test]
fn the_allocator_passes_its_checks_on_functions_made_up_at_random() {
    let (mut framed, mut free) = (0, 0);
    for seed in 0..6000 {
        let f = made_up(seed);
        let program = IrProgram {
            unworked: Default::default(),
            strings: Vec::new(),
            embedded: Default::default(),
            externs: vec![IrExtern { id: 0, dll: "kernel32.dll".to_string(), name: "Sleep".to_string(), own: None }],
            globals: Vec::new(),
            functions: vec![f.clone()],
            entry_fn: None,
            dll_exports: Vec::new(),
            files: Vec::new(),
            module_files: Vec::new(),
            debug_types: Vec::new(),
            trace_stop: None,
            trace_stop_from: None,
            trace_tell: None,
            stops: Vec::new(),
            crashed: None,
            panicked: None,
            show: None,
            dlls: Vec::new(),
            load: None,
            load_for_objects: false,
            whole_stacks: false,
        };
        // Either check stops the compiler, naming the function: `made_up(seed)` makes it again.
        let written = super::codegen_dll(&program);
        // Everything written is read back, so each instruction is one the disassembler knows.
        let listing = super::disassemble_object(&written, 0x1000);
        assert!(!listing.contains(" db 0x"), "{}:\n{listing}", f.name);
        if listing.contains("sub rsp") { framed += 1 } else { free += 1 }
    }
    // Both kinds are among them: values that all fit, and values that do not.
    assert!(framed > 1000 && free > 300, "{framed} with a frame, {free} without");
}
