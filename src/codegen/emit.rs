use crate::ast::{BinaryOp, UnaryOp};
use crate::choices::ways_on;
use crate::builtins::{AtomicRmw, Intrinsic, MemOrder};
use crate::codegen::constants::{Constant, ConstantId, Constants};
use crate::codegen::regalloc::{ARGUMENT_REGS, ARGUMENT_XMMS, Lost, READ_FIRST, RegSet, SCRATCH, SECOND};
use crate::codegen::{processor, regalloc, vex};
use crate::codegen::x86_64::{Asm, Cond, Flags, Mem, OpRm, OrNan, Reg, Xmm};
use crate::ir::*;
use crate::types::{ExternId, FnId, GlobalId, align_up};

#[derive(Debug, Clone)]
pub enum RelocKind {
    CallExtern(ExternId),
    StringAddr(StringId),
    GlobalAddr(GlobalId),
    /// One of `CompiledObject::constants`. The displacement holds what is to be added to it: the
    /// bytes of the instruction that come after it, taken away.
    Constant(ConstantId),
    /// RIP-relative, to the module's `_tls_index`: the loader's number for its TLS block.
    TlsIndex,
    /// Not RIP-relative: a thread-local's offset within the module's TLS template
    /// (`IMAGE_REL_AMD64_SECREL`).
    TlsOffset(GlobalId),
}

#[derive(Debug, Clone)]
pub struct Reloc {
    /// Byte offset in `.text` where the 4-byte RIP-relative displacement lives
    pub offset: usize,
    pub kind: RelocKind,
}

#[derive(Debug, Clone, Default)]
pub struct FnUnwindInfo {
    /// Byte length of the function prologue (up to end of stack allocation)
    pub prolog_size: u8,
    /// True if prologue emits `push rbp; mov rbp, rsp`
    pub uses_rbp: bool,
    /// Callee-saved GPRs pushed after `mov rbp, rsp`: (prolog_end_offset, x64_reg_code)
    pub pushed_regs: Vec<(u8, u8)>,
    /// Stack allocation (`sub rsp, N`): (prolog_end_offset, byte_count)
    pub stack_alloc: Option<(u8, u32)>,
    /// Callee-saved XMM registers stored in the prologue: (prolog_end_offset, register number,
    /// byte offset from RSP after the stack allocation).
    pub saved_xmms: Vec<(u8, u8, u32)>,
}

#[derive(Debug, Clone)]
pub struct FnSymbol {
    pub name: String,
    pub offset: usize,
    pub size: usize,
    pub unwind: FnUnwindInfo,
    /// Jump tables placed after the function's code, inside `size`: where each starts and
    /// how many 4-byte entries it has. Each entry is its target's offset from the table.
    pub jump_tables: Vec<(usize, usize)>,
    /// Where each statement's code starts, from the function's start, with its position in
    /// `CompiledObject::files`; in increasing order of offset. Empty unless positions were
    /// kept (`--debug`).
    pub lines: Vec<LineMark>,
    /// The locals and parameters a debugger can show: each one's offset from RBP. Empty for a
    /// function with no RBP frame, or when positions were not kept.
    pub locals: Vec<LocalSym>,
    /// The scopes `LineMark::scope` tells: for each, the one it is in and which of `locals` it adds.
    pub scopes: Vec<(u32, Option<usize>)>,
    /// The bytes the function's prologue reserves below its saved registers.
    pub frame_size: u32,
}

/// A local or parameter in a function's frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSym {
    pub name: String,
    /// Where it is from RBP, or from RSP in a function that keeps no register for its frame.
    pub offset: i32,
    pub from_rsp: bool,
    /// Which of the function's slots it is.
    pub slot: SlotId,
    /// Its type in `CompiledObject::debug_types`.
    pub ty: usize,
}

/// The start of a statement's code and where the statement is in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineMark {
    pub offset: u32,
    pub file: u32,
    /// 0 for code the compiler made, which has no line.
    pub line: u32,
    pub col: u32,
    /// For inlined code, the file and line of the call it was inlined at (`Instr::Pos`).
    pub called_from: Option<(u32, u32)>,
    /// Which of `FnSymbol::scopes` it is in.
    pub scope: u32,
}

#[derive(Debug, Clone)]
pub struct CompiledObject {
    pub text: Vec<u8>,
    pub relocs: Vec<Reloc>,
    pub fn_symbols: Vec<FnSymbol>,
    pub strings: Vec<Vec<u8>>,
    /// `IrProgram::embedded`.
    pub embedded: crate::quick::HashSet<crate::ir::StringId>,
    pub externs: Vec<IrExtern>,
    /// Those in a DLL the program brings, with the table their addresses are in once it is loaded:
    /// the displacement of a call to one holds its place there.
    pub own_calls: crate::quick::HashMap<ExternId, GlobalId>,
    pub globals: Vec<IrGlobal>,
    /// The constants the code reads from memory.
    pub constants: Constants,
    /// The words of globals that hold a function's address (`IrGlobal::init_fns`): the
    /// global, the word's offset in it, and the function's offset in `text`.
    pub fn_words: Vec<(GlobalId, usize, usize)>,
    pub entry_offset: usize,
    pub dll_exports: Vec<(String, usize)>,
    /// The source files `LineMark::file` names, by number.
    pub files: Vec<String>,
    /// The types `LocalSym::ty` names (`crate::debuginfo`).
    pub debug_types: Vec<crate::debuginfo::DebugType>,
}

impl CompiledObject {
    /// Which of `strings` the code or a global still names.
    pub fn named_strings(&self) -> Vec<bool> {
        let mut named = vec![false; self.strings.len()];
        for r in &self.relocs {
            if let RelocKind::StringAddr(sid) = r.kind {
                named[sid] = true;
            }
        }
        for g in &self.globals {
            for sid in g.init_str.into_iter().chain(g.init_strs.iter().map(|s| s.1)) {
                named[sid] = true;
            }
        }
        named
    }
}

/// Where a VReg's value is found: a callee-saved GPR, a callee-saved XMM, a stack home
/// slot `[rbp + disp]`, or nowhere, because it is cheap to produce again at each use.
#[derive(Debug, Clone, Copy)]
pub(super) enum Loc {
    Reg(Reg),
    Xmm(Xmm),
    Stack(i32),
    /// The address `rbp + disp` of a stack slot. Never stored: a load or store through it
    /// uses `[rbp + disp]` directly, and any other use recomputes it with one `lea`.
    FrameAddr(i32),
    /// A constant that did not get a register. Never stored: loaded where it is used.
    Imm(i64),
    /// A float constant, by its bits. Never in a register for longer than the instruction that
    /// uses it, which reads it from read-only data where it can.
    Float(FloatConst),
    /// A value loaded from memory for the one instruction that uses it, the next: read from
    /// there by that instruction. The load only works out where it is (`Asm::loaded`).
    Loaded,
    /// Kept nowhere: what it is goes to what reads it, which is right after, in the flags, in a
    /// mask, or not at all (`Made::Flags` and those after it say which).
    Passed,
}

/// How a value is had by what uses it, as far as that is known before registers are given out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Made {
    /// Kept: in a register, or failing that in the frame.
    Kept,
    /// A whole number small enough to be written into most instructions. It and a `Large` one may
    /// still be given a register; without one they are made again at each use.
    Small(i32),
    Large,
    /// The address of a slot: made again at each use.
    Address,
    /// A float constant, read from memory at each use. `stored`: a store can write it itself.
    Float { nan: bool, stored: bool },
    /// Read from memory by the next instruction alone, which is the only one to use it.
    Loaded,
    /// The bits two numbers share, which only the comparison with 0 right after asks about: `test`
    /// sets the flags by them and makes no number.
    Tested,
    /// A comparison whose answer is read only by the choices of whole numbers and the branch that
    /// come right after it: the flags have it.
    Flags,
    /// A comparison of floats for the one choice of floats after it: a mask in `SCRATCH`, all ones
    /// where the choice takes its `yes`, or its `no` when `inverted` (which is so where `no` is a
    /// constant, so that it is the operand read from memory).
    Mask { inverted: bool },
    /// The same, where the choice is of the two that are compared: the lesser, or the greater. The
    /// choice does it all.
    Lesser,
    Greater,
}

impl Made {
    /// Whether it is kept in no place, what reads it right after having it some other way.
    fn passed(self) -> bool {
        matches!(self, Made::Tested | Made::Flags | Made::Mask { .. } | Made::Lesser | Made::Greater)
    }

    /// Whether it is never given a register or a place in the frame.
    pub(super) fn never_kept(self) -> bool {
        !matches!(self, Made::Kept | Made::Small(_) | Made::Large)
    }
}

/// How each value of `f` is had.
#[cfg(test)]
pub(super) fn made(f: &IrFn) -> Vec<Made> {
    made_from(f, &find_remat(f))
}

fn made_from(f: &IrFn, remat: &[Option<Remat>]) -> Vec<Made> {
    let mut out: Vec<Made> = remat
        .iter()
        .map(|r| match *r {
            None => Made::Kept,
            Some(Remat::Frame(..)) => Made::Address,
            Some(Remat::Imm(v)) => i32::try_from(v).map_or(Made::Large, Made::Small),
            Some(Remat::Float(c)) => Made::Float { nan: c.is_nan(), stored: c.stored().is_some() },
        })
        .collect();
    let uses = count_uses(f);
    let defs = count_defs(f);
    find_loaded(f, &uses, &defs, &mut out);
    // A condition written in two places, one of them for nothing, keeps its place.
    for bb in &f.blocks {
        for (k, ins) in bb.instrs.iter().enumerate() {
            if let Instr::Math { dst, op, .. } = *ins
                && op.asks()
                && defs[dst] == 1
                && let Some(passed) = passed_on(bb, k, uses[dst], &f.vreg_types, &out)
            {
                out[dst] = passed;
            }
            if let Instr::BinOp { dst, op, lhs, rhs, ty, signed } = *ins
                && cmp_op_to_cond(op, signed).is_some()
                && defs[dst] == 1
                && let Some(passed) = passed_on(bb, k, uses[dst], &f.vreg_types, &out)
            {
                out[dst] = passed;
                // The bits two numbers share, compared with 0.
                let before = bb.instrs[..k].iter().rev().find(|i| !codeless(i, &out));
                if let (Made::Flags, IrTy::I64, Made::Small(0), Some(&Instr::BinOp { dst: bits, op: BinaryOp::BitAnd, lhs: a, rhs: b, .. })) =
                    (passed, ty, out[rhs], before)
                    && bits == lhs
                    && uses[bits] == 1
                    && defs[bits] == 1
                    && ![a, b].iter().any(|&v| out[v] == Made::Loaded || matches!(out[v], Made::Small(n) if n < 0))
                {
                    out[bits] = Made::Tested;
                }
            }
        }
    }
    out
}

/// Whether `ins` is sure to have no code of its own where it stands.
fn codeless(ins: &Instr, made: &[Made]) -> bool {
    match *ins {
        Instr::Pos { .. } | Instr::Lanes { .. } | Instr::Below { .. } => true,
        Instr::ConstFloat { dst, .. } | Instr::SlotAddr { dst, .. } | Instr::AddImm { dst, .. } => made[dst].never_kept(),
        _ => false,
    }
}

/// How the comparison at `k` passes its answer on, read `uses` times, if everything that reads it
/// is right after it.
fn passed_on(bb: &BasicBlock, k: usize, uses: usize, types: &[IrTy], made: &[Made]) -> Option<Made> {
    let (cond, op, lhs, rhs) = match bb.instrs[k] {
        Instr::BinOp { dst, op, lhs, rhs, .. } => (dst, op, lhs, rhs),
        // Of whole numbers alone.
        Instr::Math { dst, op, args, .. } if op.asks() => (dst, BinaryOp::Ne, args[0], args[1]),
        _ => return None,
    };
    let (mut whole, mut floats) = (0, Vec::new());
    // A whole-number constant between is written so as to leave the flags as they are.
    let between = |i: &&Instr| i.is_mark() || matches!(i, Instr::ConstInt { dst, .. } if *dst != cond && types[*dst] == IrTy::I64);
    let mut rest = bb.instrs[k + 1..].iter().filter(|i| !between(i)).peekable();
    while let Some(&&Instr::Select { dst, cond: by, yes, no }) = rest.peek()
        && by == cond
        // One of the two being the answer itself would need it as a number.
        && yes != cond
        && no != cond
    {
        if types[dst].is_float() { floats.push((yes, no)) } else { whole += 1 }
        rest.next();
    }
    let jumps = rest.next().is_none() && matches!(bb.term, Terminator::Branch { cond: by, .. } if by == cond);
    if whole + floats.len() + jumps as usize != uses {
        return None;
    }
    match floats[..] {
        [] => Some(Made::Flags),
        [(yes, no)] if whole == 0 && !jumps => Some(match op {
            BinaryOp::Lt if (yes, no) == (lhs, rhs) => Made::Lesser,
            BinaryOp::Gt if (yes, no) == (lhs, rhs) => Made::Greater,
            BinaryOp::Lt if (yes, no) == (rhs, lhs) => Made::Greater,
            BinaryOp::Gt if (yes, no) == (rhs, lhs) => Made::Lesser,
            _ => Made::Mask { inverted: matches!(made[no], Made::Float { .. }) && !matches!(made[yes], Made::Float { .. }) },
        }),
        _ => unreachable!("a float is chosen by a comparison made for it alone"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatConst {
    F32(u32),
    F64(u64),
}

impl FloatConst {
    /// Its bits as a general register holds them.
    fn bits(self) -> i64 {
        match self {
            FloatConst::F32(b) => b as i64,
            FloatConst::F64(b) => b as i64,
        }
    }

    fn is_nan(self) -> bool {
        match self {
            FloatConst::F32(b) => f32::from_bits(b).is_nan(),
            FloatConst::F64(b) => f64::from_bits(b).is_nan(),
        }
    }

    /// The store that writes it: how many bytes, and the constant in the instruction.
    fn stored(self) -> Option<(u8, i32)> {
        match self {
            FloatConst::F32(b) => Some((4, b as i32)),
            FloatConst::F64(b) => i32::try_from(b as i64).ok().map(|b| (8, b)),
        }
    }

    fn mem(self, asm: &mut Asm) -> Mem {
        Mem::constant(asm.constants.id(match self {
            FloatConst::F32(b) => Constant::f32(b),
            FloatConst::F64(b) => Constant::f64(b),
        }))
    }
}

/// A value that can be produced on demand instead of being kept somewhere.
#[derive(Clone, Copy)]
enum Remat {
    /// `&slot + offset`
    Frame(usize, i64),
    Imm(i64),
    Float(FloatConst),
}

/// Find the vregs that are a stack-slot address or a constant. Each must have
/// exactly one definition, so its value is the same wherever it is used.
fn find_remat(f: &IrFn) -> Vec<Option<Remat>> {
    let n = f.vreg_types.len();
    let defs = count_defs(f);
    let mut out: Vec<Option<Remat>> = vec![None; n];
    loop {
        let mut changed = false;
        for bb in &f.blocks {
            for ins in &bb.instrs {
                match *ins {
                    Instr::SlotAddr { dst, slot } if defs[dst] == 1 && out[dst].is_none() => {
                        out[dst] = Some(Remat::Frame(slot, 0));
                        changed = true;
                    }
                    Instr::AddImm { dst, src, imm } if defs[dst] == 1 && out[dst].is_none() => {
                        // (Farther from its slot than any slot is long, it is a sum like any other: from the
                        // frame's base it might not have 32 bits, BUG 711.)
                        if let Some(Remat::Frame(slot, off)) = out[src]
                            && (off + imm).unsigned_abs() <= crate::driver::MAX_STORAGE as u64 / 2
                        {
                            out[dst] = Some(Remat::Frame(slot, off + imm));
                            changed = true;
                        }
                    }
                    Instr::ConstInt { dst, val }
                        if defs[dst] == 1
                            && out[dst].is_none()
                            && f.vreg_types[dst] == IrTy::I64 =>
                    {
                        out[dst] = Some(Remat::Imm(val));
                        changed = true;
                    }
                    Instr::ConstFloat { dst, val } if defs[dst] == 1 && out[dst].is_none() => {
                        out[dst] = Some(Remat::Float(match f.vreg_types[dst] {
                            IrTy::F32 => FloatConst::F32((val as f32).to_bits()),
                            _ => FloatConst::F64(val.to_bits()),
                        }));
                        changed = true;
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            break;
        }
    }
    out
}

/// Find the values the next instruction alone reads, and can read from memory itself: each is
/// loaded whole, with nothing but values that have no code between the load and the arithmetic or
/// comparison it is for. What its address is made of is then as it was at the load.
fn find_loaded(f: &IrFn, uses: &[usize], defs: &[usize], made: &mut [Made]) {
    for bb in &f.blocks {
        for (k, ins) in bb.instrs.iter().enumerate() {
            // Rows too, by what takes its last operand so.
            if let Instr::WideLoad { dst, bytes: 16 | 32, whole: None, .. } = *ins
                && uses[dst] == 1
                && defs[dst] == 1
            {
                let last = match bb.instrs[k + 1..].iter().find(|i| !codeless(i, made)) {
                    Some(&Instr::WideOp { op, lhs, rhs, ty, .. }) if lhs != rhs && !bytes_multiplied(op, ty) => Some(rhs),
                    Some(&Instr::WideMath { op: MathOp::Pick(_) | MathOp::Join, args: [a, b, _], ty, .. }) if a != b && ty.single().is_some() && ty.ymm() => Some(b),
                    Some(&Instr::WideMath { op: MathOp::Fma, args: [_, b, _], .. }) => Some(b),
                    Some(&Instr::WideMask { op: BinaryOp::Eq | BinaryOp::Ne, lhs, rhs, ty: IrTy::Wide { of, .. }, .. }) if lhs != rhs && !of.is_float() => Some(rhs),
                    _ => None,
                };
                if last == Some(dst) {
                    made[dst] = Made::Loaded;
                }
                continue;
            }
            let Instr::Load { dst, size: size @ (MemSize::F32 | MemSize::F64 | MemSize::B8 | MemSize::B1), signed, .. } = *ins else { continue };
            if uses[dst] != 1 || defs[dst] != 1 {
                continue;
            }
            let next = bb.instrs[k + 1..].iter().find(|i| !codeless(i, made));
            // A float is spread over a row from where it is.
            if let Some(&Instr::Splat { src, ty, .. }) = next {
                if src == dst && ty.single() == Some(size == MemSize::F32) && matches!(size, MemSize::F32 | MemSize::F64) {
                    made[dst] = Made::Loaded;
                }
                continue;
            }
            // A byte is compared where it is, for equality with one that fits or by the branch that
            // asks whether it is 0. The rest of the number it would be read as says nothing more.
            if size == MemSize::B1 {
                let fits = |v: VReg| matches!(made[v], Made::Small(n) if if signed { i8::try_from(n).is_ok() } else { u8::try_from(n).is_ok() });
                let takes = match (next, &bb.term) {
                    (Some(&Instr::BinOp { op: BinaryOp::Eq | BinaryOp::Ne, lhs, rhs, .. }), _) => lhs == dst && fits(rhs),
                    (None, Terminator::Branch { cond, .. }) => *cond == dst,
                    _ => false,
                };
                if takes {
                    made[dst] = Made::Loaded;
                }
                continue;
            }
            let Some(&Instr::BinOp { op, lhs, rhs, ty, .. }) = next else { continue };
            let takes = match op {
                // Either side of a comparison of whole numbers, and of what is the same both ways.
                _ if ty == IrTy::I64 && cmp_op_to_cond(op, true).is_some() => lhs == dst || rhs == dst,
                BinaryOp::Add | BinaryOp::Mul | BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor if ty == IrTy::I64 => {
                    lhs == dst || rhs == dst
                }
                BinaryOp::Sub => rhs == dst,
                _ if ty == IrTy::I64 => false,
                // Of floats, the one the instruction takes last (see where each is written): a
                // constant on the left goes last in its place where the two can change places.
                BinaryOp::Lt | BinaryOp::Le => lhs == dst,
                BinaryOp::Add | BinaryOp::Mul | BinaryOp::Eq | BinaryOp::Ne if matches!(made[lhs], Made::Float { .. }) => false,
                _ => rhs == dst,
            };
            if takes {
                made[dst] = Made::Loaded;
            }
        }
    }
}

/// Block copies and zeroes up to this size are expanded inline; larger ones use a loop.
pub(super) const INLINE_BLOCK_BYTES: usize = 128;

/// The size of a page of stack. Windows commits the stack one page at a time.
const STACK_PAGE: usize = 4096;

/// A program's code. A `windowed` one shows its refusal of a processor, having no console.
pub fn codegen_program(ir: &IrProgram, windowed: bool) -> CompiledObject {
    codegen_with_mode(ir, false, windowed)
}

pub fn codegen_dll(ir: &IrProgram) -> CompiledObject {
    codegen_with_mode(ir, true, false)
}

fn codegen_with_mode(ir: &IrProgram, is_dll: bool, windowed: bool) -> CompiledObject {
    let mut externs = ir.externs.clone();

    let exit_process_id = if !is_dll {
        if let Some(e) = externs
            .iter()
            .find(|e| e.dll.eq_ignore_ascii_case("kernel32.dll") && e.name == "ExitProcess")
        {
            Some(e.id)
        } else {
            let id = externs.len();
            externs.push(IrExtern {
                id,
                dll: "kernel32.dll".to_string(),
                name: "ExitProcess".to_string(),
                own: None,
            });
            Some(id)
        }
    } else {
        None
    };

    let mut asm = Asm::new();
    let mut relocs = Vec::new();
    let mut internal_calls: Vec<(usize, FnId)> = Vec::new();
    let mut strings = ir.strings.clone();
    let mut globals = ir.globals.clone();
    let thread_locals: Vec<bool> = ir.globals.iter().map(|g| g.thread_local).collect();
    // A program reports running out of stack, and a constant written, itself; see `FaultReport`.
    let faults = (!is_dll).then(|| FaultReport::new(&mut externs, &mut strings, &mut globals, ir.crashed));
    // And that the processor cannot run it, before anything else; see `processor`.
    let more = processor::more_than_the_set(ir);
    let refusal = (!is_dll).then(|| processor::Refusal::new(more, windowed, &mut externs, &mut strings));
    let mut refused_disp = None;

    // 1. Entry stub at offset 0: `_start` (EXE) or `DllMain` (DLL)
    let entry_offset = asm.pos();
    let mut handler_disp = None;
    let (entry_sym_name, entry_unwind) = if is_dll {
        // DllMain(hinstDLL, fdwReason, lpvReserved) -> TRUE (1), or FALSE on a processor the
        // library cannot run on: it then does not load (ERROR_DLL_INIT_FAILED).
        processor::ask(&mut asm, more);
        // A constant other than zero keeps the flags `ask` left.
        asm.mov_ri64(Reg::Rax, 1);
        let runs = asm.jcc_rel32(Cond::E);
        asm.mov_ri64(Reg::Rax, 0);
        asm.patch_rel32(runs, asm.pos());
        asm.ret();
        ("DllMain", FnUnwindInfo::default())
    } else {
        // Windows starts entry point with RSP % 16 == 8. Allocate 40 bytes (32 shadow + 8 align).
        asm.sub_ri32(Reg::Rsp, 40);
        let prolog_end = (asm.pos() - entry_offset) as u8;
        processor::ask(&mut asm, more);
        let runs = asm.jcc_rel32(Cond::E);
        asm.mov_rr(Reg::Rcx, Reg::R10);
        refused_disp = Some(asm.call_rel32());
        asm.patch_rel32(runs, asm.pos());
        handler_disp = Some(faults.as_ref().expect("a program reports its faults").install(&mut asm, &mut relocs, &mut internal_calls));
        if let Some(load) = ir.load {
            internal_calls.push((asm.call_rel32(), load));
        }
        let main_id = ir.entry_fn.expect("EXE requires main");
        let main_call_disp = asm.call_rel32();
        internal_calls.push((main_call_disp, main_id));
        // The exit code: `main`'s result, or 0 for a `main` that returns nothing, which
        // leaves in RAX whatever its last call put there.
        if ir.functions.iter().find(|f| f.id == main_id).is_some_and(|f| f.ret_ty.is_some()) {
            asm.mov_rr(Reg::Rcx, Reg::Rax);
        } else {
            asm.xor_rr(Reg::Rcx, Reg::Rcx);
        }
        let exit_disp = asm.call_rip_rel32();
        relocs.push(Reloc {
            offset: exit_disp,
            kind: RelocKind::CallExtern(exit_process_id.unwrap()),
        });
        asm.ret();
        (
            "_start",
            FnUnwindInfo {
                prolog_size: prolog_end,
                uses_rbp: false,
                pushed_regs: Vec::new(),
                stack_alloc: Some((prolog_end, 40)),
                saved_xmms: Vec::new(),
            },
        )
    };

    // 2. Emit each IR function
    let mut fn_offsets = vec![0usize; ir.functions.len()];
    let mut fn_symbols = Vec::with_capacity(ir.functions.len() + 1);
    fn_symbols.push(FnSymbol {
        name: entry_sym_name.to_string(),
        offset: entry_offset,
        size: asm.pos() - entry_offset,
        unwind: entry_unwind,
        jump_tables: Vec::new(),
        lines: Vec::new(),
        locals: Vec::new(),
        scopes: Vec::new(),
        frame_size: 0,
    });

    // Each after those it calls, where it can be: what a call loses is then known.
    let mut lost = Lost::new(ir.functions.len());
    for f in callees_first(ir).into_iter().map(|id| &ir.functions[id]) {
        while !asm.pos().is_multiple_of(16) {
            asm.code.push(0x90);
        }
        let start = asm.pos();
        fn_offsets[f.id] = start;
        let (nr, nc) = (relocs.len(), internal_calls.len());
        asm.begin_function();
        let mut locals = Vec::new();
        let unwind = emit_function(&mut asm, f, &externs, &thread_locals, &mut relocs, &mut internal_calls, &mut locals, &mut lost);
        let frame_size = unwind.stack_alloc.map_or(0, |(_, n)| n);
        for (offset, id) in asm.take_constant_uses() {
            relocs.push(Reloc { offset, kind: RelocKind::Constant(id) });
        }
        tidy_jumps(&mut asm, start, start + unwind.prolog_size as usize, &mut relocs[nr..], &mut internal_calls[nc..]);
        let jump_tables = write_switch_tables(&mut asm);
        let end = asm.pos();
        // Shortening jumps can bring two marks to one place; the later statement is what runs.
        let mut lines: Vec<LineMark> = Vec::new();
        for (at, (file, line, col, called_from, scope)) in std::mem::take(&mut asm.line_marks) {
            let mark = LineMark { offset: (at - start) as u32, file, line, col, called_from, scope };
            match lines.last_mut() {
                Some(last) if last.offset == mark.offset => *last = mark,
                _ => lines.push(mark),
            }
        }
        fn_symbols.push(FnSymbol {
            name: f.name.clone(),
            offset: start,
            size: end - start,
            unwind,
            jump_tables,
            lines,
            scopes: f.scopes.iter().map(|s| (s.up, s.slot.and_then(|slot| locals.binary_search_by_key(&slot, |l: &LocalSym| l.slot).ok()))).collect(),
            locals,
            frame_size,
        });
    }

    // What reports a fault, after the functions so they keep their symbol order.
    if let (Some(report), Some(disp)) = (&faults, handler_disp) {
        while !asm.pos().is_multiple_of(16) {
            asm.code.push(0x90);
        }
        let start = asm.pos();
        asm.patch_rel32(disp, start);
        asm.begin_function();
        let unwind = report.emit_handler(&mut asm, &mut relocs, &mut internal_calls, ir.trace_tell.zip(ir.trace_stop_from));
        fn_symbols.push(FnSymbol {
            name: "strata_fault".to_string(),
            offset: start,
            size: asm.pos() - start,
            unwind,
            jump_tables: Vec::new(),
            lines: Vec::new(),
            locals: Vec::new(),
            scopes: Vec::new(),
            frame_size: 0,
        });
    }

    if let (Some(refusal), Some(disp)) = (&refusal, refused_disp) {
        while !asm.pos().is_multiple_of(16) {
            asm.code.push(0x90);
        }
        let start = asm.pos();
        asm.patch_rel32(disp, start);
        let unwind = refusal.emit(&mut asm, &mut relocs);
        fn_symbols.push(FnSymbol {
            name: "strata_processor_refused".to_string(),
            offset: start,
            size: asm.pos() - start,
            unwind,
            jump_tables: Vec::new(),
            lines: Vec::new(),
            locals: Vec::new(),
            scopes: Vec::new(),
            frame_size: 0,
        });
    }

    // 3. Patch all internal function call / fn-addr REL32 displacements
    for (disp_off, target_fn) in internal_calls {
        asm.patch_rel32(disp_off, fn_offsets[target_fn]);
    }

    let dll_exports = ir
        .dll_exports
        .iter()
        .map(|(name, fid)| (name.clone(), fn_offsets[*fid]))
        .collect();
    let fn_words = globals
        .iter()
        .flat_map(|g| g.init_fns.iter().map(|&(at, fid)| (g.id, at, fn_offsets[fid])))
        .collect();

    CompiledObject {
        text: asm.code,
        relocs,
        fn_symbols,
        strings,
        embedded: ir.embedded.clone(),
        externs,
        own_calls: Default::default(),
        globals,
        constants: asm.constants,
        fn_words,
        entry_offset,
        dll_exports,
        files: ir.files.clone(),
        debug_types: ir.debug_types.clone(),
    }
}

/// What a program needs to say that it ran out of stack before Windows ends it. Without
/// it, a program that runs out of stack disappears with no message at all.
///
/// The entry stub asks Windows to keep some stack back for the handler, records which thread
/// is the main one, and installs the handler first in line for every exception. The handler
/// looks at stack overflow, and at a write to a page of a program's own that is only read, which
/// is where its constants are: it writes one line to standard error and lets Windows go on, so the
/// program still ends with STATUS_STACK_OVERFLOW (0xC00000FD) or STATUS_ACCESS_VIOLATION
/// (0xC0000005) and nothing is resumed. A `--debug` program writes its stack first, and ends with
/// the same.
struct FaultReport {
    set_guarantee: ExternId,
    current_thread: ExternId,
    add_handler: ExternId,
    std_handle: ExternId,
    write_file: ExternId,
    virtual_query: ExternId,
    on_main: (StringId, usize),
    on_thread: (StringId, usize),
    on_constant: (StringId, usize),
    main_thread: GlobalId,
    /// `SetUnhandledExceptionFilter`, and `std.trace`'s `crashed` for it, where the program has it.
    crashed: Option<(ExternId, FnId)>,
}

/// Stack Windows keeps back on each thread for the handler: what dispatching an exception
/// and writing one line take, with room to spare.
const OVERFLOW_GUARANTEE: i32 = 32 * 1024;
const STATUS_STACK_OVERFLOW: i64 = 0xC000_00FD;
const STATUS_ACCESS_VIOLATION: i64 = 0xC000_0005;
const STD_ERROR_HANDLE: i64 = -12;

impl FaultReport {
    fn new(externs: &mut Vec<IrExtern>, strings: &mut Vec<Vec<u8>>, globals: &mut Vec<crate::ir::IrGlobal>, crashed: Option<FnId>) -> Self {
        let mut import = |name: &str| -> ExternId {
            if let Some(e) = externs.iter().find(|e| e.dll.eq_ignore_ascii_case("kernel32.dll") && e.name == name) {
                return e.id;
            }
            let id = externs.len();
            externs.push(IrExtern { id, dll: "kernel32.dll".to_string(), name: name.to_string(), own: None });
            id
        };
        let set_guarantee = import("SetThreadStackGuarantee");
        let current_thread = import("GetCurrentThreadId");
        let add_handler = import("AddVectoredExceptionHandler");
        let std_handle = import("GetStdHandle");
        let write_file = import("WriteFile");
        let virtual_query = import("VirtualQuery");
        let crashed = crashed.map(|f| (import("SetUnhandledExceptionFilter"), f));
        let mut text = |message: &str| -> (StringId, usize) {
            strings.push(message.as_bytes().to_vec());
            (strings.len() - 1, message.len())
        };
        // A call made with `stack.run` has a stack of its own, which neither setting changes.
        let fix = "Limit how deep the calls go, or give the program a larger stack: `stack = \"8MiB\"` in strata.toml, or --stack for one file (inside `stack.run`, a larger size to it)";
        let on_main = text(&format!(
            "\nerror: the program ran out of stack on its main thread (stack overflow): calls went too deep, most likely through recursion. {fix}.\n"
        ));
        let on_thread = text(&format!(
            "\nerror: the program ran out of stack on a thread it started (stack overflow): calls went too deep, most likely through recursion. {fix}, or start the thread with `sync.spawn_with_stack`.\n"
        ));
        let on_constant = text(
            "\nerror: the program wrote to a constant, which cannot change: a literal or a module-level `let`, through its address, a row or a slice of it. Write to a copy of it, in a `var`.\n",
        );
        let main_thread = globals.len();
        globals.push(crate::ir::IrGlobal {
            id: main_thread,
            name: "strata_main_thread".to_string(),
            size: 8,
            init_bytes: vec![0; 8],
            init_str: None,
            init_strs: Vec::new(),
            init_fns: Vec::new(),
            init_self: Vec::new(),
            read_only: false,
            align: 8,
            thread_local: false,
        });
        Self { set_guarantee, current_thread, add_handler, std_handle, write_file, virtual_query, on_main, on_thread, on_constant, main_thread, crashed }
    }

    fn call(&self, asm: &mut Asm, relocs: &mut Vec<Reloc>, id: ExternId) {
        let disp = asm.call_rip_rel32();
        relocs.push(Reloc { offset: disp, kind: RelocKind::CallExtern(id) });
    }

    /// Emit the entry stub's part, inside its 40-byte frame. Returns where the handler's
    /// address goes, to be patched once the handler is placed.
    fn install(&self, asm: &mut Asm, relocs: &mut Vec<Reloc>, internal_calls: &mut Vec<(usize, FnId)>) -> usize {
        if let Some((set_filter, crashed)) = self.crashed {
            internal_calls.push((asm.lea_rip_rel32(Reg::Rcx), crashed));
            self.call(asm, relocs, set_filter);
        }
        // SetThreadStackGuarantee(&size), with the size in the frame's 8 spare bytes.
        asm.store_imm(Mem::at(Reg::Rsp, 32), 4, OVERFLOW_GUARANTEE);
        asm.lea_reg_disp(Reg::Rcx, Reg::Rsp, 32);
        self.call(asm, relocs, self.set_guarantee);
        // strata_main_thread = GetCurrentThreadId()
        self.call(asm, relocs, self.current_thread);
        let g = asm.lea_rip_rel32(Reg::Rcx);
        relocs.push(Reloc { offset: g, kind: RelocKind::GlobalAddr(self.main_thread) });
        asm.store32(Mem::at(Reg::Rcx, 0), Reg::Rax);
        // AddVectoredExceptionHandler(1, handler): first in line.
        asm.mov_ri64(Reg::Rcx, 1);
        let handler = asm.lea_rip_rel32(Reg::Rdx);
        self.call(asm, relocs, self.add_handler);
        handler
    }

    /// The handler, `LONG handler(EXCEPTION_POINTERS*)`, which ends a `--debug` program that wrote to a
    /// constant through `trace`, `std.trace`'s `tell` and `stop_from`. Returns its unwind information.
    fn emit_handler(
        &self,
        asm: &mut Asm,
        relocs: &mut Vec<Reloc>,
        internal_calls: &mut Vec<(usize, FnId)>,
        trace: Option<(FnId, FnId)>,
    ) -> FnUnwindInfo {
        // The frame: 32 bytes for callees, WriteFile's fifth argument, the count it writes, a
        // MEMORY_BASIC_INFORMATION, the exception's record, and the text to write and its length;
        // with the return address it keeps RSP 16-byte aligned.
        const FIFTH: i32 = 32;
        const WRITTEN: i32 = 40;
        const PAGE: i32 = 48;
        const PAGE_BYTES: i32 = 48;
        const RECORD: i32 = PAGE + PAGE_BYTES;
        const TEXT: i32 = RECORD + 8;
        const LENGTH: i32 = TEXT + 8;
        const FRAME: i32 = LENGTH + 8;
        let start = asm.pos();
        asm.sub_ri32(Reg::Rsp, FRAME);
        let prolog = (asm.pos() - start) as u8;
        let message = |asm: &mut Asm, relocs: &mut Vec<Reloc>, (id, len): (StringId, usize)| {
            let d = asm.lea_rip_rel32(Reg::Rax);
            relocs.push(Reloc { offset: d, kind: RelocKind::StringAddr(id) });
            asm.store_imm(Mem::at(Reg::Rsp, LENGTH), 8, len as i32);
        };

        asm.load64(Reg::R11, Mem::at(Reg::Rcx, 0)); // ExceptionRecord
        asm.load32_u(Reg::Rax, Mem::at(Reg::R11, 0)); // ExceptionCode
        asm.mov_ri64(Reg::R10, STATUS_STACK_OVERFLOW);
        asm.cmp_rr(Reg::Rax, Reg::R10);
        let overflow = asm.jcc_rel32(Cond::E);

        // Any other exception but a write to a constant is left alone.
        let mut passed_by = Vec::new();
        asm.mov_ri64(Reg::R10, STATUS_ACCESS_VIOLATION);
        asm.cmp_rr(Reg::Rax, Reg::R10);
        passed_by.push(asm.jcc_rel32(Cond::Ne));
        asm.load64(Reg::Rax, Mem::at(Reg::R11, 32)); // ExceptionInformation[0]: 1 for a write
        asm.cmp_ri32(Reg::Rax, 1);
        passed_by.push(asm.jcc_rel32(Cond::Ne));
        asm.store64(Mem::at(Reg::Rsp, RECORD), Reg::R11);
        // VirtualQuery(ExceptionInformation[1], &page, sizeof(page)): the address written.
        asm.load64(Reg::Rcx, Mem::at(Reg::R11, 40));
        asm.lea_reg_disp(Reg::Rdx, Reg::Rsp, PAGE);
        asm.mov_ri64(Reg::R8, PAGE_BYTES as i64);
        self.call(asm, relocs, self.virtual_query);
        asm.test_rr(Reg::Rax, Reg::Rax);
        passed_by.push(asm.jcc_rel32(Cond::E));
        // Its `Protect`, PAGE_READONLY, and its `Type`, MEM_IMAGE.
        for (field, wanted) in [(36, 0x02), (40, 0x0100_0000)] {
            asm.load32_u(Reg::Rax, Mem::at(Reg::Rsp, PAGE + field));
            asm.cmp_ri32(Reg::Rax, wanted);
            passed_by.push(asm.jcc_rel32(Cond::Ne));
        }
        message(asm, relocs, self.on_constant);
        let constant = asm.jmp_rel32();

        asm.patch_rel32(overflow, asm.pos());
        if trace.is_some() {
            asm.store_imm(Mem::at(Reg::Rsp, RECORD), 8, 0);
        }
        self.call(asm, relocs, self.current_thread);
        let g = asm.lea_rip_rel32(Reg::Rcx);
        relocs.push(Reloc { offset: g, kind: RelocKind::GlobalAddr(self.main_thread) });
        asm.load32_u(Reg::Rcx, Mem::at(Reg::Rcx, 0));
        asm.cmp_rr(Reg::Rax, Reg::Rcx);
        let other_thread = asm.jcc_rel32(Cond::Ne);
        message(asm, relocs, self.on_main);
        let to_write = asm.jmp_rel32();
        asm.patch_rel32(other_thread, asm.pos());
        message(asm, relocs, self.on_thread);

        // WriteFile(GetStdHandle(STD_ERROR_HANDLE), text, len, &written, null)
        asm.patch_rel32(constant, asm.pos());
        asm.patch_rel32(to_write, asm.pos());
        asm.store64(Mem::at(Reg::Rsp, TEXT), Reg::Rax);
        if let Some((tell, stop_from)) = trace {
            // For a constant written, tell(text, len) and stop_from(code, ExceptionAddress), which does not
            // come back. There is too little stack left to do it for running out of stack.
            asm.load64(Reg::Rdx, Mem::at(Reg::Rsp, RECORD));
            asm.test_rr(Reg::Rdx, Reg::Rdx);
            let overflowed = asm.jcc_rel32(Cond::E);
            asm.mov_rr(Reg::Rcx, Reg::Rax);
            asm.load64(Reg::Rdx, Mem::at(Reg::Rsp, LENGTH));
            internal_calls.push((asm.call_rel32(), tell));
            asm.load64(Reg::Rdx, Mem::at(Reg::Rsp, RECORD));
            asm.load64(Reg::Rdx, Mem::at(Reg::Rdx, 16));
            asm.mov_ri64(Reg::Rcx, STATUS_ACCESS_VIOLATION);
            internal_calls.push((asm.call_rel32(), stop_from));
            asm.patch_rel32(overflowed, asm.pos());
        }
        asm.mov_ri64(Reg::Rcx, STD_ERROR_HANDLE);
        self.call(asm, relocs, self.std_handle);
        asm.mov_rr(Reg::Rcx, Reg::Rax);
        asm.load64(Reg::Rdx, Mem::at(Reg::Rsp, TEXT));
        asm.load32_u(Reg::R8, Mem::at(Reg::Rsp, LENGTH));
        asm.lea_reg_disp(Reg::R9, Reg::Rsp, WRITTEN);
        asm.store_imm(Mem::at(Reg::Rsp, FIFTH), 8, 0);
        self.call(asm, relocs, self.write_file);
        for jump in passed_by {
            asm.patch_rel32(jump, asm.pos());
        }
        // EXCEPTION_CONTINUE_SEARCH: Windows goes on and ends the program as it would have.
        asm.xor_rr(Reg::Rax, Reg::Rax);
        asm.add_ri32(Reg::Rsp, FRAME);
        asm.ret();
        FnUnwindInfo {
            prolog_size: prolog,
            uses_rbp: false,
            pushed_regs: Vec::new(),
            stack_alloc: Some((prolog, FRAME as u32)),
            saved_xmms: Vec::new(),
        }
    }
}

/// How many times each value is written. A parameter, written by the caller, counts as two.
fn count_defs(f: &IrFn) -> Vec<usize> {
    let mut defs = vec![0usize; f.vreg_types.len()];
    for &(p, _) in &f.params {
        defs[p] += 2;
    }
    for ins in f.blocks.iter().flat_map(|bb| &bb.instrs) {
        if let Some(d) = instr_def(ins) {
            defs[d] += 1;
        }
    }
    defs
}

/// How many times each value is read.
pub(crate) fn count_uses(f: &IrFn) -> Vec<usize> {
    let mut uses = vec![0usize; f.vreg_types.len()];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            for_each_use(ins, |u| uses[u] += 1);
        }
        for_each_term_use(&bb.term, |u| uses[u] += 1);
    }
    uses
}

pub(crate) fn instr_def(ins: &Instr) -> Option<VReg> {
    match ins {
        Instr::ConstInt { dst, .. }
        | Instr::ConstFloat { dst, .. }
        | Instr::Copy { dst, .. }
        | Instr::StringAddr { dst, .. }
        | Instr::GlobalAddr { dst, .. }
        | Instr::FnAddr { dst, .. }
        | Instr::ExternAddr { dst, .. }
        | Instr::SlotAddr { dst, .. }
        | Instr::Load { dst, .. }
        | Instr::AddImm { dst, .. }
        | Instr::MulImm { dst, .. }
        | Instr::DivImm { dst, .. }
        | Instr::ShlImm { dst, .. }
        | Instr::ShrImm { dst, .. }
        | Instr::BinOp { dst, .. }
        | Instr::UnOp { dst, .. }
        | Instr::Math { dst, .. }
        | Instr::IntToFloat { dst, .. }
        | Instr::FloatToInt { dst, .. }
        | Instr::FloatCast { dst, .. }
        | Instr::Select { dst, .. }
        | Instr::Trunc { dst, .. }
        | Instr::Taken { dst, .. }
        | Instr::WideLoad { dst, .. }
        | Instr::LoadWhere { dst, .. }
        | Instr::WideOp { dst, .. }
        | Instr::WideMath { dst, .. }
        | Instr::Shuffle { dst, .. }
        | Instr::WideSelect { dst, .. }
        | Instr::WideMask { dst, .. }
        | Instr::Splat { dst, .. } => Some(*dst),
        Instr::Call { dst, .. }
        | Instr::CallExtern { dst, .. }
        | Instr::CallIndirect { dst, .. }
        | Instr::Intrinsic { dst, .. } => *dst,
        Instr::Store { .. }
        | Instr::MemCopy { .. }
        | Instr::MemZero { .. }
        | Instr::Pos { .. }
        | Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. }
        | Instr::WideStore { .. }
        | Instr::StoreWhere { .. }
        | Instr::Give { .. } => None,
    }
}

/// Call `f` with each value `ins` reads: for code generation, and for a tool that reads the IR.
pub fn for_each_use(ins: &Instr, mut f: impl FnMut(VReg)) {
    match ins {
        // A note of which values belong together is not a use of them.
        Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } => {}
        Instr::WideLoad { addr, .. } => f(*addr),
        Instr::LoadWhere { addr, mask, .. } => {
            f(*addr);
            f(*mask);
        }
        Instr::StoreWhere { addr, val, mask, .. } => {
            f(*addr);
            f(*val);
            f(*mask);
        }
        Instr::WideStore { addr, val, .. } => {
            f(*addr);
            f(*val);
        }
        Instr::WideOp { lhs, rhs, .. } | Instr::WideMask { lhs, rhs, .. } => {
            f(*lhs);
            f(*rhs);
        }
        Instr::Splat { src, .. } | Instr::Shuffle { src, .. } => f(*src),
        Instr::WideMath { op, args, .. } => args[..op.takes()].iter().for_each(|&a| f(a)),
        Instr::WideSelect { args, .. } => args.iter().for_each(|&a| f(a)),
        Instr::Pos { .. }
        | Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::ExternAddr { .. }
        | Instr::SlotAddr { .. }
        | Instr::Taken { .. } => {}
        Instr::Give { vals } => vals.iter().for_each(|v| f(v.0)),
        Instr::Load { addr, .. } => f(*addr),
        Instr::Store { addr, val, .. } => {
            f(*addr);
            f(*val);
        }
        Instr::MemCopy { dst, src, .. } => {
            f(*dst);
            f(*src);
        }
        Instr::MemZero { dst, .. } => f(*dst),
        Instr::Copy { src, .. }
        | Instr::AddImm { src, .. }
        | Instr::MulImm { src, .. }
        | Instr::DivImm { src, .. }
        | Instr::ShlImm { src, .. }
        | Instr::ShrImm { src, .. }
        | Instr::UnOp { src, .. }
        | Instr::IntToFloat { src, .. }
        | Instr::FloatToInt { src, .. }
        | Instr::FloatCast { src, .. }
        | Instr::Trunc { src, .. } => f(*src),
        Instr::BinOp { lhs, rhs, .. } => {
            f(*lhs);
            f(*rhs);
        }
        Instr::Math { op, args, .. } => args[..op.takes()].iter().for_each(|&a| f(a)),
        Instr::Select { cond, yes, no, .. } => {
            f(*cond);
            f(*yes);
            f(*no);
        }
        Instr::Call { args, .. } | Instr::CallExtern { args, .. } => {
            for &(r, _) in args {
                f(r);
            }
        }
        Instr::CallIndirect { callee, args, .. } => {
            f(*callee);
            for &(r, _) in args {
                f(r);
            }
        }
        Instr::Intrinsic { args, .. } => {
            for &r in args {
                f(r);
            }
        }
    }
}

#[inline]
pub(crate) fn for_each_term_use(term: &Terminator, mut f: impl FnMut(VReg)) {
    match term {
        Terminator::Branch { cond, .. } => f(*cond),
        Terminator::Switch { val, .. } => f(*val),
        Terminator::Ret(Some((r, _))) => f(*r),
        Terminator::TailCall { target, args } => {
            if let TailTarget::Indirect(c) = target {
                f(*c);
            }
            for &(a, _) in args {
                f(a);
            }
        }
        Terminator::Ret(None) | Terminator::Jump(_) | Terminator::None => {}
    }
}

/// The register an instruction produces its result in: the result's own register if it has
/// one, otherwise RAX, from which `finish` stores it.
fn result_reg(loc: Loc) -> Reg {
    if let Loc::Reg(r) = loc { r } else { Reg::Rax }
}

// ------------------------------------------------------------------ division by a constant
//
// A division by a constant is a multiplication by its reciprocal, scaled by 2^64 and rounded
// up so that the high half of the product, shifted, is the exact quotient for every dividend
// (Granlund and Montgomery 1994; Warren, Hacker's Delight, chapter 10). The dividend is in
// R11; RAX and RDX are working space. Each returns the register that holds the answer.

/// The reciprocal of an unsigned `d` (at least 3, not a power of two): the multiplier, the
/// final shift, and whether the multiplier needed a 65th bit, which is then added back in.
pub(crate) fn unsigned_reciprocal(d: u64) -> (u64, u32, bool) {
    let l = 63 - d.leading_zeros();
    let wide = 1u128 << (64 + l);
    let (m, rem) = (wide / d as u128, wide % d as u128);
    if (d as u128) - rem < (1u128 << l) {
        return ((m + 1) as u64, l, false);
    }
    let m = 2 * m + u128::from(2 * rem >= d as u128);
    ((m + 1) as u64, l, true)
}

/// The reciprocal of a signed `d` (|d| at least 3, not a power of two): the multiplier and the
/// final shift. Hacker's Delight figure 10-1, for 64 bits.
pub(crate) fn signed_reciprocal(d: i64) -> (i64, u32) {
    let two63 = 1u128 << 63;
    let ad = d.unsigned_abs() as u128;
    let t = two63 + u128::from(d < 0);
    let anc = t - 1 - t % ad;
    let (mut q1, mut r1) = (two63 / anc, two63 % anc);
    let (mut q2, mut r2) = (two63 / ad, two63 % ad);
    let mut p = 63;
    loop {
        p += 1;
        q1 *= 2;
        r1 *= 2;
        if r1 >= anc {
            q1 += 1;
            r1 -= anc;
        }
        q2 *= 2;
        r2 *= 2;
        if r2 >= ad {
            q2 += 1;
            r2 -= ad;
        }
        let delta = ad - r2;
        if !(q1 < delta || (q1 == delta && r1 == 0)) {
            break;
        }
    }
    let m = (q2 + 1) as u64 as i64;
    (if d < 0 { m.wrapping_neg() } else { m }, p - 64)
}

/// `quotient * d` subtracted from the dividend in R11: the remainder, in R11.
fn remainder_from_quotient(asm: &mut Asm, q: Reg, d: i64) -> Reg {
    if let Ok(small) = i32::try_from(d) {
        asm.imul_rri(q, q, small);
    } else {
        let other = if q == Reg::Rax { Reg::Rdx } else { Reg::Rax };
        asm.mov_ri64(other, d);
        asm.imul_rr(q, other);
    }
    asm.sub_rr(Reg::R11, q);
    Reg::R11
}

fn emit_unsigned_div_imm(asm: &mut Asm, d: u64, rem: bool) -> Reg {
    if d.is_power_of_two() {
        if rem {
            asm.mov_ri64(Reg::Rax, (d - 1) as i64);
            asm.and_rr(Reg::Rax, Reg::R11);
        } else {
            asm.mov_rr(Reg::Rax, Reg::R11);
            let k = d.trailing_zeros() as u8;
            if k != 0 {
                asm.shr_imm8(Reg::Rax, k);
            }
        }
        return Reg::Rax;
    }
    let (m, l, add) = unsigned_reciprocal(d);
    asm.mov_ri64(Reg::Rax, m as i64);
    asm.mul_r(Reg::R11);
    let q = if add {
        // q = (((n - t) >> 1) + t) >> l, which keeps the 65-bit sum from overflowing
        asm.mov_rr(Reg::Rax, Reg::R11);
        asm.sub_rr(Reg::Rax, Reg::Rdx);
        asm.shr_imm8(Reg::Rax, 1);
        asm.add_rr(Reg::Rax, Reg::Rdx);
        asm.shr_imm8(Reg::Rax, l as u8);
        Reg::Rax
    } else {
        asm.shr_imm8(Reg::Rdx, l as u8);
        Reg::Rdx
    };
    if rem { remainder_from_quotient(asm, q, d as i64) } else { q }
}

fn emit_signed_div_imm(asm: &mut Asm, d: i64, rem: bool) -> Reg {
    let ad = d.unsigned_abs();
    if ad.is_power_of_two() {
        // Rounding toward zero: a negative dividend is first raised by |d| - 1.
        let k = ad.trailing_zeros() as u8;
        asm.mov_rr(Reg::Rax, Reg::R11);
        asm.sar_imm8(Reg::Rax, 63);
        asm.shr_imm8(Reg::Rax, 64 - k);
        asm.add_rr(Reg::Rax, Reg::R11);
        if rem {
            asm.mov_ri64(Reg::Rdx, -(ad as i64));
            asm.and_rr(Reg::Rax, Reg::Rdx);
            asm.sub_rr(Reg::R11, Reg::Rax);
            return Reg::R11;
        }
        asm.sar_imm8(Reg::Rax, k);
        if d < 0 {
            asm.neg_r(Reg::Rax);
        }
        return Reg::Rax;
    }
    let (m, s) = signed_reciprocal(d);
    asm.mov_ri64(Reg::Rax, m);
    asm.imul_wide_r(Reg::R11);
    if d > 0 && m < 0 {
        asm.add_rr(Reg::Rdx, Reg::R11);
    } else if d < 0 && m > 0 {
        asm.sub_rr(Reg::Rdx, Reg::R11);
    }
    if s != 0 {
        asm.sar_imm8(Reg::Rdx, s as u8);
    }
    // round toward zero: add one when the quotient came out negative
    asm.mov_rr(Reg::Rax, Reg::Rdx);
    asm.shr_imm8(Reg::Rax, 63);
    asm.add_rr(Reg::Rdx, Reg::Rax);
    if rem { remainder_from_quotient(asm, Reg::Rdx, d) } else { Reg::Rdx }
}

/// Store a result produced in `r` to its place, unless `r` is that place.
fn finish(asm: &mut Asm, loc: Loc, r: Reg) {
    if !matches!(loc, Loc::Reg(_)) {
        write_vreg(asm, loc, r);
    }
}

/// The register holding an operand: its own register, or `scratch` after loading it there.
fn in_reg(asm: &mut Asm, loc: Loc, scratch: Reg) -> Reg {
    match loc {
        Loc::Reg(r) => r,
        other => {
            read_vreg(asm, scratch, other);
            scratch
        }
    }
}

/// The answer of a comparison, 1 or 0, from the flags.
fn write_bool(asm: &mut Asm, flags: Flags, loc: Loc) {
    let t = result_reg(loc);
    let nan = match flags.nan {
        OrNan::Settled => None,
        OrNan::Never => Some((Cond::Np, OpRm::And)),
        OrNan::Always => Some((Cond::P, OpRm::Or)),
    };
    match nan {
        None => asm.set_to(flags.cc, t),
        Some((cc, join)) => {
            asm.set_low(flags.cc, t);
            asm.set_low(cc, Reg::R11);
            asm.op_rr(join, t, Reg::R11);
            asm.low_byte_only(t);
        }
    }
    finish(asm, loc, t);
}

/// Do a comparison and say how the flags have its answer.
fn set_flags(asm: &mut Asm, op: BinaryOp, l: VReg, r: VReg, ty: IrTy, signed: bool, locs: &[Loc], made: &[Made]) -> Flags {
    if ty == IrTy::I64 {
        let cc = cmp_op_to_cond(op, signed).expect("a comparison");
        match made[l] {
            // `test` has set them.
            Made::Tested => {}
            // Nor is it asked again whether what has just been added to is 0.
            _ if matches!(op, BinaryOp::Eq | BinaryOp::Ne) && matches!((locs[l], locs[r]), (Loc::Reg(at), Loc::Imm(0)) if asm.stepped == Some((asm.pos(), at))) => {}
            _ if matches!(locs[l], Loc::Loaded) && asm.loaded_byte => {
                let m = take_loaded(asm);
                let Made::Small(n) = made[r] else { unreachable!("a byte is compared with a small constant") };
                asm.cmp_byte_mi(m, n as u8);
            }
            _ => compare(asm, locs[l], locs[r]),
        }
        return Flags { cc, nan: OrNan::Settled };
    }
    // A NaN operand makes the compare "unordered": ZF = PF = CF = 1. "Above" (CF = 0) is then false,
    // so `<` and `<=` are emitted as `>` and `>=` with the operands swapped. `==` and `!=` ask about
    // parity too, and are the same both ways round: a constant goes last.
    let (first, second) = in_order(op, l, r, locs);
    let a = in_xmm(asm, first, SCRATCH);
    let b = float_operand(asm, second);
    asm.v2(if ty == IrTy::F32 { &vex::VUCOMISS } else { &vex::VUCOMISD }, a, b);
    let (cc, nan) = match op {
        BinaryOp::Lt | BinaryOp::Gt => (Cond::A, OrNan::Settled),
        BinaryOp::Le | BinaryOp::Ge => (Cond::Ae, OrNan::Settled),
        BinaryOp::Eq => (Cond::E, OrNan::Never),
        _ => (Cond::Ne, OrNan::Always),
    };
    Flags { cc, nan }
}

/// The two sides of a comparison of floats in the order the instruction takes them.
fn in_order(op: BinaryOp, l: VReg, r: VReg, locs: &[Loc]) -> (Loc, Loc) {
    let turned = match op {
        BinaryOp::Lt | BinaryOp::Le => true,
        BinaryOp::Eq | BinaryOp::Ne => matches!(locs[l], Loc::Float(_)),
        _ => false,
    };
    if turned { (locs[r], locs[l]) } else { (locs[l], locs[r]) }
}

/// The predicate of `vcmpsd` for `op` with its sides `in_order`, or for its opposite: which holds
/// wherever the other does not, a NaN's place among them.
fn predicate(op: BinaryOp, inverted: bool) -> u8 {
    let holds = match op {
        BinaryOp::Eq => 0x00,
        BinaryOp::Ne => 0x04,
        // "Greater than" and "not greater than, or a NaN".
        BinaryOp::Lt | BinaryOp::Gt => 0x1E,
        _ => 0x1D,
    };
    match (inverted, holds) {
        (false, p) => p,
        (true, 0x00) => 0x04,
        (true, 0x04) => 0x00,
        (true, 0x1E) => 0x1A,
        (true, _) => 0x19,
    }
}

/// Set the flags by two whole numbers. Either may be read from memory by the comparison; what it
/// is compared with is then worked out in RAX, which is in no address.
fn compare(asm: &mut Asm, l: Loc, r: Loc) {
    match (l, r) {
        (Loc::Loaded, Loc::Imm(v)) if i32::try_from(v).is_ok() => {
            let m = take_loaded(asm);
            asm.cmp_mi(m, v as i32);
        }
        (Loc::Loaded, r) => {
            let r = in_reg(asm, r, Reg::Rax);
            let m = take_loaded(asm);
            asm.cmp_mr(m, r);
        }
        (l, Loc::Loaded) => {
            let l = in_reg(asm, l, Reg::Rax);
            let m = take_loaded(asm);
            asm.op_rm(OpRm::Cmp, l, m);
        }
        (l, r) => {
            let l = in_reg(asm, l, Reg::Rax);
            match r {
                // The same flags, and shorter.
                Loc::Imm(0) => asm.test_rr(l, l),
                Loc::Imm(v) if i32::try_from(v).is_ok() => asm.cmp_ri32(l, v as i32),
                r => {
                    let r = in_reg(asm, r, Reg::R11);
                    asm.cmp_rr(l, r);
                }
            }
        }
    }
}

/// `size` bytes as moves of 32 if asked, 16, 8, 4, 2 and 1, the largest first: where each is, and its
/// size.
fn for_each_chunk(size: usize, by_32: bool, mut f: impl FnMut(i32, usize)) {
    let mut at = 0;
    for chunk in [32, 16, 8, 4, 2, 1].into_iter().skip(usize::from(!by_32)) {
        while size - at >= chunk {
            f(at as i32, chunk);
            at += chunk;
        }
    }
}

/// Copy 16 or 32 bytes, `chunk`, through a float register.
fn copy_row(asm: &mut Asm, to: Mem, from: Mem, chunk: usize) {
    asm.vex(&vex::VMOVUPS, chunk == 32, SCRATCH as u8, 0, from.into(), None);
    asm.vex(&vex::VMOVUPS_TO, chunk == 32, SCRATCH as u8, 0, to.into(), None);
}

/// Copy `size` bytes, at most `READ_FIRST`, reading all of them before any is written: the last two of
/// the pieces shorter than sixteen bytes through RAX and R11 (which `from` may be worked through, and
/// which is therefore read into last), the others through registers of floats.
fn copy_held(asm: &mut Asm, to: Mem, from: Mem, size: usize, by_32: bool) {
    enum In {
        General(Reg),
        Float(Xmm),
    }
    let mut pieces = Vec::new();
    for_each_chunk(size, by_32, |at, chunk| pieces.push((at, chunk)));
    let mut floats = regalloc::HOLDS.into_iter();
    let short = pieces.iter().filter(|p| p.1 < 16).count();
    let first_short = pieces.len() - short;
    let held: Vec<(i32, usize, In)> = pieces
        .iter()
        .enumerate()
        .map(|(k, &(at, chunk))| {
            let place = match pieces.len() - k {
                1 if k >= first_short && short > 1 => In::General(Reg::R11),
                1 | 2 if k >= first_short => In::General(Reg::Rax),
                _ => In::Float(floats.next().expect("a register for each piece")),
            };
            (at, chunk, place)
        })
        .collect();
    for (at, chunk, place) in &held {
        match place {
            In::General(r) => asm.load_at(*chunk, *r, from.plus(*at)),
            In::Float(x) => {
                let op = if *chunk >= 16 { &vex::VMOVUPS } else if *chunk == 8 { &vex::VMOVSD } else { &vex::VMOVSS };
                asm.vex(op, *chunk == 32, *x as u8, 0, from.plus(*at).into(), None);
            }
        }
    }
    for (at, chunk, place) in &held {
        match place {
            In::General(r) => asm.store_at(*chunk, to.plus(*at), *r),
            In::Float(x) => {
                let op = if *chunk >= 16 { &vex::VMOVUPS_TO } else if *chunk == 8 { &vex::VMOVSD_TO } else { &vex::VMOVSS_TO };
                asm.vex(op, *chunk == 32, *x as u8, 0, to.plus(*at).into(), None);
            }
        }
    }
}

/// Leave `to` in R10 and `from` in R11, and where `to` begins inside the `size` bytes at `from`, copy
/// them from the back. What is written next is the copy from the front; the jump given is to go past it.
fn copy_backwards(asm: &mut Asm, to: Mem, from: Mem, size: usize, by_32: bool) -> usize {
    asm.lea(Reg::R10, to);
    asm.lea(Reg::R11, from);
    // One less than how far in it begins, so that the same place is not inside.
    asm.mov_rr(Reg::Rax, Reg::R10);
    asm.sub_rr(Reg::Rax, Reg::R11);
    asm.sub_ri32(Reg::Rax, 1);
    match i32::try_from(size - 1) {
        Ok(most) => asm.cmp_ri32(Reg::Rax, most),
        Err(_) => {
            asm.mov_ri64(Reg::Rcx, (size - 1) as i64);
            asm.cmp_rr(Reg::Rax, Reg::Rcx);
        }
    }
    let forward = asm.jcc_rel32(Cond::Ae);
    // What does not fill thirty-two bytes is the end of it, and is moved first, its last piece first.
    let (to, from) = (Mem::at(Reg::R10, 0), Mem::at(Reg::R11, 0));
    asm.mov_ri64(Reg::Rcx, (size - size % 32) as i64);
    asm.add_rr(Reg::R10, Reg::Rcx);
    asm.add_rr(Reg::R11, Reg::Rcx);
    let mut rest = Vec::new();
    for_each_chunk(size % 32, false, |at, chunk| rest.push((at, chunk)));
    for (at, chunk) in rest.into_iter().rev() {
        if chunk == 16 {
            copy_row(asm, to.plus(at), from.plus(at), 16);
        } else {
            asm.load_at(chunk, Reg::Rax, from.plus(at));
            asm.store_at(chunk, to.plus(at), Reg::Rax);
        }
    }
    let loop_top = asm.pos();
    if by_32 {
        copy_row(asm, to.plus(-32), from.plus(-32), 32);
    } else {
        for half in [-16, -32] {
            copy_row(asm, to.plus(half), from.plus(half), 16);
        }
    }
    asm.sub_ri32(Reg::R10, 32);
    asm.sub_ri32(Reg::R11, 32);
    asm.sub_ri32(Reg::Rcx, 32);
    let more = asm.jcc_rel32(Cond::Ne);
    asm.patch_rel32(more, loop_top);
    let done = asm.jmp_rel32();
    let here = asm.pos();
    asm.patch_rel32(forward, here);
    done
}

/// The memory operand an address value names: its register, a frame offset for a stack slot's
/// address, or `scratch` after loading the address there.
fn addr_mem(asm: &mut Asm, loc: Loc, scratch: Reg) -> Mem {
    match loc {
        Loc::Reg(r) => Mem::from(r),
        Loc::FrameAddr(disp) => Mem::at(Reg::Rbp, disp),
        other => {
            read_vreg(asm, scratch, other);
            Mem::from(scratch)
        }
    }
}

fn read_vreg(asm: &mut Asm, dst: Reg, loc: Loc) {
    match loc {
        Loc::Reg(r) => {
            if r != dst {
                asm.mov_rr(dst, r)
            }
        }
        Loc::Xmm(x) => asm.vout(&vex::VMOVQ_OUT, dst, x),
        Loc::Stack(disp) => asm.load_rbp(dst, disp),
        Loc::FrameAddr(disp) => asm.lea_rbp_disp(dst, disp),
        // Neither form touches the flags, so a value can be read between a compare and
        // the jump that uses it.
        Loc::Imm(0) => asm.mov_zero_keep_flags(dst),
        Loc::Imm(val) => asm.mov_ri64(dst, val),
        Loc::Float(c) if c.bits() == 0 => asm.mov_zero_keep_flags(dst),
        Loc::Float(c) => asm.mov_ri64(dst, c.bits()),
        Loc::Loaded => {
            let m = take_loaded(asm);
            asm.load64(dst, m);
        }
        Loc::Passed => unreachable!("what reads it has it some other way"),
    }
}

#[inline]
fn write_vreg(asm: &mut Asm, loc: Loc, src: Reg) {
    match loc {
        Loc::Reg(r) => {
            if r != src {
                asm.mov_rr(r, src)
            }
        }
        Loc::Xmm(x) => asm.v2(&vex::VMOVQ_IN, x, src),
        Loc::Stack(disp) => asm.store_rbp(disp, src),
        _ => unreachable!("write to a value that has no location"),
    }
}

#[inline]
fn read_xmm(asm: &mut Asm, dst: Xmm, loc: Loc) {
    match loc {
        Loc::Xmm(x) => asm.copy_xmm(dst, x),
        Loc::Stack(disp) => asm.v2(&vex::VMOVSD, dst, Mem::frame(disp)),
        Loc::Reg(r) => asm.v2(&vex::VMOVQ_IN, dst, r),
        loc @ (Loc::FrameAddr(_) | Loc::Imm(_)) => {
            read_vreg(asm, Reg::Rax, loc);
            asm.v2(&vex::VMOVQ_IN, dst, Reg::Rax);
        }
        Loc::Float(c) if c.bits() == 0 => asm.zero_xmm(dst),
        Loc::Float(c) => {
            let m = c.mem(asm);
            asm.v2(if matches!(c, FloatConst::F32(_)) { &vex::VMOVSS } else { &vex::VMOVSD }, dst, m);
        }
        Loc::Loaded | Loc::Passed => unreachable!("only the last operand of an instruction is read from memory"),
    }
}

#[inline]
fn write_xmm(asm: &mut Asm, loc: Loc, src: Xmm) {
    match loc {
        Loc::Xmm(x) => asm.copy_xmm(x, src),
        Loc::Stack(disp) => asm.vstore(&vex::VMOVSD_TO, Mem::frame(disp), src),
        Loc::Reg(r) => asm.vout(&vex::VMOVQ_OUT, r, src),
        _ => unreachable!("write to a value that has no location"),
    }
}

/// The register a float is in, or `scratch` with it loaded there.
fn in_xmm(asm: &mut Asm, loc: Loc, scratch: Xmm) -> Xmm {
    match loc {
        Loc::Xmm(x) => x,
        loc => {
            read_xmm(asm, scratch, loc);
            scratch
        }
    }
}

/// A float as an instruction's last operand: its register, or its place in memory. An `f32` is the
/// first four bytes of its place in the frame.
fn float_operand(asm: &mut Asm, loc: Loc) -> vex::Operand {
    match loc {
        Loc::Stack(disp) => Mem::frame(disp).into(),
        Loc::Float(c) => c.mem(asm).into(),
        Loc::Loaded => take_loaded(asm).into(),
        loc => in_xmm(asm, loc, SCRATCH).into(),
    }
}

/// The register a float is worked out in: its own, or `SCRATCH`, from which `write_xmm` stores it.
fn result_xmm(loc: Loc) -> Xmm {
    if let Loc::Xmm(x) = loc { x } else { SCRATCH }
}

/// Every function, each after those it calls but for those that come to call it back.
fn callees_first(ir: &IrProgram) -> Vec<FnId> {
    let calls = |f: &IrFn| -> Vec<FnId> {
        let mut to = Vec::new();
        for b in &f.blocks {
            to.extend(b.instrs.iter().filter_map(|i| if let Instr::Call { fn_id, .. } = i { Some(*fn_id) } else { None }));
            if let Terminator::TailCall { target: TailTarget::Direct(id), .. } = b.term {
                to.push(id);
            }
        }
        to
    };
    let mut order = Vec::with_capacity(ir.functions.len());
    let mut seen = vec![false; ir.functions.len()];
    for start in 0..ir.functions.len() {
        if std::mem::replace(&mut seen[start], true) {
            continue;
        }
        let mut way = vec![(start, calls(&ir.functions[start]).into_iter())];
        while let Some((f, left)) = way.last_mut() {
            match left.next() {
                Some(to) if !std::mem::replace(&mut seen[to], true) => way.push((to, calls(&ir.functions[to]).into_iter())),
                Some(_) => {}
                None => {
                    order.push(*f);
                    way.pop();
                }
            }
        }
    }
    order
}

/// Say what a call of `f` loses, now that its code is written: what that wrote, what the calls in it
/// lost, and what an instruction is said to work in whose bytes are written by hand.
fn say_lost(asm: &mut Asm, f: &IrFn, made: &[Made], lost: &mut Lost) {
    asm.take_wrote();
    let mut all = asm.all_wrote;
    for b in &f.blocks {
        for ins in &b.instrs {
            all |= match ins {
                Instr::Intrinsic { .. } => regalloc::may_write(ins, made, true, lost),
                _ => lost.by(ins),
            };
        }
        match b.term {
            Terminator::TailCall { target: TailTarget::Direct(id), .. } => all |= lost.of(id),
            Terminator::TailCall { target: TailTarget::Extern(_), .. } => all |= regalloc::LOST_IN_A_CALL,
            Terminator::TailCall { .. } => all |= regalloc::LOST_IN_ANY,
            _ => {}
        }
    }
    lost.written(f.id, if f.outside { all & regalloc::LOST_IN_A_CALL } else { all });
}

fn emit_function(
    asm: &mut Asm,
    f: &IrFn,
    externs: &[IrExtern],
    thread_locals: &[bool],
    relocs: &mut Vec<Reloc>,
    internal_calls: &mut Vec<(usize, FnId)>,
    locals: &mut Vec<LocalSym>,
    lost: &mut Lost,
) -> FnUnwindInfo {
    // A slot address is free to recompute, so it never competes for a register. A constant
    // may take one if there is room, which keeps loop bounds in registers; otherwise it is
    // loaded where it is used.
    let remat = find_remat(f);
    let copies_by_32 = |ins: &Instr| matches!(ins, Instr::MemCopy { size: 32.., by_32: true, .. });
    asm.wide_upper = f.vreg_types.iter().any(|t| t.ymm()) || f.blocks.iter().flat_map(|b| &b.instrs).any(copies_by_32);
    // A float constant never has one either: an instruction reads it from memory as fast as
    // from a register, and there are few registers.
    let made = made_from(f, &remat);
    let regalloc::Assignment { conflicts, alone, regs: reg_map, saved_regs, xmms: xmm_map, saved_xmms, held_back } =
        regalloc::assign_registers(f, &made, lost);
    // A conversion from a whole number keeps the upper bits of some register: one nothing writes,
    // so that it waits for nothing.
    asm.never_written = (!saved_xmms.contains(&Xmm::Xmm15)).then_some(Xmm::Xmm15);

    // Callee-saved GPRs occupy [rbp - 8 .. rbp - 8 * saved_regs.len()]
    let saved_bytes = saved_regs.len() * 8;
    let mut cur_off = saved_bytes;

    // Callee-saved XMM6..XMM15 occupy 16-byte slots right after saved GPRs
    let mut xmm_save_disps = Vec::with_capacity(saved_xmms.len());
    for _ in &saved_xmms {
        cur_off = align_up(cur_off + 16, 16);
        xmm_save_disps.push(-(cur_off as i32));
    }

    // A slot nothing takes the address of needs no space: the optimizer leaves the slots of
    // promoted and split values behind.
    let mut slot_used = vec![false; f.slots.len()];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::SlotAddr { slot, .. } = ins {
                slot_used[*slot] = true;
            }
        }
    }
    let mut slot_disps = vec![0i32; f.slots.len()];
    cur_off = share_slots(f, &slot_used, cur_off, &mut slot_disps);
    // The locals still in the frame; one the optimizer moved into registers has no place a
    // debugger can read.
    for (slot, s) in f.slots.iter().enumerate() {
        if let Some((name, ty)) = &s.local
            && slot_used[slot]
        {
            locals.push(LocalSym { name: name.clone(), offset: slot_disps[slot], from_rsp: false, slot, ty: *ty });
        }
    }
    // A value nothing writes or reads needs no home.
    let mut mentioned = vec![false; f.vreg_types.len()];
    for &(p, _) in &f.params {
        mentioned[p] = true;
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def(ins) {
                mentioned[d] = true;
            }
            for_each_use(ins, |u| mentioned[u] = true);
        }
        for_each_term_use(&bb.term, |u| mentioned[u] = true);
    }

    // Values kept on the stack share homes when they never conflict: one home per colour,
    // each value taking the lowest colour none of its conflicts has. Without this a long
    // function's frame grows with every value it has, and can outgrow the stack.
    let n_v = f.vreg_types.len();
    let needs_home = |v: usize| {
        remat[v].is_none() && !made[v].never_kept() && reg_map[v].is_none() && xmm_map[v].is_none() && mentioned[v]
    };
    let mut colour: Vec<Option<usize>> = vec![None; n_v];
    let mut colours = 0usize;
    let mut taken: Vec<bool> = Vec::new();
    for v in 0..n_v {
        if !needs_home(v) || alone[v] {
            continue;
        }
        taken.clear();
        taken.resize(colours + 1, false);
        conflicts.for_each(v, |u| {
            if let Some(c) = colour[u] {
                taken[c] = true;
            }
        });
        let c = taken.iter().position(|&t| !t).unwrap();
        colour[v] = Some(c);
        colours = colours.max(c + 1);
    }
    // A value with no conflicts recorded shares its home with nothing: a colour of its own,
    // after every colour that is shared.
    for v in 0..n_v {
        if needs_home(v) && alone[v] {
            colour[v] = Some(colours);
            colours += 1;
        }
    }
    // A colour that holds lanes has all 32 bytes of a register.
    let mut wide_home = vec![false; colours];
    for (c, ty) in colour.iter().zip(&f.vreg_types) {
        if let Some(c) = *c {
            wide_home[c] |= ty.wide_bytes() > 0;
        }
    }
    let mut home_disp = Vec::with_capacity(colours);
    for &wide in &wide_home {
        let size = if wide { 32 } else { 8 };
        cur_off = align_up(cur_off + size, 8);
        home_disp.push(-(cur_off as i32));
    }

    let mut vreg_locs = Vec::with_capacity(f.vreg_types.len());
    for v in 0..f.vreg_types.len() {
        if let Some(Remat::Frame(slot, off)) = remat[v] {
            vreg_locs.push(Loc::FrameAddr(slot_disps[slot] + off as i32));
        } else if let Some(r) = reg_map[v] {
            vreg_locs.push(Loc::Reg(r));
        } else if let Some(x) = xmm_map[v] {
            vreg_locs.push(Loc::Xmm(x));
        } else if let Some(Remat::Imm(val)) = remat[v] {
            vreg_locs.push(Loc::Imm(val));
        } else if let Some(Remat::Float(c)) = remat[v] {
            vreg_locs.push(Loc::Float(c));
        } else if made[v] == Made::Loaded {
            vreg_locs.push(Loc::Loaded);
        } else if made[v].passed() {
            vreg_locs.push(Loc::Passed);
        } else if !mentioned[v] {
            vreg_locs.push(Loc::Imm(0));
        } else {
            vreg_locs.push(Loc::Stack(home_disp[colour[v].unwrap()]));
        }
    }

    // Refuse to emit code from an assignment that would let one value overwrite another.
    if let Err(problem) = regalloc::check_assignment(f, &vreg_locs, &made, held_back & regalloc::FRAME_REGS != 0, lost) {
        panic!("internal compiler error: register assignment check failed in `{}`: {problem}", f.name);
    }

    let mut max_args = 0usize;
    let mut has_any_call = false;
    for bb in &f.blocks {
        for ins in &bb.instrs {
            match ins {
                Instr::Call { args, .. }
                | Instr::CallExtern { args, .. }
                | Instr::CallIndirect { args, .. } => {
                    has_any_call = true;
                    max_args = max_args.max(args.len());
                }
                _ => {}
            }
        }
    }
    let outgoing_bytes = if has_any_call {
        let stack_arg_bytes = max_args.saturating_sub(4) * 8;
        align_up(32 + stack_arg_bytes, 16)
    } else {
        0
    };
    let mut total_frame = align_up(cur_off + outgoing_bytes, 16);
    let mut sub_rsp_bytes = total_frame - saved_bytes;
    // How often the frame is read or written: a byte more each time where it is found from RSP, against
    // five for keeping RBP for it.
    let in_frame = |v: VReg| matches!(vreg_locs[v], Loc::Stack(_) | Loc::FrameAddr(_)) as usize;
    let mut reached = saved_xmms.len() * 2 + f.params.len().saturating_sub(4);
    for bb in &f.blocks {
        for ins in &bb.instrs {
            for_each_use(ins, |u| reached += in_frame(u));
            reached += instr_def(ins).map_or(0, |d| matches!(vreg_locs[d], Loc::Stack(_)) as usize);
        }
        for_each_term_use(&bb.term, |u| reached += in_frame(u));
    }
    // (Its frame is up to 8 bytes more, in place of the RBP kept, and is less than a page then too, for what
    // touches a page in turn goes by RBP: BUG 906.)
    let from_rsp = reached < 5 && sub_rsp_bytes + 8 < STACK_PAGE;
    // How far above RSP, once the frame is there, RBP is or would be.
    let mut base_up = total_frame as i32;
    if from_rsp {
        // RBP would be where the first register is now saved, and the frame's base is there still.
        if cur_off == saved_bytes {
            total_frame = align_up(saved_bytes.saturating_sub(8) + outgoing_bytes, 16);
        }
        sub_rsp_bytes = total_frame + 8 - saved_bytes;
        base_up = total_frame as i32;
        // Where nothing is called and nothing kept but registers, RSP may stay as they leave it.
        if cur_off == saved_bytes && !has_any_call {
            sub_rsp_bytes = 0;
            base_up = saved_bytes as i32 - 8;
        }
    }

    // A function that calls nothing, saves nothing and keeps nothing on the stack needs no
    // frame at all. Windows needs no unwind codes for it either: it never moves RSP.
    let frameless = !has_any_call
        && cur_off == 0
        && saved_regs.is_empty()
        && saved_xmms.is_empty()
        && f.params.len() <= 4
        && f.blocks.iter().all(|b| match &b.term {
            Terminator::TailCall { args, .. } => args.len() <= 4,
            _ => true,
        });
    let fn_start = asm.pos();
    if frameless {
        // A local is found from RBP, which a function with no frame of its own does not set.
        locals.clear();
        settle_parameters(asm, f, &vreg_locs);
        return emit_body(asm, f, externs, thread_locals, relocs, internal_calls, &slot_disps, vreg_locs, &made, held_back, None, lost);
    }

    // Prologue: push rbp; mov rbp, rsp; push saved_regs...; sub rsp, sub_rsp_bytes; then the
    // callee-saved XMM registers are stored in the frame.
    //
    // The unwind information describes the frame by RSP, which never moves after the
    // prologue: RBP is recorded as a pushed register, not as a frame register. That lets it
    // record the XMM saves too, whose offsets Windows counts upward from the frame base; with
    // RBP as the base they would lie below it. Without them, an exception unwinding through
    // this frame would hand its catcher our XMM6-XMM15 instead of its own.
    let mut unwind_pushed = Vec::with_capacity(saved_regs.len() + 1);
    if from_rsp {
        asm.frame_up = Some(base_up);
        for l in locals.iter_mut() {
            l.offset += base_up;
            l.from_rsp = true;
        }
    } else {
        asm.push(Reg::Rbp);
        unwind_pushed.push(((asm.pos() - fn_start) as u8, Reg::Rbp as u8));
        asm.mov_rr(Reg::Rbp, Reg::Rsp);
    }
    for &r in &saved_regs {
        asm.push(r);
        unwind_pushed.push(((asm.pos() - fn_start) as u8, r as u8));
    }
    let unwind_alloc = if sub_rsp_bytes > 0 {
        if sub_rsp_bytes >= STACK_PAGE {
            // Windows grows the stack when the page just below the part in use is touched.
            // A frame of a page or more must touch its pages in order, top down, before it
            // uses them; an access that skips ahead lands outside the stack and the program
            // is killed. RSP stays put until every page is in place, so the unwind
            // information describes the same steps as before. RAX, R10 and R11 hold
            // nothing on entry: no parameter arrives in them.
            let top = -(saved_bytes as i32); // where RSP is now, measured from RBP
            asm.lea_rbp_disp(Reg::R11, top);
            asm.mov_ri64(Reg::Rax, (sub_rsp_bytes / STACK_PAGE) as i64);
            let next_page = asm.pos();
            asm.sub_ri32(Reg::R11, STACK_PAGE as i32);
            asm.load64(Reg::R10, Reg::R11);
            asm.sub_ri32(Reg::Rax, 1);
            let back = asm.jcc_rel32(Cond::Ne);
            asm.patch_rel32(back, next_page);
            // The last step may be a partial page: touch where RSP itself will be.
            asm.load_rbp(Reg::R10, top - sub_rsp_bytes as i32);
        }
        asm.sub_ri32(Reg::Rsp, sub_rsp_bytes as i32);
        Some(((asm.pos() - fn_start) as u8, sub_rsp_bytes as u32))
    } else {
        None
    };
    let mut unwind_xmms = Vec::with_capacity(saved_xmms.len());
    for (&x, &disp) in saved_xmms.iter().zip(xmm_save_disps.iter()) {
        asm.vstore(&vex::VMOVUPS_TO, Mem::frame(disp), x);
        let from_rsp = (base_up + disp) as u32;
        unwind_xmms.push(((asm.pos() - fn_start) as u8, x as u8, from_rsp));
    }
    let unwind_info = FnUnwindInfo {
        prolog_size: (asm.pos() - fn_start) as u8,
        uses_rbp: false,
        pushed_regs: unwind_pushed,
        stack_alloc: unwind_alloc,
        saved_xmms: unwind_xmms,
    };

    // Store incoming Windows x64 ABI parameters into their allocated locations
    settle_parameters(asm, f, &vreg_locs);
    for (idx, &(vreg, ty)) in f.params.iter().enumerate().skip(4) {
        let from = Mem::frame(48 + ((idx - 4) * 8) as i32);
        match (vreg_locs[vreg], ty) {
            (Loc::Reg(r), _) => asm.load64(r, from),
            (loc, IrTy::I64) => {
                asm.load64(Reg::Rax, from);
                write_vreg(asm, loc, Reg::Rax);
            }
            (loc, _) => {
                let x = result_xmm(loc);
                asm.v2(&vex::VMOVSD, x, from);
                write_xmm(asm, loc, x);
            }
        }
    }
    let frame = Frame { from_rsp, saved_xmms, xmm_save_disps, saved_regs, alloc: sub_rsp_bytes };
    emit_body(asm, f, externs, thread_locals, relocs, internal_calls, &slot_disps, vreg_locs, &made, held_back, Some(&frame), lost);
    unwind_info
}

/// Lay out the used slots so that slots whose lives do not overlap share
/// memory. A slot's life is the range of blocks, in layout order, that mention an address
/// inside it, widened to cover every loop it meets: a value stored in it can only be read
/// back along a path that stays inside that range; and those where a debugger can name it. A slot whose address is stored, passed
/// to a call or returned may be reached from anywhere, so it keeps memory of its own.
/// Returns the frame offset after the slots.
fn share_slots(f: &IrFn, used: &[bool], mut cur_off: usize, disps: &mut [i32]) -> usize {
    let ns = f.slots.len();
    let nv = f.vreg_types.len();
    // Which slot each address value points into; a value that could point into two is
    // treated as letting both escape.
    let mut of: Vec<Option<SlotId>> = vec![None; nv];
    let mut escapes = vec![false; ns];
    loop {
        let mut changed = false;
        for bb in &f.blocks {
            for ins in &bb.instrs {
                let (dst, from) = match *ins {
                    Instr::SlotAddr { dst, slot } => (dst, Some(slot)),
                    Instr::AddImm { dst, src, .. } | Instr::Copy { dst, src } => (dst, of[src]),
                    Instr::BinOp { dst, op: BinaryOp::Add | BinaryOp::Sub, lhs, rhs, ty: IrTy::I64, .. } => {
                        match (of[lhs], of[rhs]) {
                            (Some(a), Some(b)) if a != b => {
                                escapes[a] = true;
                                escapes[b] = true;
                                (dst, Some(a))
                            }
                            (a, b) => (dst, a.or(b)),
                        }
                    }
                    _ => continue,
                };
                if let Some(s) = from {
                    match of[dst] {
                        None => {
                            of[dst] = Some(s);
                            changed = true;
                        }
                        Some(t) if t != s && (!escapes[s] || !escapes[t]) => {
                            escapes[s] = true;
                            escapes[t] = true;
                            changed = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    // Any use of an address other than these may let it get away.
    for bb in &f.blocks {
        for ins in &bb.instrs {
            let mut used = Vec::new();
            for_each_use(ins, |u| used.push(u));
            for u in used {
                let Some(s) = of[u] else { continue };
                let safe = match *ins {
                    Instr::Load { addr, .. } | Instr::WideLoad { addr, .. } | Instr::WideStore { addr, .. } | Instr::LoadWhere { addr, .. } | Instr::StoreWhere { addr, .. } => addr == u,
                    Instr::Store { addr, val, .. } => addr == u && val != u,
                    Instr::MemCopy { .. } | Instr::MemZero { .. } => true,
                    Instr::AddImm { .. } | Instr::Copy { .. } => true,
                    Instr::BinOp { op, .. } => matches!(
                        op,
                        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Eq | BinaryOp::Ne
                            | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
                    ),
                    // Safe if the slot's address is only ever an address the operation
                    // works through, never a value it stores.
                    Instr::Intrinsic { op, ref args, .. } => {
                        args.iter().enumerate().all(|(i, &a)| a != u || op.is_address(i))
                    }
                    _ => false,
                };
                if !safe {
                    escapes[s] = true;
                }
            }
        }
        let mut term_uses = Vec::new();
        for_each_term_use(&bb.term, |u| term_uses.push(u));
        for u in term_uses {
            if let Some(s) = of[u] {
                escapes[s] = true;
            }
        }
    }
    // Lives, in block layout order.
    let nb = f.blocks.len();
    let mut lo = vec![usize::MAX; ns];
    let mut hi = vec![0usize; ns];
    for (i, bb) in f.blocks.iter().enumerate() {
        let mut mention = |v: VReg| {
            if let Some(s) = of[v] {
                lo[s] = lo[s].min(i);
                hi[s] = hi[s].max(i);
            }
        };
        for ins in &bb.instrs {
            if let Some(d) = instr_def(ins) {
                mention(d);
            }
            for_each_use(ins, &mut mention);
        }
        for_each_term_use(&bb.term, &mut mention);
    }
    // One that has a name lives as long as it can be named: a debugger shows it after its last use too.
    if f.scopes.len() > 1 {
        let starts_in = positions_at_block_starts(f);
        let mut lives = vec![(usize::MAX, 0); f.scopes.len()];
        for (i, bb) in f.blocks.iter().enumerate() {
            let marks = bb.instrs.iter().filter_map(|ins| if let Instr::Pos { scope, .. } = *ins { Some(scope) } else { None });
            for s in starts_in[i].map(|p| p.4).into_iter().chain(marks) {
                let (from, to) = &mut lives[s as usize];
                (*from, *to) = ((*from).min(i), (*to).max(i));
            }
        }
        // A scope lives as long as those in it, which come after it.
        for (k, s) in f.scopes.iter().enumerate().skip(1).rev() {
            let (from, to) = lives[k];
            if from == usize::MAX {
                continue;
            }
            let up = &mut lives[s.up as usize];
            *up = (up.0.min(from), up.1.max(to));
            if let Some(slot) = s.slot {
                lo[slot] = lo[slot].min(from);
                hi[slot] = hi[slot].max(to);
            }
        }
    }
    let max_id = f.blocks.iter().map(|b| b.id).max().unwrap_or(0);
    let mut index_of = vec![0usize; max_id + 1];
    for (i, b) in f.blocks.iter().enumerate() {
        index_of[b.id] = i;
    }
    let mut loops: Vec<(usize, usize)> = Vec::new();
    for (i, bb) in f.blocks.iter().enumerate() {
        let targets: Vec<usize> = match &bb.term {
            Terminator::Jump(t) => vec![index_of[*t]],
            Terminator::Branch { then_bb, else_bb, .. } => vec![index_of[*then_bb], index_of[*else_bb]],
            Terminator::Switch { targets, default, .. } => {
                targets.iter().chain([default]).map(|&t| index_of[t]).collect()
            }
            _ => Vec::new(),
        };
        for t in targets {
            if t <= i {
                loops.push((t, i));
            }
        }
    }
    let _ = nb;
    let mut changed = true;
    while changed {
        changed = false;
        for s in 0..ns {
            if lo[s] == usize::MAX {
                continue;
            }
            for &(t, i) in &loops {
                if lo[s] <= i && t <= hi[s] && (t < lo[s] || i > hi[s]) {
                    lo[s] = lo[s].min(t);
                    hi[s] = hi[s].max(i);
                    changed = true;
                }
            }
        }
    }
    // Pieces of memory, each reused by slots one after another.
    struct Piece {
        size: usize,
        align: usize,
        free_after: usize,
        disp: i32,
    }
    let mut pieces: Vec<Piece> = Vec::new();
    let mut order: Vec<usize> = (0..ns).filter(|&s| used[s]).collect();
    order.sort_by_key(|&s| (lo[s], s));
    for s in order {
        let size = f.slots[s].size;
        let align = f.slots[s].align.max(8);
        let shareable = !escapes[s] && lo[s] != usize::MAX;
        let reuse = if shareable {
            pieces.iter_mut().find(|p| p.free_after != usize::MAX && p.free_after < lo[s] && p.size >= size && p.align >= align)
        } else {
            None
        };
        match reuse {
            Some(p) => {
                p.free_after = hi[s];
                disps[s] = p.disp;
            }
            None => {
                cur_off = align_up(cur_off + size, align);
                let disp = -(cur_off as i32);
                disps[s] = disp;
                pieces.push(Piece {
                    size,
                    align,
                    free_after: if shareable { hi[s] } else { usize::MAX },
                    disp,
                });
            }
        }
    }
    cur_off
}

/// What becomes of one jump in `tidy_jumps`.
#[derive(Clone, Copy, PartialEq)]
enum JumpEdit {
    Keep,
    /// Gone: control reaches its target anyway.
    Delete,
    /// A `jmp` to a `ret`, replaced by the `ret`.
    Ret,
}

/// A jump recorded while the function was emitted, at its position before `tidy_jumps`.
struct JumpIns {
    start: usize,
    /// Where its 4-byte displacement is.
    disp: usize,
    /// The condition (low nibble of the opcode) of a conditional jump; `None` for `jmp`.
    cc: Option<u8>,
    target: usize,
    /// Its target as emitted, before jumps to jumps were followed.
    first_target: usize,
    /// In the prologue: left exactly as it is, so the unwind information stays exact.
    fixed: bool,
    edit: JumpEdit,
}

impl JumpIns {
    fn end(&self) -> usize {
        self.disp + 4
    }
}

/// The bytes a processor fetches and keeps decoded together.
const FETCHED: usize = 32;

/// And those it reads from memory together.
const LINE: usize = 64;

/// How many bytes to put before a loop from `lo` to `hi`. Its jumps, each with the comparison it goes
/// by, are `own`, and those that end the turns of loops round it `round`.
///
/// What a processor has decoded is kept 32 bytes at a time, and decoded anew every turn where it is
/// not: on Intel's from 2015 to 2021 the 32 that a jump ends at the end of, or crosses it, are not
/// kept; and a loop in fewer of them is the sooner fetched on any. So the fewest jumps across, its own
/// before the others', then the fewest 32s, then for two of them the two of one line of 64, then one
/// that begins with half of one before it at least (what is fetched first of a turn is the rest of its
/// first 32), then the fewest bytes put. A loop is entered by a jump to its bottom, so they are not run.
///
/// (The line: a loop of 32 bytes that compares and swaps takes 33.4 ms in one and 41.0 across two, at
/// every one of eleven addresses tried.)
///
/// **When you change this, or make the code of a loop longer or shorter**, look at where loops come to
/// be, not at their instructions alone: `strata disasm` gives the addresses, and `tools/measure.py
/// kernels layouts` times each at four places (`placed`). Only loops of up to two 32s are kept in one
/// line; functions begin at any multiple of 16, so that longer ones and what is no loop go where what
/// is before them puts them.
fn pad_before(lo: usize, hi: usize, own: &[(usize, usize)], round: &[(usize, usize)]) -> usize {
    let cost = |pad: &usize| {
        let across = |jumps: &[(usize, usize)]| jumps.iter().filter(|&&(s, e)| (s + pad) / FETCHED != (e + pad) / FETCHED).count();
        let fetched = (hi + pad).div_ceil(FETCHED) - (lo + pad) / FETCHED;
        let two_lines = fetched == 2 && (lo + pad) / LINE != (hi + pad - 1) / LINE;
        (across(own), across(round), fetched, two_lines, (lo + pad) % FETCHED > FETCHED / 2, *pad)
    };
    (0..LINE).min_by_key(cost).expect("there is a 0")
}

/// Say that the code from here is `place`'s. Of several places with no code between them the last wins,
/// and one the code before is of already is not said again.
fn mark_place(asm: &mut Asm, place: PosAt) {
    let at = asm.pos();
    if asm.line_marks.last().is_some_and(|m| m.0 == at) {
        asm.line_marks.pop();
    }
    if asm.line_marks.last().is_none_or(|m| m.1 != place) {
        asm.line_marks.push((at, place));
    }
}

/// Tidy, in place, the jumps of the function emitted from `start`, moving the code after
/// each change back and fixing up every position recorded in it: jump targets, jump-table
/// entries, relocations and calls to other functions. The code holds no other references to
/// positions inside itself. In order:
///
/// - a jump to an unconditional `jmp` goes to that jump's target instead (as do table entries);
/// - `jcc L; jmp M; L:` becomes `jncc M` when nothing else jumps to the `jmp`;
/// - a jump to where control would arrive anyway (the next instruction, or past only
///   jumps deleted here) is deleted;
/// - a `jmp` to a `ret` becomes the `ret`;
/// - a jump whose target lies within a one-byte displacement is shortened (2 bytes instead
///   of 5 for `jmp`, 2 instead of 6 for a conditional jump).
///
/// Jumps inside the prologue are left alone, so the unwind information stays exact. Every
/// change only removes bytes, so targets only come closer, and each jump chosen to be short
/// by its old distance still fits afterwards.
fn tidy_jumps(
    asm: &mut Asm,
    start: usize,
    prolog_end: usize,
    relocs: &mut [Reloc],
    internal_calls: &mut [(usize, FnId)],
) {
    let mut js: Vec<JumpIns> = asm
        .jump_list()
        .into_iter()
        .map(|(disp, target)| {
            let (start, cc) = if asm.code[disp - 1] == 0xE9 {
                (disp - 1, None)
            } else {
                debug_assert!(asm.code[disp - 2] == 0x0F && asm.code[disp - 1] & 0xF0 == 0x80, "not a jump");
                (disp - 2, Some(asm.code[disp - 1] & 0x0F))
            };
            JumpIns { start, disp, cc, target, first_target: target, fixed: disp < prolog_end, edit: JumpEdit::Keep }
        })
        .collect();
    if js.is_empty() {
        asm.loops.clear();
        asm.compared_at.clear();
        return;
    }
    js.sort_unstable_by_key(|j| j.start);

    // Jumps to jumps go to the last one's target. A cycle of jumps stops where it started
    // looking (any jump in a cycle is as good as another).
    let jmp_at: crate::quick::HashMap<usize, usize> =
        js.iter().enumerate().filter(|(_, j)| j.cc.is_none() && !j.fixed).map(|(i, j)| (j.start, i)).collect();
    let thread = |t: usize| -> usize {
        let mut at = t;
        for _ in 0..8 {
            match jmp_at.get(&at) {
                Some(&k) if js[k].target != at => at = js[k].target,
                _ => break,
            }
        }
        at
    };
    let threaded: Vec<usize> = js.iter().map(|j| if j.fixed { j.target } else { thread(j.target) }).collect();
    let mut tables = std::mem::take(&mut asm.switch_tables);
    for t in tables.iter_mut().flat_map(|t| t.targets.iter_mut()) {
        *t = thread(*t);
    }
    for (j, t) in js.iter_mut().zip(threaded) {
        j.target = t;
    }

    // A conditional jump over an unconditional one becomes the opposite condition to its target.
    let targeted: crate::quick::HashSet<usize> =
        js.iter().map(|j| j.target).chain(tables.iter().flat_map(|t| t.targets.iter().copied())).collect();
    for i in 1..js.len() {
        let (a, b) = (&js[i - 1], &js[i]);
        if let Some(cc) = a.cc
            && !a.fixed
            && !b.fixed
            && b.cc.is_none()
            && b.start == a.end()
            && (a.first_target == b.end() || a.target == b.end())
            && !targeted.contains(&b.start)
        {
            let to = b.target;
            js[i - 1].cc = Some(cc ^ 1);
            js[i - 1].target = to;
            js[i - 1].first_target = to;
            js[i].edit = JumpEdit::Delete;
        }
    }

    // A jump whose target follows it, past nothing but deleted jumps, goes, whether its target
    // as emitted or the one found by following jumps; deleting one can make another such a jump.
    loop {
        let deleted: Vec<(usize, usize)> =
            js.iter().filter(|j| j.edit == JumpEdit::Delete).map(|j| (j.start, j.end())).collect();
        let reached_anyway = |from: usize, to: usize| -> bool {
            if to < from {
                return false;
            }
            let mut p = from;
            for &(s, e) in deleted.iter().skip_while(|&&(s, _)| s < from) {
                if s != p || p >= to {
                    break;
                }
                p = e;
            }
            p >= to
        };
        let mut changed = false;
        for j in js.iter_mut() {
            if !j.fixed
                && j.edit == JumpEdit::Keep
                && (reached_anyway(j.end(), j.target) || reached_anyway(j.end(), j.first_target))
            {
                j.edit = JumpEdit::Delete;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // A jump to a `ret` returns there and then.
    for j in js.iter_mut().filter(|j| !j.fixed && j.cc.is_none() && j.edit == JumpEdit::Keep) {
        if asm.code.get(j.target) == Some(&0xC3) {
            j.edit = JumpEdit::Ret;
        }
    }

    // Rewrite the code: each jump's new bytes, and how many bytes are saved up to the end of
    // each old instruction.
    // A jump made short brings others nearer to where they go, so they are looked at until none
    // becomes short.
    let len_of = |j: &JumpIns, short: bool| match j.edit {
        JumpEdit::Delete => 0,
        JumpEdit::Ret => 1,
        JumpEdit::Keep if short => 2,
        JumpEdit::Keep => j.end() - j.start,
    };
    let mut short = vec![false; js.len()];
    let mut long = vec![false; js.len()];
    let mut loops = std::mem::take(&mut asm.loops);
    loops.sort_unstable();
    let compared_at: crate::quick::HashMap<usize, usize> = std::mem::take(&mut asm.compared_at).into_iter().collect();
    // What is put before each loop, by where it is.
    let mut pads: Vec<(usize, usize)>;
    loop {
        // The bytes gone up to the end of each jump.
        let mut gone = Vec::with_capacity(js.len());
        let mut sum = 0;
        for (j, &s) in js.iter().zip(&short) {
            sum += (j.end() - j.start) - len_of(j, s);
            gone.push(sum);
        }
        let now = |p: usize| {
            let k = js.partition_point(|j| j.end() <= p);
            p as i64 - if k == 0 { 0 } else { gone[k - 1] as i64 }
        };
        let mut changed = false;
        for (i, j) in js.iter().enumerate() {
            if !short[i] && !long[i] && !j.fixed && j.edit == JumpEdit::Keep && (-128..=127).contains(&(now(j.target) - now(j.end()))) {
                short[i] = true;
                changed = true;
            }
        }
        if changed {
            continue;
        }
        pads = Vec::new();
        let mut put = 0;
        for (k, &(top, end)) in loops.iter().enumerate() {
            let place = |p: usize| now(p) as usize + put;
            let until = loops.get(k + 1).map_or(usize::MAX, |l| l.0);
            let from = |p: usize| js[js.partition_point(|j| j.start < p)..].iter().filter(|j| j.edit != JumpEdit::Delete);
            let with_test = |j: &JumpIns| (place(compared_at.get(&j.disp).copied().unwrap_or(j.start)), place(j.end()));
            let own: Vec<(usize, usize)> = from(top).take_while(|j| j.start < end).map(with_test).collect();
            // Those that end a turn of a loop round this one, which this one moves as well.
            let round: Vec<(usize, usize)> = from(end).take_while(|j| j.start < until).filter(|j| j.target < top).map(with_test).collect();
            let pad = pad_before(place(top), place(end), &own, &round);
            if pad > 0 {
                pads.push((top, pad));
                put += pad;
            }
        }
        // One that no longer reaches is long from now on.
        let at = |p: usize| now(p) + pads.iter().take_while(|&&(top, _)| top <= p).map(|&(_, n)| n as i64).sum::<i64>();
        for (i, j) in js.iter().enumerate() {
            if short[i] && !(-128..=127).contains(&(at(j.target) - at(j.start) - 2)) {
                long[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        short.fill(false);
    }
    let old = asm.code.split_off(start);
    let mut out: Vec<u8> = Vec::with_capacity(old.len());
    let mut cut: Vec<(usize, usize)> = Vec::with_capacity(js.len());
    let mut saved = 0usize;
    let mut from = 0usize; // index into `old`
    // For each kept jump: its new displacement position and whether that is one byte.
    let mut placed: Vec<Option<(usize, bool)>> = Vec::with_capacity(js.len());
    for (j, &short) in js.iter().zip(&short) {
        let (s, e) = (j.start - start, j.end() - start);
        out.extend_from_slice(&old[from..s]);
        from = e;
        let before = out.len();
        match j.edit {
            JumpEdit::Delete => placed.push(None),
            JumpEdit::Ret => {
                out.push(0xC3);
                placed.push(None);
            }
            JumpEdit::Keep => {
                match (j.cc, short) {
                    (None, true) => out.push(0xEB),
                    (Some(cc), true) => out.push(0x70 | cc),
                    (None, false) => out.push(0xE9),
                    (Some(cc), false) => out.extend_from_slice(&[0x0F, 0x80 | cc]),
                }
                placed.push(Some((start + out.len(), short)));
                out.extend(std::iter::repeat_n(0, if short { 1 } else { 4 }));
            }
        }
        saved += (e - s) - (out.len() - before);
        cut.push((j.end(), saved));
    }
    out.extend_from_slice(&old[from..]);
    let unpadded = |p: usize| -> usize {
        // bytes saved by changed jumps that end at or before `p`
        let k = cut.partition_point(|&(end, _)| end <= p);
        if k == 0 { p } else { p - cut[k - 1].1 }
    };
    let mut done = 0;
    for &(top, pad) in &pads {
        let to = unpadded(top) - start;
        asm.code.extend_from_slice(&out[done..to]);
        asm.nops(pad);
        done = to;
    }
    asm.code.extend_from_slice(&out[done..]);
    for (d, _) in placed.iter_mut().flatten() {
        *d += pads.iter().take_while(|&&(top, _)| unpadded(top) <= *d).map(|&(_, n)| n).sum::<usize>();
    }
    let map = |p: usize| unpadded(p) + pads.iter().take_while(|&&(top, _)| top <= p).map(|&(_, n)| n).sum::<usize>();

    for (j, place) in js.iter().zip(placed) {
        let Some((d, short)) = place else { continue };
        let target = map(j.target);
        if short {
            let rel = target as i64 - (d as i64 + 1);
            assert!((-128..=127).contains(&rel), "shortened jump out of reach");
            asm.code[d] = rel as i8 as u8;
        } else {
            let rel = (target as i64 - (d as i64 + 4)) as i32;
            asm.code[d..d + 4].copy_from_slice(&rel.to_le_bytes());
        }
    }
    for r in relocs.iter_mut() {
        r.offset = map(r.offset);
    }
    for c in internal_calls.iter_mut() {
        c.0 = map(c.0);
    }
    for m in asm.line_marks.iter_mut() {
        m.0 = map(m.0);
    }
    for t in tables.iter_mut() {
        t.lea_disp = map(t.lea_disp);
        for target in t.targets.iter_mut() {
            *target = map(*target);
        }
    }
    asm.switch_tables = tables;
}

/// Write the jump tables of the function just emitted after its code, and point each
/// table's `lea` at it. Returns where each table starts and its number of entries.
fn write_switch_tables(asm: &mut Asm) -> Vec<(usize, usize)> {
    let tables = std::mem::take(&mut asm.switch_tables);
    let mut placed = Vec::with_capacity(tables.len());
    for t in tables {
        while !asm.pos().is_multiple_of(4) {
            asm.code.push(0xCC);
        }
        let base = asm.pos();
        for &target in &t.targets {
            let rel = i32::try_from(target as i64 - base as i64).expect("jump table entry out of reach");
            asm.code.extend_from_slice(&rel.to_le_bytes());
        }
        let rel = (base as i64 - (t.lea_disp as i64 + 4)) as i32;
        asm.code[t.lea_disp..t.lea_disp + 4].copy_from_slice(&rel.to_le_bytes());
        placed.push((base, t.targets.len()));
    }
    placed
}

/// Loads and stores whose address is made by the instruction(s) just before them,
/// and used nowhere else, take the address as `[base + index << scale + disp]`, and the
/// instructions that made it are not emitted.
struct Folded {
    mems: crate::quick::HashMap<(usize, usize), Mem>,
    skip: crate::quick::HashSet<(usize, usize)>,
}

fn fold_addresses(f: &IrFn, uses: &[usize], locs: &[Loc], made: &[Made], framed: bool, lost: &Lost) -> Folded {
    let mut out = Folded { mems: Default::default(), skip: Default::default() };
    let reg = |v: VReg| if let Loc::Reg(r) = locs[v] { Some(r) } else { None };
    // An instruction that emits nothing: a constant or slot address made at each use.
    let codeless = |ins: &Instr| match *ins {
        Instr::Pos { .. } | Instr::Lanes { .. } | Instr::Below { .. } => true,
        Instr::ConstInt { dst, .. } | Instr::ConstFloat { dst, .. } | Instr::SlotAddr { dst, .. } | Instr::AddImm { dst, .. } => {
            matches!(locs[dst], Loc::Imm(_) | Loc::FrameAddr(_) | Loc::Float(_))
        }
        _ => false,
    };
    for (bi, bb) in f.blocks.iter().enumerate() {
        // The instruction before `at` that emits code, if any.
        let before = |at: usize| -> Option<usize> { (0..at).rev().find(|&j| !codeless(&bb.instrs[j])) };
        for k in 1..bb.instrs.len() {
            let addr = match bb.instrs[k] {
                Instr::Load { addr, .. } | Instr::Store { addr, .. } | Instr::WideLoad { addr, .. } | Instr::WideStore { addr, .. } | Instr::LoadWhere { addr, .. } | Instr::StoreWhere { addr, .. } => addr,
                _ => continue,
            };
            let Some(d) = before(k) else { continue };
            if uses[addr] != 1 || out.skip.contains(&(bi, d)) {
                continue;
            }
            // An index made by `i << s` just before the add, used only there.
            let scaled = |v: VReg, at: usize| -> Option<(Reg, u8)> {
                if uses[v] != 1 {
                    return None;
                }
                match bb.instrs[before(at)?] {
                    Instr::ShlImm { dst, src, shift } if dst == v && (1..=3).contains(&shift) => {
                        reg(src).map(|r| (r, shift))
                    }
                    _ => None,
                }
            };
            // A constant added last is part of the address whatever makes the rest of it.
            let (last, d, addr, more) = match bb.instrs[d] {
                Instr::AddImm { dst, src, imm } if dst == addr && uses[src] == 1 && i32::try_from(imm).is_ok() => match before(d) {
                    Some(e) if matches!(bb.instrs[e], Instr::BinOp { dst, op: BinaryOp::Add, ty: IrTy::I64, .. } if dst == src)
                        && !out.skip.contains(&(bi, e)) =>
                    {
                        (Some(d), e, src, imm as i32)
                    }
                    _ => (None, d, addr, 0),
                },
                _ => (None, d, addr, 0),
            };
            let mem = match bb.instrs[d] {
                Instr::AddImm { dst, src, imm } if dst == addr && i32::try_from(imm).is_ok() => {
                    reg(src).map(|b| (Mem::at(b, imm as i32), false))
                }
                Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } if dst == addr && lhs != rhs => {
                    let base = |v: VReg| match locs[v] {
                        Loc::Reg(r) => Some((r, 0)),
                        Loc::FrameAddr(d) => Some((Reg::Rbp, d)),
                        _ => None,
                    };
                    if let (Some((b, d)), Some((i, s))) = (base(lhs), scaled(rhs, d)) {
                        Some((Mem::indexed(b, i, s, d), true))
                    } else if let (Some((b, d)), Some((i, s))) = (base(rhs), scaled(lhs, d)) {
                        Some((Mem::indexed(b, i, s, d), true))
                    } else if let (Some((b, d)), Some(i)) = (base(lhs), reg(rhs)) {
                        Some((Mem::indexed(b, i, 0, d), false))
                    } else if let (Some((b, d)), Some(i)) = (base(rhs), reg(lhs)) {
                        Some((Mem::indexed(b, i, 0, d), false))
                    } else if let (Some(b), Loc::Imm(v)) = (reg(lhs), locs[rhs]) {
                        i32::try_from(v).ok().map(|v| (Mem::at(b, v), false))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            // All of what is there is reached by it, a row's second half among it.
            let reaches = |disp: &i32| disp.checked_add(crate::ir::WIDEST as i32).is_some();
            let mem = mem.and_then(|(m, shifted)| Some((Mem { disp: m.disp.checked_add(more).filter(reaches)?, ..m }, shifted)));
            // What is read by the instruction it is for is read after that has begun, which may by then
            // have written what the address is made of: only the address itself is kept from it. So may
            // a store that has to make its value first (BUG 487).
            let works = match bb.instrs[k] {
                Instr::Load { dst, .. } | Instr::WideLoad { dst, .. } if matches!(locs[dst], Loc::Loaded) => {
                    let then = bb.instrs[k + 1..].iter().find(|i| !codeless(i));
                    then.map_or_else(|| regalloc::end_works_in(&bb.term, made), |i| regalloc::may_write(i, made, framed, lost))
                }
                Instr::Store { val, .. } if !matches!(locs[val], Loc::Reg(_) | Loc::Xmm(_)) => regalloc::may_write(&bb.instrs[k], made, framed, lost),
                _ => 0,
            };
            let mem = mem.filter(|&(m, _)| registers_of(m) & works == 0);
            if let Some((m, with_shift)) = mem {
                out.mems.insert((bi, k), m);
                out.skip.insert((bi, d));
                out.skip.extend(last.map(|l| (bi, l)));
                if with_shift {
                    out.skip.insert((bi, before(d).unwrap()));
                }
            }
        }
    }
    out
}

/// What the teardown needs; `None` for a function with no frame.
struct Frame {
    saved_xmms: Vec<Xmm>,
    xmm_save_disps: Vec<i32>,
    saved_regs: Vec<Reg>,
    /// No register is kept for it.
    from_rsp: bool,
    /// The `sub rsp` of the prologue, undone first by the epilogue.
    alloc: usize,
}

fn teardown(asm: &mut Asm, frame: Option<&Frame>) {
    if let Some(fr) = frame {
        emit_frame_teardown(asm, fr);
    }
}

/// Put the parameters that arrive in registers where the function keeps them.
fn settle_parameters(asm: &mut Asm, f: &IrFn, vreg_locs: &[Loc]) {
    let moves = f.params.iter().take(4).enumerate().map(|(idx, &(v, ty))| (vreg_locs[v], argument(idx, ty), ty)).collect();
    settle(asm, moves);
}

/// Where the value loaded for this instruction is. What the address is made of was last needed at the
/// load as far as the allocator knows, where `fold_addresses` put its parts there, so this
/// instruction must not have written them yet.
fn take_loaded(asm: &mut Asm) -> Mem {
    let m = asm.loaded.take().expect("a value loaded for this instruction");
    still_there(asm, m);
    m
}

/// Stop where this instruction has written what the address `m`, which `fold_addresses` put in it, is
/// made of.
fn still_there(asm: &Asm, m: Mem) {
    let lost = asm.wrote & registers_of(m);
    if lost != 0 {
        panic!("internal compiler error: {} is written before what it is the address of is used", regalloc::named(lost));
    }
}

/// The registers an address is made of.
fn registers_of(m: Mem) -> RegSet {
    regalloc::general(m.base) | m.index.map_or(0, |(i, _)| regalloc::general(i))
}

/// Hold what was just written to what is said of it: a register changed that is not in `may` would
/// be a value lost, with nothing to show for it but a wrong answer.
fn hold_to(asm: &mut Asm, may: RegSet, f: &IrFn, what: &dyn std::fmt::Debug) {
    let more = asm.take_wrote() & !may;
    if more != 0 {
        panic!(
            "internal compiler error: in `{}`, the code for {what:?} writes {}, which it is not said to work in",
            f.name,
            regalloc::named(more)
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_body(
    asm: &mut Asm,
    f: &IrFn,
    externs: &[IrExtern],
    thread_locals: &[bool],
    relocs: &mut Vec<Reloc>,
    internal_calls: &mut Vec<(usize, FnId)>,
    slot_disps: &[i32],
    vreg_locs: Vec<Loc>,
    made: &[Made],
    held_back: RegSet,
    frame: Option<&Frame>,
    lost: &mut Lost,
) -> FnUnwindInfo {
    let slot_disps = slot_disps.to_vec();
    let vreg_use_count = count_uses(f);
    let placement = regalloc::Placement::one_place_per_value(vreg_locs);
    let framed = held_back & regalloc::FRAME_REGS != 0;
    let folded = fold_addresses(f, &vreg_use_count, placement.at(0, 0), made, framed, lost);
    let (order, innermost) = written_order(f);
    let mut began = vec![0usize; innermost.len()];
    // The last block that produces code; a return there falls into the epilogue.
    let last_emitted = order.iter().copied().rfind(|&i| !writes_nothing(&f.blocks[i]));

    // The statement each block starts in, where its own instructions do not say
    // (`positions_at_block_starts`, BUG 355).
    let starts_in = positions_at_block_starts(f);
    // The position the code being written belongs to, as the marks so far say it.
    let mut written_at: Option<PosAt> = None;

    // Emit basic blocks
    let mut bb_offsets = vec![0usize; f.blocks.len()];
    let mut jmp_patches: Vec<(usize, BlockId)> = Vec::new();
    let mut epilogue_patches: Vec<usize> = Vec::new();
    let mut falls_into_epilogue = false;
    let mut switch_terms: Vec<(usize, &Vec<BlockId>)> = Vec::new();

    for (nth, &idx) in order.iter().enumerate() {
        let bb = &f.blocks[idx];
        bb_offsets[bb.id] = asm.pos();
        for (l, began) in innermost.iter().zip(&mut began) {
            if l.0 == nth {
                *began = asm.pos();
            }
        }
        // Where values are found while this block's ending runs.
        let vreg_locs = placement.at(bb.id, bb.instrs.len());
        if writes_nothing(bb) {
            continue;
        }

        // The block's code belongs to the statement it starts in, when that is not the one the
        // marks already say (see `starts_in`).
        if let Some(place) = starts_in[idx]
            && written_at != starts_in[idx]
        {
            mark_place(asm, place);
            written_at = starts_in[idx];
        }

        asm.flags = None;
        // (A block may be come to from elsewhere.)
        asm.stepped = None;
        asm.said = None;
        // The low half of a product, written with its high one.
        let mut written: Option<usize> = None;
        // Where the last instruction written begins.
        let mut compared = asm.pos();
        for (k, ins) in bb.instrs.iter().enumerate() {
            if folded.skip.contains(&(idx, k)) || written == Some(k) {
                continue;
            }
            if let Instr::Pos { file, line, col, called_from, scope } = *ins {
                let place = (file, line, col, called_from, scope);
                mark_place(asm, place);
                written_at = Some(place);
                continue;
            }
            let locs = placement.at(bb.id, k);
            asm.take_wrote();
            if let Instr::Give { .. } = ins {
                let last = bb.instrs[k + 1..].iter().all(Instr::is_mark) && matches!(bb.term, Terminator::Ret(None));
                assert!(last, "internal compiler error: `{}` does more after its answer is in place", f.name);
            }
            if let Instr::Taken { .. } = ins {
                // With the first, all of them: one may go where another came.
                if k > 0 && matches!(bb.instrs[k - 1], Instr::Taken { .. }) {
                    continue;
                }
                let call = bb.instrs[..k].iter().rfind(|i| !i.is_mark());
                assert!(matches!(call, Some(Instr::Call { .. } | Instr::CallIndirect { .. })), "internal compiler error: in `{}`, what a call gave is not taken right after it", f.name);
                let taken = (k..).zip(&bb.instrs[k..]).map_while(|(at, i)| if let Instr::Taken { dst, from, .. } = *i { Some((placement.at(bb.id, at)[dst], dst, from as usize)) } else { None });
                let from = |v: VReg, n: usize| if f.vreg_types[v] == IrTy::I64 { Loc::Reg(crate::given::WHOLE[n]) } else { Loc::Xmm(crate::given::FLOATS[n]) };
                settle(asm, taken.map(|(to, v, n)| (to, from(v, n), f.vreg_types[v])).collect());
                continue;
            }
            let begins = asm.pos();
            // Its register is read by nothing between: what it held was last wanted by these two, which
            // read before either is written. (Of a high half that nothing reads it may be the register
            // too: then the two are worked out apart.)
            let low_half = crate::joined::low_half(&bb.instrs, k);
            asm.low_half = match low_half.map(|(_, v)| locs[v]) {
                Some(Loc::Reg(r)) if !instr_def(ins).is_some_and(|d| matches!(locs[d], Loc::Reg(h) if h == r)) => Some(r),
                _ => None,
            };
            asm.answered = crate::flags::answered(&bb.instrs, k);
            let low = asm.low_half.map_or(0, regalloc::general);
            if low != 0 {
                written = low_half.map(|(at, _)| at);
            }
            emit_instr(
                asm,
                folded.mems.get(&(idx, k)).copied(),
                ins,
                &slot_disps,
                locs,
                made,
                &f.vreg_types,
                externs,
                thread_locals,
                relocs,
                internal_calls,
            );
            let result = match instr_def(ins).map(|d| locs[d]) {
                Some(Loc::Reg(r)) => regalloc::general(r),
                Some(Loc::Xmm(x)) => regalloc::float(x),
                _ => 0,
            };
            hold_to(asm, held_back | result | low | regalloc::may_write(ins, made, framed, lost), f, ins);
            if asm.pos() != begins {
                compared = begins;
            }
        }
        asm.take_wrote();
        let next_bb_id = order.get(nth + 1).map(|&i| f.blocks[i].id);
        match &bb.term {
            // The program has stopped. What the call would return to is still in this function, for what
            // reads the stack.
            Terminator::None => asm.code.push(0xCC),
            Terminator::Jump(target) => {
                // Elide redundant fallthrough jump to the immediately following block!
                if next_bb_id != Some(*target) {
                    let p = asm.jmp_rel32();
                    jmp_patches.push((p, *target));
                }
            }
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                if made[*cond] != Made::Flags {
                    compared = asm.pos();
                }
                let flags = match (made[*cond], vreg_locs[*cond]) {
                    (Made::Flags, _) => asm.flags.take().expect("the comparison just before"),
                    (_, Loc::Loaded) => {
                        let m = take_loaded(asm);
                        asm.cmp_byte_mi(m, 0);
                        Flags { cc: Cond::Ne, nan: OrNan::Settled }
                    }
                    (_, loc) => {
                        let r = in_reg(asm, loc, Reg::Rax);
                        asm.test_rr(r, r);
                        Flags { cc: Cond::Ne, nan: OrNan::Settled }
                    }
                };
                // Where either was a NaN the way is settled first.
                let cc = flags.cc;
                match flags.nan {
                    OrNan::Settled => {}
                    OrNan::Never => jmp_patches.push((asm.jcc_rel32(Cond::P), *else_bb)),
                    OrNan::Always => jmp_patches.push((asm.jcc_rel32(Cond::P), *then_bb)),
                }
                hold_to(asm, held_back | regalloc::end_works_in(&bb.term, made), f, &bb.term);
                asm.compared_at.push((asm.pos() + 2, compared));
                if next_bb_id == Some(*else_bb) {
                    let p_then = asm.jcc_rel32(cc);
                    jmp_patches.push((p_then, *then_bb));
                } else if next_bb_id == Some(*then_bb) {
                    let p_else = asm.jcc_rel32(cc.invert());
                    jmp_patches.push((p_else, *else_bb));
                } else {
                    let p_then = asm.jcc_rel32(cc);
                    jmp_patches.push((p_then, *then_bb));
                    let p_else = asm.jmp_rel32();
                    jmp_patches.push((p_else, *else_bb));
                }
            }
            Terminator::Switch { val, lo, targets, default } => {
                // rax = val - lo; anything at or past the table's end, taken as unsigned,
                // goes to `default`. Each entry holds its target's offset from the table.
                read_vreg(asm, Reg::Rax, vreg_locs[*val]);
                if *lo != 0 {
                    match i32::try_from(*lo) {
                        Ok(l) => asm.sub_ri32(Reg::Rax, l),
                        Err(_) => {
                            asm.mov_ri64(Reg::R11, *lo);
                            asm.sub_rr(Reg::Rax, Reg::R11);
                        }
                    }
                }
                asm.cmp_ri32(Reg::Rax, i32::try_from(targets.len()).expect("jump table too long"));
                let p = asm.jcc_rel32(Cond::Ae);
                jmp_patches.push((p, *default));
                let lea_disp = asm.lea_rip_rel32(Reg::R11);
                asm.load32_s(Reg::Rax, Mem::indexed(Reg::R11, Reg::Rax, 2, 0));
                asm.add_rr(Reg::Rax, Reg::R11);
                asm.jmp_r(Reg::Rax);
                switch_terms.push((lea_disp, targets));
                hold_to(asm, held_back | regalloc::end_works_in(&bb.term, made), f, &bb.term);
            }
            Terminator::Ret(opt_v) => {
                if let Some((vreg, ty)) = opt_v {
                    match ty {
                        IrTy::I64 => read_vreg(asm, Reg::Rax, vreg_locs[*vreg]),
                        IrTy::F32 | IrTy::F64 => read_xmm(asm, Xmm::Xmm0, vreg_locs[*vreg]),
                        IrTy::Wide { .. } => unreachable!("a function gives no lanes"),
                    }
                }
                if Some(idx) != last_emitted {
                    let p = asm.jmp_rel32();
                    epilogue_patches.push(p);
                } else {
                    falls_into_epilogue = true;
                }
            }
            Terminator::TailCall { target, args } => {
                // Arguments past the fourth go into this function's own incoming argument
                // slots ([rbp + 48 + 8k]); `form_tail_calls` guarantees they fit. Incoming
                // parameters were copied out of that area in the prologue, so it is free.
                for (idx, &(vreg, _)) in args.iter().enumerate().skip(4) {
                    store_argument(asm, Mem::frame(48 + ((idx - 4) * 8) as i32), vreg_locs[vreg]);
                }
                let mut to = if let TailTarget::Indirect(callee) = target { callee_reg(asm, vreg_locs[*callee]) } else { Reg::R11 };
                load_register_args(asm, args, vreg_locs, !matches!(target, TailTarget::Direct(_)));
                // A register the teardown restores is gone before the jump through it.
                if regalloc::general(to) & regalloc::LOST_IN_A_CALL == 0 {
                    asm.mov_rr(Reg::R11, to);
                    to = Reg::R11;
                }
                // The teardown only touches callee-saved registers, RSP and RBP, so the
                // argument registers and R11 survive into the callee.
                if asm.wide_upper {
                    asm.vzeroupper();
                }
                teardown(asm, frame);
                match target {
                    TailTarget::Direct(fn_id) => {
                        let off = asm.jmp_rel32();
                        internal_calls.push((off, *fn_id));
                    }
                    TailTarget::Extern(extern_id) => {
                        let off = if externs[*extern_id].dll == "obj" {
                            asm.jmp_rel32()
                        } else {
                            asm.jmp_rip_rel32()
                        };
                        relocs.push(Reloc {
                            offset: off,
                            kind: RelocKind::CallExtern(*extern_id),
                        });
                    }
                    TailTarget::Indirect(_) => asm.jmp_away_r(to),
                }
            }
        }
    }

    for (&(_, over), &from) in innermost.iter().zip(&began) {
        let to = order.get(over).map_or(asm.pos(), |&i| bb_offsets[f.blocks[i].id]);
        asm.loops.push((from, to));
    }

    // Epilogue
    let epilogue_pos = asm.pos();
    for &p in &epilogue_patches {
        asm.patch_rel32(p, epilogue_pos);
    }
    for (p, target_bb) in jmp_patches {
        asm.patch_rel32(p, bb_offsets[target_bb]);
    }
    for (lea_disp, targets) in switch_terms {
        let targets = targets.iter().map(|&t| bb_offsets[t]).collect();
        asm.switch_tables.push(crate::codegen::x86_64::SwitchTable { lea_disp, targets });
    }

    // Nothing reaches the epilogue when every path ends in a tail call or a stop.
    if !epilogue_patches.is_empty() || falls_into_epilogue || last_emitted.is_none() {
        // Nothing is needed of the lanes' upper halves past here, and a call returned to expects them clear:
        // but for a row given back, whose caller takes it and clears them in its turn.
        let given = f.blocks.iter().filter_map(|b| b.instrs.iter().rfind(|i| !i.is_mark()));
        if asm.wide_upper && !given.into_iter().any(|i| matches!(i, Instr::Give { vals } if vals.iter().any(|v| v.1.ymm()))) {
            asm.vzeroupper();
        }
        teardown(asm, frame);
        asm.ret();
    }
    say_lost(asm, f, made, lost);
    FnUnwindInfo::default()
}

/// A block that was emptied, which nothing reaches.
fn writes_nothing(b: &BasicBlock) -> bool {
    b.instrs.is_empty() && matches!(b.term, Terminator::None)
}

/// The order the blocks of a function are written in: theirs, but that a loop which asks at its top
/// whether to go on is written with that at its bottom, after the rest of it. A turn then ends with
/// one jump, taken while there are turns to do, where it would have one at each end. The loop is
/// entered by a jump to the question.
///
/// And each loop with no other in it and no call: where in that order it begins and where it is over.
fn written_order(f: &IrFn) -> (Vec<usize>, Vec<(usize, usize)>) {
    let n = f.blocks.len();
    let mut order: Vec<usize> = (0..n).collect();
    let index_of: crate::quick::HashMap<BlockId, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let next: Vec<Vec<usize>> = f.blocks.iter().map(|b| ways_on(&b.term).iter().map(|t| index_of[t]).collect()).collect();
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, ways) in next.iter().enumerate() {
        for &t in ways {
            before[t].push(i);
        }
    }
    let mut innermost: Vec<Vec<bool>> = Vec::new();
    let mut heads: Vec<usize> = Vec::new();
    let calls = |b: usize| f.blocks[b].instrs.iter().any(|i| matches!(i, Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. }));
    // The innermost first, which begins furthest on.
    for head in (0..n).rev() {
        let mut left: Vec<usize> = before[head].iter().copied().filter(|&p| p >= head).collect();
        if left.is_empty() {
            continue;
        }
        let mut inside = vec![false; n];
        inside[head] = true;
        while let Some(b) = left.pop() {
            if !std::mem::replace(&mut inside[b], true) {
                left.extend(&before[b]);
            }
        }
        if inside[..head].contains(&true) {
            continue;
        }
        if !heads.iter().any(|&h| inside[h]) && !(head..n).any(|b| inside[b] && calls(b)) {
            innermost.push(inside.clone());
        }
        heads.push(head);
        // The head a way out, and nothing comes before the first block.
        if head == 0 || !matches!(f.blocks[head].term, Terminator::Branch { .. }) || next[head].iter().filter(|&&t| inside[t] && t != head).count() != 1 {
            continue;
        }
        // What is written last of it goes back to the head, and nowhere out of it.
        let last = order.iter().rposition(|&b| inside[b]).expect("the head is in it");
        let ends = &next[order[last]];
        if order[last] == head || !ends.contains(&head) || ends.iter().any(|&t| !inside[t]) {
            continue;
        }
        let at = order.iter().position(|&b| b == head).expect("every block is written");
        order[at..=last].rotate_left(1);
    }
    // Only one that is all together.
    let spans = innermost.iter().filter_map(|inside| {
        let from = order.iter().position(|&b| inside[b])?;
        let many = inside.iter().filter(|&&i| i).count();
        order.get(from..from + many)?.iter().all(|&b| inside[b]).then_some((from, from + many))
    });
    let spans = spans.collect();
    (order, spans)
}

/// Restore callee-saved XMM and GPR registers and pop the frame, leaving RSP pointing at the
/// return address. Followed by `ret`, or by `jmp` for a tail call. Both share this exact
/// sequence so the Windows unwinder recognizes either as an epilogue.
fn emit_frame_teardown(
    asm: &mut Asm,
    frame: &Frame,
) {
    for (&x, &disp) in frame.saved_xmms.iter().zip(frame.xmm_save_disps.iter()) {
        asm.v2(&vex::VMOVUPS, x, Mem::frame(disp));
    }
    // RSP is where the prologue left it, so undoing the allocation reaches the pushes. This
    // is the epilogue form Windows recognises: `add rsp, N`, the pops, then `ret` or `jmp`.
    if frame.alloc > 0 {
        asm.add_ri32(Reg::Rsp, frame.alloc as i32);
    }
    for &r in frame.saved_regs.iter().rev() {
        asm.pop(r);
    }
    if !frame.from_rsp {
        asm.pop(Reg::Rbp);
    }
}

/// An operation of the processor's own (`MathOp`), from where its operands are to where its answer is.
fn emit_math(asm: &mut Asm, op: MathOp, [a, b, c]: [Loc; 3], dst: Loc, ty: IrTy) {
    let single = ty == IrTy::F32;
    let sign = |asm: &mut Asm| asm.constants.id(if single { Constant::f32x4(1 << 31) } else { Constant::f64x2(1 << 63) });
    let rest = |asm: &mut Asm| asm.constants.id(if single { Constant::f32x4(!(1 << 31)) } else { Constant::f64x2(!(1 << 63)) });
    match op {
        // Each is one instruction, and those of 0 give 64 as they are.
        MathOp::Popcnt | MathOp::Ctz | MathOp::Clz => {
            let from = in_reg(asm, a, Reg::Rax);
            let t = result_reg(dst);
            match op {
                MathOp::Popcnt => asm.popcnt_rr(t, from),
                MathOp::Ctz => asm.tzcnt_rr(t, from),
                _ => asm.lzcnt_rr(t, from),
            }
            finish(asm, dst, Reg::Rax);
        }
        MathOp::MulHigh => {
            read_vreg(asm, Reg::Rdx, a);
            let by: vex::Operand = match b {
                Loc::Stack(disp) => Mem::frame(disp).into(),
                b => in_reg(asm, b, Reg::R11).into(),
            };
            let low = asm.low_half.take();
            // A high half kept in the frame goes there by way of RDX, or where the low one is to be
            // in that, of RAX, which nothing is kept in then.
            let t = match dst {
                Loc::Reg(r) => r,
                _ if low == Some(Reg::Rdx) => Reg::Rax,
                _ => Reg::Rdx,
            };
            assert!(low != Some(t), "internal compiler error: both halves of a product in {t:?}");
            asm.mulx(t, low.unwrap_or(t), by);
            finish(asm, dst, t);
        }
        MathOp::MulHighSigned => {
            read_vreg(asm, Reg::Rax, a);
            let b = in_reg(asm, b, Reg::R11);
            asm.imul_wide_r(b);
            match (asm.low_half.take(), dst) {
                (Some(Reg::Rdx), Loc::Reg(Reg::Rax)) => asm.xchg_rr(Reg::Rax, Reg::Rdx),
                (Some(Reg::Rdx), dst) => {
                    write_vreg(asm, dst, Reg::Rdx);
                    asm.mov_rr(Reg::Rdx, Reg::Rax);
                }
                (low, dst) => {
                    if let Some(low) = low.filter(|&l| l != Reg::Rax) {
                        asm.mov_rr(low, Reg::Rax);
                    }
                    write_vreg(asm, dst, Reg::Rdx);
                }
            }
        }
        MathOp::DivWide => {
            let by = in_reg(asm, c, Reg::R11);
            read_vreg(asm, Reg::Rdx, a);
            read_vreg(asm, Reg::Rax, b);
            asm.div_r(by);
            write_vreg(asm, dst, Reg::Rax);
        }
        MathOp::Sum => {
            let t = result_reg(dst);
            let (a, b) = if matches!(b, Loc::Reg(r) if r == t) { (b, a) } else { (a, b) };
            read_vreg(asm, t, a);
            let b = in_reg(asm, b, Reg::R11);
            asm.op_rr(OpRm::Add, t, b);
            finish(asm, dst, Reg::Rax);
        }
        MathOp::Low => {
            read_vreg(asm, Reg::Rax, a);
            let b = in_reg(asm, b, Reg::R11);
            asm.mul_r(b);
            write_vreg(asm, dst, Reg::Rax);
        }
        MathOp::Carry | MathOp::Borrow => {
            compare(asm, b, c);
            let t = result_reg(dst);
            read_vreg(asm, t, a);
            asm.carry_into(t, op == MathOp::Borrow);
            finish(asm, dst, Reg::Rax);
        }
        MathOp::AddOver | MathOp::SubOver | MathOp::MulOver | MathOp::MulOverUnsigned => unreachable!("a question is answered by the flags"),
        MathOp::Holds(_) | MathOp::Extend | MathOp::Narrow | MathOp::Aes { .. } | MathOp::AesKey | MathOp::NoCarry(_) | MathOp::High | MathOp::HighRound | MathOp::Near(_) | MathOp::Average | MathOp::Pairs | MathOp::Apart | MathOp::Weave(_) | MathOp::Single | MathOp::Pack | MathOp::Past(_) | MathOp::Where(_) | MathOp::Keep(_) | MathOp::LowHalves(_) | MathOp::Flip | MathOp::Turned | MathOp::Up | MathOp::Down | MathOp::UpBy(_) | MathOp::DownBy(_)
        | MathOp::Whole | MathOp::Pick(_) | MathOp::Sides(_) | MathOp::Word | MathOp::Join | MathOp::Spread(..) | MathOp::Widen | MathOp::Negate | MathOp::Item(_) | MathOp::Put(_) | MathOp::Half(_) => unreachable!("a row's, worked by `WideMath`"),
        MathOp::AndNot => {
            let t = result_reg(dst);
            let a = in_reg(asm, a, Reg::Rax);
            let b: vex::Operand = match b {
                Loc::Stack(disp) => Mem::frame(disp).into(),
                b => in_reg(asm, b, Reg::R11).into(),
            };
            asm.andn(t, a, b);
            finish(asm, dst, Reg::Rax);
        }
        MathOp::Bools | MathOp::Mask => {
            let from = in_reg(asm, a, Reg::R11);
            asm.mov_ri64(Reg::Rax, 0x0101_0101_0101_0101);
            let t = result_reg(dst);
            asm.vex(if op == MathOp::Bools { &vex::PDEP } else { &vex::PEXT }, false, t as u8, from as u8, Reg::Rax.into(), None);
            finish(asm, dst, Reg::Rax);
        }
        MathOp::Swap => {
            let t = result_reg(dst);
            read_vreg(asm, t, a);
            asm.bswap_r(t);
            finish(asm, dst, Reg::Rax);
        }
        MathOp::Bits => {
            let t = result_reg(dst);
            match a {
                Loc::Stack(disp) if single => asm.load32_u(t, Mem::frame(disp)),
                Loc::Stack(disp) => asm.load64(t, Mem::frame(disp)),
                a => {
                    let x = in_xmm(asm, a, SCRATCH);
                    asm.vout(if single { &vex::VMOVD_OUT } else { &vex::VMOVQ_OUT }, t, x);
                }
            }
            finish(asm, dst, Reg::Rax);
        }
        MathOp::FromBits => {
            let t = result_xmm(dst);
            match a {
                Loc::Stack(disp) => asm.v2(if single { &vex::VMOVSS } else { &vex::VMOVSD }, t, Mem::frame(disp)),
                a => {
                    let r = in_reg(asm, a, Reg::Rax);
                    asm.v2(if single { &vex::VMOVD_IN } else { &vex::VMOVQ_IN }, t, r);
                }
            }
            write_xmm(asm, dst, t);
        }
        MathOp::Sqrt => {
            let t = result_xmm(dst);
            let x = in_xmm(asm, a, t);
            asm.v3(if single { &vex::VSQRTSS } else { &vex::VSQRTSD }, t, x, x);
            write_xmm(asm, dst, t);
        }
        MathOp::Abs => {
            let t = result_xmm(dst);
            let x = in_xmm(asm, a, t);
            let rest = rest(asm);
            asm.v3(&vex::VANDPS, t, x, Mem::constant(rest));
            write_xmm(asm, dst, t);
        }
        MathOp::Floor | MathOp::Ceil | MathOp::Trunc | MathOp::Even => {
            let how = match op {
                MathOp::Floor => vex::round::DOWN,
                MathOp::Ceil => vex::round::UP,
                MathOp::Trunc => vex::round::ZERO,
                _ => vex::round::EVEN,
            };
            let t = result_xmm(dst);
            let x = in_xmm(asm, a, t);
            asm.vex(if single { &vex::VROUNDSS } else { &vex::VROUNDSD }, false, t as u8, x as u8, x.into(), Some(how));
            write_xmm(asm, dst, t);
        }
        MathOp::CopySign => {
            // The sign first, in a register of its own: the result's may be the one it comes from.
            let from = in_xmm(asm, b, SCRATCH);
            let (sign, rest) = (sign(asm), rest(asm));
            asm.v3(&vex::VANDPS, SCRATCH, from, Mem::constant(sign));
            // Of a constant the rest is one as well.
            if let Loc::Float(k) = a {
                let t = result_xmm(dst);
                let k = match k {
                    FloatConst::F32(k) => Constant::f32x4(k & !(1 << 31)),
                    FloatConst::F64(k) => Constant::f64x2(k & !(1 << 63)),
                };
                let k = asm.constants.id(k);
                asm.v3(&vex::VORPS, t, SCRATCH, Mem::constant(k));
                return write_xmm(asm, dst, t);
            }
            // With the result in the frame the second scratch register is free.
            let t = if let Loc::Xmm(x) = dst { x } else { SECOND };
            let x = in_xmm(asm, a, t);
            asm.v3(&vex::VANDPS, t, x, Mem::constant(rest));
            asm.v3(&vex::VORPS, t, t, SCRATCH);
            write_xmm(asm, dst, t);
        }
        MathOp::Min | MathOp::Max => {
            // Each way round: `minsd` gives its second where the first is not the lesser, as for a
            // NaN or two zeros, so the two differ only there. Their bits joined are the NaN, or
            // -0.0 where either zero is; for `max` the sign is had from both and the rest from either.
            let each = match (op == MathOp::Min, single) {
                (true, false) => &vex::VMINSD,
                (true, true) => &vex::VMINSS,
                (false, false) => &vex::VMAXSD,
                (false, true) => &vex::VMAXSS,
            };
            read_xmm(asm, SECOND, a);
            let b_reg = in_xmm(asm, b, SCRATCH);
            asm.v3(each, SCRATCH, b_reg, SECOND);
            // `b` again, from where it is kept: no operand is in either scratch register.
            let b_again: vex::Operand = match b {
                Loc::Xmm(x) => x.into(),
                b => float_operand(asm, b),
            };
            asm.v3(each, SECOND, SECOND, b_again);
            let t = result_xmm(dst);
            if op == MathOp::Min {
                asm.v3(&vex::VORPS, t, SECOND, SCRATCH);
            } else if t != SCRATCH {
                // The sign of both, then the rest of either.
                let rest = rest(asm);
                asm.v3(&vex::VANDPS, t, SECOND, SCRATCH);
                asm.v3(&vex::VORPS, SECOND, SECOND, SCRATCH);
                asm.v3(&vex::VANDPS, SECOND, SECOND, Mem::constant(rest));
                asm.v3(&vex::VORPS, t, t, SECOND);
            } else {
                // With the result in the frame there is no third register: the first's sign is made
                // the sign of both, and the second is had again from `a` and `b`, which are kept.
                let rest = rest(asm);
                asm.v3(&vex::VANDPS, SCRATCH, SECOND, SCRATCH);
                asm.v3(&vex::VORPS, SCRATCH, SCRATCH, Mem::constant(rest));
                asm.v3(&vex::VANDPS, SECOND, SECOND, SCRATCH);
                let b_reg = in_xmm(asm, b, SCRATCH);
                let a_again: vex::Operand = match a {
                    Loc::Xmm(x) => x.into(),
                    a => float_operand(asm, a),
                };
                asm.v3(each, SCRATCH, b_reg, a_again);
                asm.v3(&vex::VANDPS, SCRATCH, SCRATCH, Mem::constant(rest));
                asm.v3(&vex::VORPS, SCRATCH, SECOND, SCRATCH);
            }
            write_xmm(asm, dst, t);
        }
        MathOp::Fma => {
            let (v132, v213, v231) =
                if single { (&vex::VFMADD132SS, &vex::VFMADD213SS, &vex::VFMADD231SS) } else { (&vex::VFMADD132SD, &vex::VFMADD213SD, &vex::VFMADD231SD) };
            // Of `a` and `b` a constant goes second, where it may be read from memory. Which comes
            // first says only whose NaN comes out, and a constant that is one stays where it is.
            let number = |l: Loc| matches!(l, Loc::Float(k) if !k.is_nan());
            let (a, b) = if number(a) { (b, a) } else { (a, b) };
            let t = result_xmm(dst);
            let is = |l: Loc| matches!(l, Loc::Xmm(x) if x == t);
            // The instruction writes over one of the three, which one being told by its number, and takes
            // the last from memory. Each is written so that of two NaNs `a`'s comes out before `b`'s,
            // and theirs before `c`'s.
            if matches!(c, Loc::Float(_)) && !is(a) {
                // b = a * b + c
                read_xmm(asm, t, b);
                let a = in_xmm(asm, a, if t == SCRATCH { SECOND } else { SCRATCH });
                let c = float_operand(asm, c);
                asm.v3(v213, t, a, c);
            } else if is(a) && !is(c) {
                // a = a * b + c
                let c = in_xmm(asm, c, SCRATCH);
                let b = float_operand(asm, b);
                asm.v3(v132, t, c, b);
            } else if is(b) && !is(c) {
                let a = in_xmm(asm, a, SCRATCH);
                let c = float_operand(asm, c);
                asm.v3(v213, t, a, c);
            } else {
                // c = a * b + c
                read_xmm(asm, t, c);
                let a = in_xmm(asm, a, if t == SCRATCH { SECOND } else { SCRATCH });
                let b = float_operand(asm, b);
                asm.v3(v231, t, a, b);
            }
            write_xmm(asm, dst, t);
        }
    }
}

/// The lanes of a wide value where they are kept: its register, or `scratch` loaded from its home.
fn in_lanes(asm: &mut Asm, loc: Loc, scratch: Xmm, ymm: bool) -> Xmm {
    match loc {
        Loc::Xmm(x) => x,
        Loc::Stack(disp) => {
            asm.vex(&vex::VMOVUPS, ymm, scratch as u8, 0, Mem::frame(disp).into(), None);
            scratch
        }
        _ => unreachable!("lanes are in a register or the frame"),
    }
}

/// A wide value's lanes as an instruction's last operand: its register, or its home in the frame.
fn lanes_operand(loc: Loc) -> vex::Operand {
    match loc {
        Loc::Xmm(x) => x.into(),
        Loc::Stack(disp) => Mem::frame(disp).into(),
        _ => unreachable!("lanes are in a register or the frame"),
    }
}

/// The same where they may be read from the program's memory, `find_loaded` saying which.
fn last_lanes(asm: &mut Asm, loc: Loc) -> vex::Operand {
    if matches!(loc, Loc::Loaded) { take_loaded(asm).into() } else { lanes_operand(loc) }
}

/// Bytes multiplied, for which there is no one instruction.
fn bytes_multiplied(op: BinaryOp, ty: IrTy) -> bool {
    op == BinaryOp::Mul && matches!(ty, IrTy::Wide { of: Kind::I8 | Kind::U8, .. })
}

/// Put the lanes worked out in `x` where the value is kept.
fn write_lanes(asm: &mut Asm, loc: Loc, x: Xmm, ymm: bool) {
    match loc {
        Loc::Xmm(d) if d == x => {}
        Loc::Xmm(d) => asm.vex(&vex::VMOVAPS, ymm, d as u8, 0, x.into(), None),
        Loc::Stack(disp) => asm.vex(&vex::VMOVUPS_TO, ymm, x as u8, 0, Mem::frame(disp).into(), None),
        _ => unreachable!("lanes are in a register or the frame"),
    }
}

/// The first `bytes` (at most 16) at `m` in the lanes of `x`, the others whatever came: an array is
/// read by its own bytes and no more, since what is beside it may be another's: twelve as eight and four.
fn load_low(asm: &mut Asm, x: Xmm, m: Mem, bytes: u8) {
    match bytes {
        4 => asm.v2(&vex::VMOVSS, x, m),
        8 => asm.v2(&vex::VMOVSD, x, m),
        12 => {
            asm.v2(&vex::VMOVSD, x, m);
            asm.vex(&vex::VINSERTPS, false, x as u8, x as u8, m.plus(8).into(), Some(0x20));
        }
        16 => asm.vex(&vex::VMOVUPS, false, x as u8, 0, m.into(), None),
        _ => unreachable!("lanes of {bytes} bytes"),
    }
}

/// `bytes` of whole numbers at `m`, of a size and with a sign or without, each made a float in the
/// lanes of `x`: first of four bytes, which hold every one of them, and then a float.
fn load_whole(asm: &mut Asm, x: Xmm, m: Mem, bytes: u8, (size, signed): (MemSize, bool), ty: IrTy) {
    let Some(single) = ty.single() else { unreachable!("lanes are of floats") };
    // The instruction reads memory itself where it reads as much as there is, and no more.
    let reads = match size {
        MemSize::B4 => 4 * if single && !ty.ymm() || !single && ty.ymm() { 4 } else if single { 8 } else { 2 },
        size => crate::opt::mem_size_bytes(size) as u8 * if single && ty.ymm() { 8 } else { 4 },
    };
    if reads == bytes {
        return spread(asm, x, m.into(), (size, signed), ty);
    }
    load_low(asm, x, m, bytes);
    spread(asm, x, x.into(), (size, signed), ty);
}

/// The whole numbers side by side at the start of `from`, of a size and with a sign or without, each
/// made a float in the lanes of `x`.
fn spread(asm: &mut Asm, x: Xmm, mut from: vex::Operand, (size, signed): (MemSize, bool), ty: IrTy) {
    let Some(single) = ty.single() else { unreachable!("lanes are of floats") };
    let widen = match (size, signed) {
        (MemSize::B1, true) => Some(&vex::VPMOVSXBD),
        (MemSize::B1, false) => Some(&vex::VPMOVZXBD),
        (MemSize::B2, true) => Some(&vex::VPMOVSXWD),
        (MemSize::B2, false) => Some(&vex::VPMOVZXWD),
        (MemSize::B4, true) => None,
        _ => unreachable!("not a size made a float in lanes"),
    };
    // Of four bytes first, which hold every one of them: as many as there are floats, or, of `f64`s, four.
    let eight = single && ty.ymm();
    if let Some(widen) = widen {
        asm.vex(widen, eight, x as u8, 0, from, None);
        from = x.into();
    }
    asm.vex(if single { &vex::VCVTDQ2PS } else { &vex::VCVTDQ2PD }, ty.ymm(), x as u8, 0, from, None);
}

/// The first `bytes` (at most 16) of `x`'s lanes to `m`, and nothing beside them.
fn store_low(asm: &mut Asm, m: Mem, x: Xmm, bytes: u8) {
    match bytes {
        4 => asm.vstore(&vex::VMOVSS_TO, m, x),
        8 => asm.vstore(&vex::VMOVSD_TO, m, x),
        12 => {
            asm.vstore(&vex::VMOVSD_TO, m, x);
            asm.vex(&vex::VEXTRACTPS, false, x as u8, 0, m.plus(8).into(), Some(2));
        }
        16 => asm.vex(&vex::VMOVUPS_TO, false, x as u8, 0, m.into(), None),
        _ => unreachable!("lanes of {bytes} bytes"),
    }
}

/// An instruction on lanes (`crate::wide`): each in the register of its value, or in `SCRATCH`, the
/// upper half of a load or a store made in `SECOND` (`regalloc::works_in`).
fn emit_wide(asm: &mut Asm, folded_mem: Option<Mem>, ins: &Instr, vreg_locs: &[Loc], vreg_types: &[IrTy]) {
    let lanes_of = |v: VReg| vreg_types[v];
    match *ins {
        Instr::WideLoad { dst, addr, bytes, whole } => {
            let ymm = lanes_of(dst).ymm();
            let m = folded_mem.unwrap_or_else(|| addr_mem(asm, vreg_locs[addr], Reg::R11));
            if matches!(vreg_locs[dst], Loc::Loaded) {
                asm.loaded = Some(m);
                return;
            }
            let t = result_xmm(vreg_locs[dst]);
            if let Some((size, signed)) = whole {
                load_whole(asm, t, m, bytes, (size, signed), lanes_of(dst));
            } else if bytes == 32 {
                asm.vex(&vex::VMOVUPS, true, t as u8, 0, m.into(), None);
            } else if bytes > 16 {
                load_low(asm, SECOND, m.plus(16), bytes - 16);
                asm.vex(&vex::VMOVUPS, false, t as u8, 0, m.into(), None);
                asm.vex(&vex::VINSERTF128, true, t as u8, t as u8, SECOND.into(), Some(1));
            } else {
                load_low(asm, t, m, bytes);
            }
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::WideStore { addr, val, bytes } => {
            let ymm = lanes_of(val).ymm();
            let x = in_lanes(asm, vreg_locs[val], SCRATCH, ymm);
            let m = folded_mem.unwrap_or_else(|| addr_mem(asm, vreg_locs[addr], Reg::R11));
            if bytes == 32 {
                asm.vex(&vex::VMOVUPS_TO, true, x as u8, 0, m.into(), None);
            } else if bytes > 16 {
                asm.vex(&vex::VMOVUPS_TO, false, x as u8, 0, m.into(), None);
                asm.vex(&vex::VEXTRACTF128, true, x as u8, 0, SECOND.into(), Some(1));
                store_low(asm, m.plus(16), SECOND, bytes - 16);
            } else {
                store_low(asm, m, x, bytes);
            }
        }
        Instr::LoadWhere { dst, addr, mask, .. } => {
            let ymm = lanes_of(dst).ymm();
            let m = folded_mem.unwrap_or_else(|| addr_mem(asm, vreg_locs[addr], Reg::R11));
            let k = in_lanes(asm, vreg_locs[mask], SCRATCH, ymm);
            let t = result_xmm(vreg_locs[dst]);
            let v = if matches!(lanes_of(mask), IrTy::Wide { of, .. } if of.bytes() == 4) { &vex::VPMASKMOVD } else { &vex::VPMASKMOVQ };
            asm.vex(v, ymm, t as u8, k as u8, m.into(), None);
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::StoreWhere { addr, val, mask, .. } => {
            let ymm = lanes_of(val).ymm();
            let m = folded_mem.unwrap_or_else(|| addr_mem(asm, vreg_locs[addr], Reg::R11));
            let k = in_lanes(asm, vreg_locs[mask], SCRATCH, ymm);
            let x = in_lanes(asm, vreg_locs[val], SECOND, ymm);
            let v = if matches!(lanes_of(mask), IrTy::Wide { of, .. } if of.bytes() == 4) { &vex::VPMASKMOVD_TO } else { &vex::VPMASKMOVQ_TO };
            asm.vex(v, ymm, x as u8, k as u8, m.into(), None);
        }
        // Two bytes at a time: of each pair the upper by itself, and then the lower.
        Instr::WideOp { dst, op: BinaryOp::Mul, lhs, rhs, ty: ty @ IrTy::Wide { of: Kind::I8 | Kind::U8, .. } } => {
            let (ymm, s, u) = (ty.ymm(), SCRATCH as u8, SECOND as u8);
            let a = in_lanes(asm, vreg_locs[lhs], SCRATCH, ymm);
            asm.vex(&vex::VPSRLW, ymm, 2, s, a.into(), Some(8));
            let b = in_lanes(asm, vreg_locs[rhs], SECOND, ymm);
            asm.vex(&vex::VPSRLW, ymm, 2, u, b.into(), Some(8));
            asm.vex(&vex::VPMULLW, ymm, u, s, SECOND.into(), None);
            asm.vex(&vex::VPSLLW, ymm, 6, u, SECOND.into(), Some(8));
            let a = in_lanes(asm, vreg_locs[lhs], SCRATCH, ymm);
            asm.vex(&vex::VPMULLW, ymm, s, a as u8, lanes_operand(vreg_locs[rhs]), None);
            asm.vex(&vex::VPSLLW, ymm, 6, s, SCRATCH.into(), Some(8));
            asm.vex(&vex::VPSRLW, ymm, 2, s, SCRATCH.into(), Some(8));
            let t = result_xmm(vreg_locs[dst]);
            asm.vex(&vex::VPOR, ymm, t as u8, s, SECOND.into(), None);
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::WideOp { dst, op, lhs, rhs, ty } => {
            let v = match (op, ty.single()) {
                (op, None) => whole_op(op, ty),
                (BinaryOp::Add, Some(true)) => &vex::VADDPS,
                (BinaryOp::Sub, Some(true)) => &vex::VSUBPS,
                (BinaryOp::Mul, Some(true)) => &vex::VMULPS,
                (BinaryOp::Div, Some(true)) => &vex::VDIVPS,
                (BinaryOp::Add, Some(false)) => &vex::VADDPD,
                (BinaryOp::Sub, Some(false)) => &vex::VSUBPD,
                (BinaryOp::Mul, Some(false)) => &vex::VMULPD,
                (BinaryOp::Div, Some(false)) => &vex::VDIVPD,
                _ => unreachable!("lanes are added, taken away, multiplied and divided"),
            };
            let ymm = ty.ymm();
            let t = result_xmm(vreg_locs[dst]);
            let a = in_lanes(asm, vreg_locs[lhs], SCRATCH, ymm);
            let b = last_lanes(asm, vreg_locs[rhs]);
            asm.vex(v, ymm, t as u8, a as u8, b, None);
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::Splat { dst, src, ty } => {
            let ymm = ty.ymm();
            let Some(single) = ty.single() else { return splat_whole(asm, vreg_locs[dst], vreg_locs[src], ty) };
            let t = result_xmm(vreg_locs[dst]);
            let x: vex::Operand = match vreg_locs[src] {
                // (Zero is made in a register with no read.)
                Loc::Float(c) if c.bits() != 0 => c.mem(asm).into(),
                Loc::Stack(disp) => Mem::frame(disp).into(),
                Loc::Loaded => take_loaded(asm).into(),
                src => in_xmm(asm, src, SECOND).into(),
            };
            let v = match (single, ymm) {
                (true, _) => &vex::VBROADCASTSS,
                (false, true) => &vex::VBROADCASTSD,
                (false, false) => &vex::VMOVDDUP,
            };
            asm.vex(v, ymm, t as u8, 0, x, None);
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::WideMath { dst, op: MathOp::Turned, args: [src, ..], ty: ty @ IrTy::Wide { of, n } } => {
            let ymm = ty.ymm();
            let t = result_xmm(vreg_locs[dst]);
            if of.bytes() < 4 {
                // Turned within each 16 bytes, and those then.
                let (size, all) = (of.bytes() as u8, (of.bytes() * n as usize).min(16) as u8);
                let from = std::array::from_fn(|i| if (i as u8) < all { all - size - i as u8 / size * size + i as u8 % size } else { 0x80 });
                let from = Mem::constant(asm.constants.id(Constant::bytes(from)));
                let x = in_lanes(asm, vreg_locs[src], SECOND, ymm);
                if ymm {
                    asm.vex(&vex::VBROADCASTI128, true, SCRATCH as u8, 0, from.into(), None);
                    asm.vex(&vex::VPSHUFB, true, t as u8, x as u8, SCRATCH.into(), None);
                    asm.vex(&vex::VPERMQ, true, t as u8, 0, t.into(), Some(0b0100_1110));
                } else {
                    asm.vex(&vex::VPSHUFB, false, t as u8, x as u8, from.into(), None);
                }
                write_lanes(asm, vreg_locs[dst], t, ymm);
                return;
            }
            let x = lanes_operand(vreg_locs[src]);
            match (of.bytes(), n) {
                (4, 2) => asm.vex(&vex::VPERMILPS, false, t as u8, 0, x, Some(0b0000_0001)),
                (4, _) => {
                    asm.vex(&vex::VPERMILPS, ymm, t as u8, 0, x, Some(0b0001_1011));
                    if ymm {
                        asm.vex(&vex::VPERMPD, true, t as u8, 0, t.into(), Some(0b0100_1110));
                    }
                }
                (_, 2) => asm.vex(&vex::VPERMILPD, false, t as u8, 0, x, Some(0b01)),
                _ => asm.vex(&vex::VPERMPD, true, t as u8, 0, x, Some(0b0001_1011)),
            }
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::WideMath { dst, op: MathOp::Past(by), args: [src, ..], ty } => {
            let t = result_xmm(vreg_locs[dst]);
            let x = in_lanes(asm, vreg_locs[src], SCRATCH, false);
            asm.vex(&vex::VPSRLDQ, false, 3, t as u8, x.into(), Some(by));
            write_lanes(asm, vreg_locs[dst], t, ty.ymm());
        }
        Instr::WideMath { dst, op: op @ (MathOp::Where(how) | MathOp::Keep(how)), args: [lhs, rhs, x], ty } => {
            let ymm = ty.ymm();
            let of = lanes_of(lhs);
            let opposite = if let Some(single) = of.single() {
                let (first, second) = in_order(how, lhs, rhs, vreg_locs);
                let a = in_lanes(asm, first, SCRATCH, ymm);
                asm.vex(if single { &vex::VCMPPS } else { &vex::VCMPPD }, ymm, SCRATCH as u8, a as u8, lanes_operand(second), Some(predicate(how, false)));
                false
            } else {
                compare_whole(asm, how, vreg_locs[lhs], vreg_locs[rhs], of)
            };
            let t = result_xmm(vreg_locs[dst]);
            if matches!(op, MathOp::Keep(_)) {
                asm.vex(if opposite { &vex::VPANDN } else { &vex::VPAND }, ymm, t as u8, SCRATCH as u8, lanes_operand(vreg_locs[x]), None);
            } else if opposite {
                asm.vex(&vex::VPCMPEQD, ymm, SECOND as u8, SECOND as u8, SECOND.into(), None);
                asm.vex(&vex::VPXOR, ymm, t as u8, SCRATCH as u8, SECOND.into(), None);
            } else {
                lanes_into(asm, t, Loc::Xmm(SCRATCH), ymm);
            }
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::WideMath { dst, op, args, ty } if ty.single().is_some() => emit_wide_math(asm, dst, op, args, ty, vreg_locs),
        Instr::WideMath { dst, op, args, ty } => emit_whole_math(asm, dst, op, args, ty, vreg_locs, vreg_types),
        Instr::WideSelect { dst, op, args: [lhs, rhs, yes, no], ty } if lanes_of(lhs).single().is_none() => {
            let ymm = ty.ymm();
            let opposite = compare_whole(asm, op, vreg_locs[lhs], vreg_locs[rhs], lanes_of(lhs));
            let (yes, no) = if opposite { (no, yes) } else { (yes, no) };
            let t = result_xmm(vreg_locs[dst]);
            let t = if t == SCRATCH { SECOND } else { t };
            let n = in_lanes(asm, vreg_locs[no], SECOND, ymm);
            asm.vex(&vex::VPBLENDVB, ymm, t as u8, n as u8, lanes_operand(vreg_locs[yes]), Some((SCRATCH as u8) << 4));
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::WideSelect { dst, op, args: [lhs, rhs, yes, no], ty } => {
            let Some(single) = lanes_of(lhs).single() else { unreachable!("whole numbers are compared above") };
            let ymm = ty.ymm();
            // The comparison as `Select`'s is made (`in_order`, `predicate`), its mask in `SCRATCH`.
            let (first, second) = in_order(op, lhs, rhs, vreg_locs);
            let a = in_lanes(asm, first, SCRATCH, ymm);
            let v = if single { &vex::VCMPPS } else { &vex::VCMPPD };
            asm.vex(v, ymm, SCRATCH as u8, a as u8, lanes_operand(second), Some(predicate(op, false)));
            let t = result_xmm(vreg_locs[dst]);
            let t = if t == SCRATCH { SECOND } else { t };
            let n = in_lanes(asm, vreg_locs[no], SECOND, ymm);
            let blend = if single { &vex::VBLENDVPS } else { &vex::VBLENDVPD };
            asm.vex(blend, ymm, t as u8, n as u8, lanes_operand(vreg_locs[yes]), Some((SCRATCH as u8) << 4));
            write_lanes(asm, vreg_locs[dst], t, ymm);
        }
        Instr::WideMask { dst, op, lhs, rhs, ty: ty @ IrTy::Wide { of, n } } if !of.is_float() => {
            let opposite = compare_whole(asm, op, vreg_locs[lhs], vreg_locs[rhs], ty);
            let t = result_reg(vreg_locs[dst]);
            let (v, ymm) = match of.bytes() {
                1 => (&vex::VPMOVMSKB, ty.ymm()),
                2 => {
                    sixteen_as_bytes(asm, ty);
                    (&vex::VPMOVMSKB, false)
                }
                4 => (&vex::VMOVMSKPS, ty.ymm()),
                _ => (&vex::VMOVMSKPD, ty.ymm()),
            };
            asm.vex(v, ymm, t as u8, 0, SCRATCH.into(), None);
            match (opposite, n) {
                (false, _) => {}
                (true, 32) => asm.not_32(t),
                (true, n) => asm.op_ri(OpRm::Xor, t, (1 << n) - 1),
            }
            finish(asm, vreg_locs[dst], Reg::Rax);
        }
        Instr::WideMask { dst, op, lhs, rhs, ty } => {
            let Some(single) = ty.single() else { unreachable!("lanes are of floats") };
            let ymm = ty.ymm();
            let (first, second) = in_order(op, lhs, rhs, vreg_locs);
            let a = in_lanes(asm, first, SCRATCH, ymm);
            asm.vex(if single { &vex::VCMPPS } else { &vex::VCMPPD }, ymm, SCRATCH as u8, a as u8, lanes_operand(second), Some(predicate(op, false)));
            let t = result_reg(vreg_locs[dst]);
            asm.vex(if single { &vex::VMOVMSKPS } else { &vex::VMOVMSKPD }, ymm, t as u8, 0, SCRATCH.into(), None);
            finish(asm, vreg_locs[dst], Reg::Rax);
        }
        Instr::Shuffle { dst, src, picks, ty } => {
            let Some(single) = ty.single() else { unreachable!("lanes are of floats") };
            // What is picked from: a window of at most four elements, in 16 bytes or, of `f64`s
            // past two, in 32.
            let from = lanes_of(src);
            let ymm = ty.ymm() || from.ymm();
            let t = result_xmm(vreg_locs[dst]);
            let x = lanes_operand(vreg_locs[src]);
            if single {
                let imm = picks.iter().enumerate().fold(0u8, |m, (i, &p)| m | (p & 3) << (2 * i));
                asm.vex(&vex::VPERMILPS, false, t as u8, 0, x, Some(imm));
            } else if ymm {
                let imm = picks.iter().enumerate().fold(0u8, |m, (i, &p)| m | (p & 3) << (2 * i));
                asm.vex(&vex::VPERMPD, true, t as u8, 0, x, Some(imm));
            } else {
                let imm = (picks[0] & 1) | (picks[1] & 1) << 1;
                asm.vex(&vex::VPERMILPD, false, t as u8, 0, x, Some(imm));
            }
            write_lanes(asm, vreg_locs[dst], t, ty.ymm());
        }
        _ => unreachable!("not an instruction on lanes"),
    }
}

/// The instruction that is `op` of two rows of whole numbers.
fn whole_op(op: BinaryOp, ty: IrTy) -> &'static vex::Vex {
    let IrTy::Wide { of, .. } = ty else { unreachable!("a row's type") };
    match (op, of.bytes()) {
        (BinaryOp::Add, 1) => &vex::VPADDB,
        (BinaryOp::Add, 2) => &vex::VPADDW,
        (BinaryOp::Add, 4) => &vex::VPADDD,
        (BinaryOp::Add, _) => &vex::VPADDQ,
        (BinaryOp::Sub, 1) => &vex::VPSUBB,
        (BinaryOp::Sub, 2) => &vex::VPSUBW,
        (BinaryOp::Sub, 4) => &vex::VPSUBD,
        (BinaryOp::Sub, _) => &vex::VPSUBQ,
        (BinaryOp::Mul, 2) => &vex::VPMULLW,
        (BinaryOp::Mul, 4) => &vex::VPMULLD,
        (BinaryOp::BitAnd, _) => &vex::VPAND,
        (BinaryOp::BitOr, _) => &vex::VPOR,
        (BinaryOp::BitXor, _) => &vex::VPXOR,
        _ => unreachable!("{op:?} of rows goes by their items"),
    }
}

/// The lesser of each two whole numbers of four bytes or fewer, or the greater.
fn whole_least(least: bool, ty: IrTy) -> &'static vex::Vex {
    let IrTy::Wide { of, .. } = ty else { unreachable!("a row's type") };
    match (of, least) {
        (Kind::I8, true) => &vex::VPMINSB,
        (Kind::U8, true) => &vex::VPMINUB,
        (Kind::I16, true) => &vex::VPMINSW,
        (Kind::U16, true) => &vex::VPMINUW,
        (Kind::I32, true) => &vex::VPMINSD,
        (Kind::U32, true) => &vex::VPMINUD,
        (Kind::I8, false) => &vex::VPMAXSB,
        (Kind::U8, false) => &vex::VPMAXUB,
        (Kind::I16, false) => &vex::VPMAXSW,
        (Kind::U16, false) => &vex::VPMAXUW,
        (Kind::I32, false) => &vex::VPMAXSD,
        (Kind::U32, false) => &vex::VPMAXUD,
        _ => unreachable!("made by a comparison"),
    }
}

/// Two rows of whole numbers compared, all ones in `SCRATCH` where `op` holds; or where it does not,
/// if this gives `true`: the processor has only `==`, and `>` of numbers with a sign.
fn compare_whole(asm: &mut Asm, op: BinaryOp, l: Loc, r: Loc, ty: IrTy) -> bool {
    let IrTy::Wide { of, .. } = ty else { unreachable!("a row's type") };
    let (ymm, s) = (ty.ymm(), SCRATCH as u8);
    let equal = match of.bytes() {
        1 => &vex::VPCMPEQB,
        2 => &vex::VPCMPEQW,
        4 => &vex::VPCMPEQD,
        _ => &vex::VPCMPEQQ,
    };
    if matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
        let a = in_lanes(asm, l, SCRATCH, ymm);
        let b = last_lanes(asm, r);
        asm.vex(equal, ymm, s, a as u8, b, None);
        return op == BinaryOp::Ne;
    }
    // `a > b`, or the opposite of it.
    let (a, b) = if matches!(op, BinaryOp::Gt | BinaryOp::Le) { (l, r) } else { (r, l) };
    let opposite = matches!(op, BinaryOp::Le | BinaryOp::Ge);
    if of.is_signed() {
        let greater = match of.bytes() {
            1 => &vex::VPCMPGTB,
            2 => &vex::VPCMPGTW,
            4 => &vex::VPCMPGTD,
            _ => &vex::VPCMPGTQ,
        };
        let a = in_lanes(asm, a, SCRATCH, ymm);
        asm.vex(greater, ymm, s, a as u8, lanes_operand(b), None);
        return opposite;
    }
    if of.bytes() == 8 {
        // With the top bit of both turned over.
        asm.vex(&vex::VPCMPEQD, ymm, s, s, SCRATCH.into(), None);
        asm.vex(&vex::VPSLLQ, ymm, 6, s, SCRATCH.into(), Some(63));
        asm.vex(&vex::VPXOR, ymm, SECOND as u8, s, lanes_operand(b), None);
        asm.vex(&vex::VPXOR, ymm, s, s, lanes_operand(a), None);
        asm.vex(&vex::VPCMPGTQ, ymm, s, s, SECOND.into(), None);
        return opposite;
    }
    // `a <= b` where the lesser of them is `a`.
    let a = in_lanes(asm, a, SECOND, ymm);
    asm.vex(whole_least(true, ty), ymm, s, a as u8, lanes_operand(b), None);
    asm.vex(equal, ymm, s, s, a.into(), None);
    !opposite
}

/// The answers of a comparison of two-byte numbers in `SCRATCH`, a byte to each in its low half.
fn sixteen_as_bytes(asm: &mut Asm, ty: IrTy) {
    if ty.ymm() {
        asm.vex(&vex::VEXTRACTI128, true, SCRATCH as u8, 0, SECOND.into(), Some(1));
    } else {
        asm.v3(&vex::VPXOR, SECOND, SECOND, SECOND);
    }
    asm.v3(&vex::VPACKSSWB, SCRATCH, SCRATCH, SECOND);
}

/// The whole number `src` in every place of a row.
fn splat_whole(asm: &mut Asm, dst: Loc, src: Loc, ty: IrTy) {
    let IrTy::Wide { of, .. } = ty else { unreachable!("a row's type") };
    let (ymm, t) = (ty.ymm(), result_xmm(dst));
    let v = match of.bytes() {
        1 => &vex::VPBROADCASTB,
        2 => &vex::VPBROADCASTW,
        4 => &vex::VPBROADCASTD,
        _ => &vex::VPBROADCASTQ,
    };
    let bits = |n: i64| n as u64 & (u64::MAX >> (64 - 8 * of.bytes()));
    match src {
        Loc::Imm(n) if bits(n) == 0 => asm.v3(&vex::VPXOR, t, t, t),
        Loc::Imm(n) if bits(n) == bits(-1) => asm.vex(&vex::VPCMPEQD, ymm, t as u8, t as u8, t.into(), None),
        Loc::Stack(disp) => asm.vex(v, ymm, t as u8, 0, Mem::frame(disp).into(), None),
        src => {
            let r = in_reg(asm, src, Reg::Rax);
            asm.v2(&vex::VMOVQ_IN, t, r);
            asm.vex(v, ymm, t as u8, 0, t.into(), None);
        }
    }
    write_lanes(asm, dst, t, ymm);
}

/// `WideMath` of rows of whole numbers. A number that goes in or comes out does so through a general
/// register, and of one that comes out only the bits it has in the row are anything.
fn emit_whole_math(asm: &mut Asm, dst: VReg, op: MathOp, args: [VReg; 3], ty: IrTy, vreg_locs: &[Loc], vreg_types: &[IrTy]) {
    let IrTy::Wide { of, .. } = ty else { unreachable!("a row's type") };
    let (ymm, bytes) = (ty.ymm(), of.bytes());
    let [a, b, _] = args.map(|v| vreg_locs[v]);
    let to = vreg_locs[dst];
    let insert = |bytes: usize| match bytes {
        1 => &vex::VPINSRB,
        2 => &vex::VPINSRW,
        4 => &vex::VPINSRD,
        _ => &vex::VPINSRQ,
    };
    match op {
        // Those that give a number.
        MathOp::Item(i) => {
            let t = result_reg(to);
            if let Loc::Stack(disp) = a {
                asm.load_at(bytes, t, Mem::frame(disp).plus(i as i32 * bytes as i32));
                return finish(asm, to, Reg::Rax);
            }
            let mut x = in_lanes(asm, a, SCRATCH, ymm);
            let mut i = i as usize;
            if i * bytes >= 16 {
                asm.vex(&vex::VEXTRACTI128, true, x as u8, 0, SCRATCH.into(), Some(1));
                x = SCRATCH;
                i -= 16 / bytes;
            }
            match (bytes, i) {
                (8, 0) => asm.vout(&vex::VMOVQ_OUT, t, x),
                (_, 0) => asm.vout(&vex::VMOVD_OUT, t, x),
                (_, i) => {
                    let v = match bytes {
                        1 => &vex::VPEXTRB,
                        2 => &vex::VPEXTRW,
                        4 => &vex::VPEXTRD,
                        _ => &vex::VPEXTRQ,
                    };
                    asm.vex(v, false, x as u8, 0, t.into(), Some(i as u8));
                }
            }
            return finish(asm, to, Reg::Rax);
        }
        // The tops of lanes of four bytes or eight, all ones or none, gathered.
        MathOp::Mask if matches!(ty, IrTy::Wide { of, .. } if of.bytes() >= 4) => {
            let eight = matches!(ty, IrTy::Wide { of, .. } if of.bytes() == 8);
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(if eight { &vex::VMOVMSKPD } else { &vex::VMOVMSKPS }, ymm, result_reg(to) as u8, 0, x.into(), None);
            return finish(asm, to, Reg::Rax);
        }
        // The lowest bit of each byte moved to the top, and the tops gathered.
        MathOp::Mask => {
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(&vex::VPSLLW, ymm, 6, SCRATCH as u8, x.into(), Some(7));
            asm.vex(&vex::VPMOVMSKB, ymm, result_reg(to) as u8, 0, SCRATCH.into(), None);
            return finish(asm, to, Reg::Rax);
        }
        _ => {}
    }
    let t = result_xmm(to);
    match op {
        MathOp::Word => {
            let r = in_reg(asm, a, Reg::Rax);
            asm.v2(&vex::VMOVQ_IN, t, r);
        }
        MathOp::Join if vreg_types[args[0]] == IrTy::I64 => {
            let r = in_reg(asm, a, Reg::Rax);
            asm.v2(&vex::VMOVQ_IN, SCRATCH, r);
            let r = in_reg(asm, b, Reg::Rax);
            asm.vex(insert(ty.wide_bytes() / 2), false, t as u8, SCRATCH as u8, r.into(), Some(1));
        }
        MathOp::Join => {
            let (x, y) = (in_lanes(asm, a, SCRATCH, false), in_lanes(asm, b, SECOND, false));
            match ty.wide_bytes() {
                4 => asm.v3(&vex::VPUNPCKLWD, t, x, y),
                8 => asm.v3(&vex::VPUNPCKLDQ, t, x, y),
                16 => asm.v3(&vex::VPUNPCKLQDQ, t, x, y),
                _ => asm.vex(&vex::VINSERTI128, true, t as u8, x as u8, y.into(), Some(1)),
            }
        }
        MathOp::Half(k) => {
            let half = ty.wide_bytes() as i32 / 2;
            match a {
                Loc::Stack(disp) if half == 16 => asm.v2(&vex::VMOVUPS, t, Mem::frame(disp).plus(k as i32 * half)),
                Loc::Stack(disp) => asm.v2(&vex::VMOVSD, t, Mem::frame(disp).plus(k as i32 * half)),
                a => {
                    let x = in_lanes(asm, a, SCRATCH, ymm);
                    match (k, ymm) {
                        (0, _) => lanes_into(asm, t, Loc::Xmm(x), false),
                        (_, true) => asm.vex(&vex::VEXTRACTI128, true, x as u8, 0, t.into(), Some(1)),
                        (_, false) => asm.vex(&vex::VPSHUFD, false, t as u8, 0, x.into(), Some(0b1110)),
                    }
                }
            }
            return write_lanes(asm, to, t, false);
        }
        MathOp::Put(i) => {
            let x = in_lanes(asm, a, SCRATCH, ymm);
            let r = in_reg(asm, b, Reg::Rax);
            let half = 16 / bytes as u8;
            if !ymm {
                asm.vex(insert(bytes), false, t as u8, x as u8, r.into(), Some(i));
            } else if i < half {
                asm.vex(insert(bytes), false, SECOND as u8, x as u8, r.into(), Some(i));
                asm.vex(&vex::VPBLENDD, true, t as u8, x as u8, SECOND.into(), Some(0x0F));
            } else {
                asm.vex(&vex::VEXTRACTI128, true, x as u8, 0, SECOND.into(), Some(1));
                asm.vex(insert(bytes), false, SECOND as u8, SECOND as u8, r.into(), Some(i - half));
                asm.vex(&vex::VINSERTI128, true, t as u8, x as u8, SECOND.into(), Some(1));
            }
        }
        MathOp::Extend => {
            let (from, signed, x) = match vreg_types[args[0]] {
                IrTy::Wide { of, .. } => (of.bytes(), of.is_signed(), lanes_operand(a)),
                _ => {
                    let r = in_reg(asm, a, Reg::Rax);
                    asm.v2(&vex::VMOVQ_IN, SCRATCH, r);
                    (1, false, SCRATCH.into())
                }
            };
            // The same bits.
            if from == bytes {
                lanes_into(asm, t, a, ymm);
                return write_lanes(asm, to, t, ymm);
            }
            let v = match (from, bytes, signed) {
                (1, 2, true) => &vex::VPMOVSXBW,
                (1, 2, false) => &vex::VPMOVZXBW,
                (1, 4, true) => &vex::VPMOVSXBD,
                (1, 4, false) => &vex::VPMOVZXBD,
                (1, _, true) => &vex::VPMOVSXBQ,
                (1, _, false) => &vex::VPMOVZXBQ,
                (2, 4, true) => &vex::VPMOVSXWD,
                (2, 4, false) => &vex::VPMOVZXWD,
                (2, _, true) => &vex::VPMOVSXWQ,
                (2, _, false) => &vex::VPMOVZXWQ,
                (_, _, true) => &vex::VPMOVSXDQ,
                (_, _, false) => &vex::VPMOVZXDQ,
            };
            asm.vex(v, ymm, t as u8, 0, x, None);
        }
        // The low halves of eights are picked; what is narrower is cut where it stands, and packed, which
        // then loses nothing. A pack works within each half of a row, so the halves are its two operands.
        MathOp::LowHalves(signed) => {
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(if signed { &vex::VPMULDQ } else { &vex::VPMULUDQ }, ymm, t as u8, x as u8, lanes_operand(b), None);
        }
        MathOp::Narrow => {
            let IrTy::Wide { of: from, .. } = vreg_types[args[0]] else { unreachable!("a row's type") };
            let (mut from, wide) = (from.bytes(), vreg_types[args[0]].ymm());
            let mut x = in_lanes(asm, a, SCRATCH, wide);
            if from == 8 && bytes == 4 {
                let high = if wide { asm.vex(&vex::VEXTRACTI128, true, x as u8, 0, SECOND.into(), Some(1)); SECOND } else { x };
                asm.vex(&vex::VSHUFPS, false, SCRATCH as u8, x as u8, high.into(), Some(0b10_00_10_00));
                (from, x) = (4, SCRATCH);
            }
            if from > bytes {
                // The bytes that stay moved together in each 16, and the two then.
                let kept = (16 / from * bytes) as u8;
                let ratio = from / bytes;
                let which = std::array::from_fn(|i| if (i as u8) < kept { (i / bytes * bytes * ratio + i % bytes) as u8 } else { 0x80 });
                let which = Mem::constant(asm.constants.id(Constant::bytes(which)));
                if !wide {
                    asm.vex(&vex::VPSHUFB, false, SCRATCH as u8, x as u8, which.into(), None);
                } else {
                    asm.vex(&vex::VBROADCASTI128, true, SECOND as u8, 0, which.into(), None);
                    asm.vex(&vex::VPSHUFB, true, SCRATCH as u8, x as u8, SECOND.into(), None);
                    if kept == 8 {
                        asm.vex(&vex::VPERMQ, true, SCRATCH as u8, 0, SCRATCH.into(), Some(0b10_00));
                    } else {
                        asm.vex(&vex::VEXTRACTI128, true, SCRATCH as u8, 0, SECOND.into(), Some(1));
                        asm.v3(if kept == 4 { &vex::VPUNPCKLDQ } else { &vex::VPUNPCKLWD }, SCRATCH, SCRATCH, SECOND);
                    }
                }
                x = SCRATCH;
            }
            return write_lanes(asm, to, x, false);
        }
        // A pack works within each half of a row, so the halves are its two operands.
        MathOp::Pack => {
            let IrTy::Wide { of: from, .. } = vreg_types[args[0]] else { unreachable!("a row's type") };
            let wide = vreg_types[args[0]].ymm();
            let x = in_lanes(asm, a, SCRATCH, wide);
            let high = if wide { asm.vex(&vex::VEXTRACTI128, true, x as u8, 0, SECOND.into(), Some(1)); SECOND } else { x };
            let last = match (bytes, of.is_signed()) {
                (1, true) => &vex::VPACKSSWB,
                (1, false) => &vex::VPACKUSWB,
                (_, true) => &vex::VPACKSSDW,
                (_, false) => &vex::VPACKUSDW,
            };
            if from.bytes() == 4 && bytes == 1 {
                asm.v3(&vex::VPACKSSDW, SCRATCH, x, high);
                asm.v3(last, SCRATCH, SCRATCH, SCRATCH);
            } else {
                asm.v3(last, SCRATCH, x, high);
            }
            return write_lanes(asm, to, SCRATCH, false);
        }
        MathOp::Aes { back, last } => {
            let v = match (back, last) {
                (false, false) => &vex::VAESENC,
                (false, true) => &vex::VAESENCLAST,
                (true, false) => &vex::VAESDEC,
                (true, true) => &vex::VAESDECLAST,
            };
            let x = in_lanes(asm, a, SCRATCH, false);
            asm.vex(v, false, t as u8, x as u8, lanes_operand(b), None);
        }
        MathOp::AesKey => asm.vex(&vex::VAESIMC, false, t as u8, 0, lanes_operand(a), None),
        MathOp::NoCarry(which) => {
            let x = in_lanes(asm, a, SCRATCH, false);
            asm.vex(&vex::VPCLMULQDQ, false, t as u8, x as u8, lanes_operand(b), Some(which));
        }
        MathOp::High | MathOp::HighRound | MathOp::Near(_) | MathOp::Average | MathOp::Pairs | MathOp::Apart => {
            let v = match (op, bytes, of.is_signed()) {
                (MathOp::High, _, true) => &vex::VPMULHW,
                (MathOp::High, ..) => &vex::VPMULHUW,
                (MathOp::HighRound, ..) => &vex::VPMULHRSW,
                (MathOp::Near(BinaryOp::Add), 1, true) => &vex::VPADDSB,
                (MathOp::Near(BinaryOp::Add), 1, false) => &vex::VPADDUSB,
                (MathOp::Near(BinaryOp::Add), _, true) => &vex::VPADDSW,
                (MathOp::Near(BinaryOp::Add), _, false) => &vex::VPADDUSW,
                (MathOp::Near(_), 1, true) => &vex::VPSUBSB,
                (MathOp::Near(_), 1, false) => &vex::VPSUBUSB,
                (MathOp::Near(_), _, true) => &vex::VPSUBSW,
                (MathOp::Near(_), _, false) => &vex::VPSUBUSW,
                (MathOp::Average, 1, _) => &vex::VPAVGB,
                (MathOp::Average, ..) => &vex::VPAVGW,
                (MathOp::Pairs, ..) => &vex::VPMADDWD,
                _ => &vex::VPSADBW,
            };
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(v, ymm, t as u8, x as u8, lanes_operand(b), None);
        }
        // A NaN made 0, and one past the most made that; one below the least comes back as it.
        MathOp::Whole if vreg_types[args[0]].single() == Some(false) => {
            let wide = vreg_types[args[0]].ymm();
            let x = in_lanes(asm, a, SECOND, wide);
            asm.vex(&vex::VCMPPD, wide, SCRATCH as u8, x as u8, x.into(), Some(7));
            asm.vex(&vex::VANDPD, wide, SCRATCH as u8, SCRATCH as u8, x.into(), None);
            let most = FloatConst::F64(2147483647f64.to_bits()).mem(asm);
            asm.vex(if wide { &vex::VBROADCASTSD } else { &vex::VMOVDDUP }, wide, SECOND as u8, 0, most.into(), None);
            asm.vex(&vex::VMINPD, wide, SCRATCH as u8, SCRATCH as u8, SECOND.into(), None);
            asm.vex(&vex::VCVTTPD2DQ, wide, t as u8, 0, SCRATCH.into(), None);
        }
        MathOp::Whole => {
            // One that does not fit comes back as the least there is. All ones where it is 2^31 or more,
            // which turns that into the greatest; and where it is a number at all.
            let most = FloatConst::F32(0x4F00_0000).mem(asm);
            asm.vex(&vex::VBROADCASTSS, ymm, SECOND as u8, 0, most.into(), None);
            asm.vex(&vex::VCMPPS, ymm, SECOND as u8, SECOND as u8, lanes_operand(a), Some(2));
            asm.vex(&vex::VCVTTPS2DQ, ymm, SCRATCH as u8, 0, lanes_operand(a), None);
            asm.vex(&vex::VPXOR, ymm, SECOND as u8, SECOND as u8, SCRATCH.into(), None);
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(&vex::VCMPPS, ymm, SCRATCH as u8, x as u8, x.into(), Some(7));
            asm.vex(&vex::VPAND, ymm, t as u8, SCRATCH as u8, SECOND.into(), None);
        }
        MathOp::Flip => {
            let m = if t == SCRATCH { SECOND } else { SCRATCH };
            asm.vex(&vex::VPCMPEQD, ymm, m as u8, m as u8, m.into(), None);
            asm.vex(&vex::VPXOR, ymm, t as u8, m as u8, lanes_operand(a), None);
        }
        MathOp::Negate => {
            asm.v3(&vex::VPXOR, SECOND, SECOND, SECOND);
            asm.vex(whole_op(BinaryOp::Sub, ty), ymm, t as u8, SECOND as u8, lanes_operand(a), None);
        }
        MathOp::Abs => {
            let v = match bytes {
                1 => &vex::VPABSB,
                2 => &vex::VPABSW,
                _ => &vex::VPABSD,
            };
            asm.vex(v, ymm, t as u8, 0, lanes_operand(a), None);
        }
        MathOp::Min | MathOp::Max => {
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(whole_least(op == MathOp::Min, ty), ymm, t as u8, x as u8, lanes_operand(b), None);
        }
        MathOp::Up | MathOp::Down if vreg_types[args[1]] != IrTy::I64 => {
            let v = match (op == MathOp::Up, bytes, of.is_signed()) {
                (true, 4, _) => &vex::VPSLLVD,
                (true, _, _) => &vex::VPSLLVQ,
                (false, 4, true) => &vex::VPSRAVD,
                (false, 4, false) => &vex::VPSRLVD,
                (false, _, _) => &vex::VPSRLVQ,
            };
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(v, ymm, t as u8, x as u8, lanes_operand(b), None);
        }
        MathOp::Up | MathOp::Down => {
            let v = match (op == MathOp::Up, bytes, of.is_signed()) {
                (true, 2, _) => &vex::VPSLLW_BY,
                (true, 4, _) => &vex::VPSLLD_BY,
                (true, _, _) => &vex::VPSLLQ_BY,
                (false, 2, true) => &vex::VPSRAW_BY,
                (false, 2, false) => &vex::VPSRLW_BY,
                (false, 4, true) => &vex::VPSRAD_BY,
                (false, 4, false) => &vex::VPSRLD_BY,
                (false, _, _) => &vex::VPSRLQ_BY,
            };
            let x = in_lanes(asm, a, SCRATCH, ymm);
            let r = in_reg(asm, b, Reg::Rax);
            asm.v2(&vex::VMOVQ_IN, SECOND, r);
            asm.vex(v, ymm, t as u8, x as u8, SECOND.into(), None);
        }
        MathOp::UpBy(by) | MathOp::DownBy(by) => {
            let (v, kind) = match (matches!(op, MathOp::UpBy(_)), bytes, of.is_signed()) {
                (true, 2, _) => (&vex::VPSLLW, 6),
                (true, 4, _) => (&vex::VPSLLD, 6),
                (true, _, _) => (&vex::VPSLLQ, 6),
                (false, 2, true) => (&vex::VPSRAW, 4),
                (false, 2, false) => (&vex::VPSRLW, 2),
                (false, 4, true) => (&vex::VPSRAD, 4),
                (false, 4, false) => (&vex::VPSRLD, 2),
                (false, _, _) => (&vex::VPSRLQ, 2),
            };
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(v, ymm, kind, t as u8, x.into(), Some(by));
        }
        MathOp::Holds(op) => {
            let compared = vreg_types[args[0]];
            let opposite = compare_whole(asm, op, a, b, compared);
            if compared.wide_bytes() > ty.wide_bytes() {
                sixteen_as_bytes(asm, compared);
            }
            // All ones is -1: 1 is that with no sign, and 0 is one more, as 1 is one more than 0.
            if opposite {
                asm.vex(&vex::VPCMPEQD, ymm, SECOND as u8, SECOND as u8, SECOND.into(), None);
                asm.vex(&vex::VPSUBB, ymm, t as u8, SCRATCH as u8, SECOND.into(), None);
            } else {
                asm.vex(&vex::VPABSB, ymm, t as u8, 0, SCRATCH.into(), None);
            }
        }
        _ => unreachable!("{op:?} is not worked on rows of whole numbers"),
    }
    write_lanes(asm, to, t, ymm);
}

/// Lanes all ones but for their signs, in `x`: what is kept of a float by `abs` and by `max`'s
/// second step, made with no constant in memory.
fn rest_mask(asm: &mut Asm, x: Xmm, single: bool, ymm: bool) {
    asm.vex(&vex::VPCMPEQD, ymm, x as u8, x as u8, x.into(), None);
    asm.vex(if single { &vex::VPSRLD } else { &vex::VPSRLQ }, ymm, 2, x as u8, x.into(), Some(1));
}

/// A wide value's lanes copied to `x`.
fn lanes_into(asm: &mut Asm, x: Xmm, loc: Loc, ymm: bool) {
    match loc {
        Loc::Xmm(s) if s == x => {}
        Loc::Xmm(s) => asm.vex(&vex::VMOVAPS, ymm, x as u8, 0, s.into(), None),
        Loc::Stack(disp) => asm.vex(&vex::VMOVUPS, ymm, x as u8, 0, Mem::frame(disp).into(), None),
        _ => unreachable!("lanes are in a register or the frame"),
    }
}

/// `std.math`'s instruction `op` on each lane, the same bits as `Math` gives one: the scratch
/// registers hold the two ways round of `min` and `max`, and their masks.
fn emit_wide_math(asm: &mut Asm, dst: VReg, op: MathOp, args: [VReg; 3], ty: IrTy, vreg_locs: &[Loc]) {
    let (IrTy::Wide { n, .. }, Some(single)) = (ty, ty.single()) else { unreachable!("lanes are of floats") };
    let ymm = ty.ymm();
    let [a, b, c] = args.map(|v| vreg_locs[v]);
    let t = result_xmm(vreg_locs[dst]);
    match op {
        MathOp::Join if n == 2 => {
            let (x, y) = (in_xmm(asm, a, SCRATCH), in_xmm(asm, b, SECOND));
            asm.vex(if single { &vex::VUNPCKLPS } else { &vex::VUNPCKLPD }, false, t as u8, x as u8, y.into(), None);
        }
        MathOp::Join => {
            let x = in_lanes(asm, a, SCRATCH, false);
            if ymm {
                let y = last_lanes(asm, b);
                asm.vex(&vex::VINSERTF128, true, t as u8, x as u8, y, Some(1));
            } else {
                let y = in_lanes(asm, b, SECOND, false);
                asm.vex(&vex::VUNPCKLPD, false, t as u8, x as u8, y.into(), None);
            }
        }
        MathOp::Spread(size, signed) => {
            let from = match a {
                Loc::Xmm(_) | Loc::Stack(_) => lanes_operand(a),
                a => {
                    let r = in_reg(asm, a, Reg::Rax);
                    asm.vex(&vex::VMOVQ_IN, false, SCRATCH as u8, 0, r.into(), None);
                    SCRATCH.into()
                }
            };
            spread(asm, t, from, (size, signed), ty);
        }
        MathOp::Widen => asm.vex(&vex::VCVTPS2PD, ymm, t as u8, 0, lanes_operand(a), None),
        MathOp::Item(i) => {
            let size = if single { 4 } else { 8 };
            match a {
                // Read by itself where the row is kept.
                Loc::Stack(disp) => asm.v2(if single { &vex::VMOVSS } else { &vex::VMOVSD }, t, Mem::frame(disp).plus(i as i32 * size)),
                a => {
                    let mut x = in_lanes(asm, a, SCRATCH, ymm);
                    let (half, i) = (i as i32 * size / 16, i as i32 % (16 / size));
                    if half > 0 {
                        asm.vex(&vex::VEXTRACTF128, true, x as u8, 0, t.into(), Some(1));
                        x = t;
                    }
                    match (i, single) {
                        (0, _) if half > 0 => {}
                        (0, _) => lanes_into(asm, t, Loc::Xmm(x), false),
                        (i, true) => asm.vex(&vex::VPERMILPS, false, t as u8, 0, x.into(), Some(i as u8)),
                        (_, false) => asm.vex(&vex::VPERMILPD, false, t as u8, 0, x.into(), Some(1)),
                    }
                }
            }
            return write_xmm(asm, vreg_locs[dst], t);
        }
        // The same bits.
        MathOp::Extend => lanes_into(asm, t, a, ymm),
        MathOp::Single => {
            let wide = n == 4;
            asm.vex(&vex::VCVTPD2PS, wide, t as u8, 0, lanes_operand(a), None);
        }
        MathOp::Weave(upper) => {
            let v = match (single, upper) {
                (true, 0) => &vex::VUNPCKLPS,
                (true, _) => &vex::VUNPCKHPS,
                (false, 0) => &vex::VUNPCKLPD,
                (false, _) => &vex::VUNPCKHPD,
            };
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(v, ymm, t as u8, x as u8, lanes_operand(b), None);
        }
        MathOp::Pick(how) => {
            let x = in_lanes(asm, a, SCRATCH, ymm);
            let b = last_lanes(asm, b);
            asm.vex(if single { &vex::VSHUFPS } else { &vex::VSHUFPD }, ymm, t as u8, x as u8, b, Some(how));
        }
        MathOp::Sides(second) => {
            let x = in_lanes(asm, a, SCRATCH, ymm);
            asm.vex(&vex::VPERM2F128, true, t as u8, x as u8, lanes_operand(b), Some(if second == 1 { 0x31 } else { 0x20 }));
        }
        MathOp::Half(k) => {
            let bytes = ty.wide_bytes() as i32 / 2;
            match a {
                Loc::Stack(disp) if bytes == 16 => asm.v2(&vex::VMOVUPS, t, Mem::frame(disp).plus(k as i32 * bytes)),
                Loc::Stack(disp) => asm.v2(&vex::VMOVSD, t, Mem::frame(disp).plus(k as i32 * bytes)),
                a => {
                    let x = in_lanes(asm, a, SCRATCH, ymm);
                    match (k, ymm) {
                        (0, _) => lanes_into(asm, t, Loc::Xmm(x), false),
                        (_, true) => asm.vex(&vex::VEXTRACTF128, true, x as u8, 0, t.into(), Some(1)),
                        (_, false) => asm.v3(&vex::VMOVHLPS, t, x, x),
                    }
                }
            }
            return write_lanes(asm, vreg_locs[dst], t, false);
        }
        MathOp::Put(i) => {
            let v = in_xmm(asm, b, SECOND);
            let x = in_lanes(asm, a, SCRATCH, ymm);
            if single && !ymm {
                asm.vex(&vex::VINSERTPS, false, t as u8, x as u8, v.into(), Some(i << 4));
            } else {
                // In every place, and then taken from one.
                asm.vex(if single { &vex::VBROADCASTSS } else { &vex::VBROADCASTSD }, true, SECOND as u8, 0, v.into(), None);
                asm.vex(if single { &vex::VBLENDPS } else { &vex::VBLENDPD }, true, t as u8, x as u8, SECOND.into(), Some(1 << i));
            }
        }
        // The sign of each turned over, by a mask of nothing else.
        MathOp::Negate => {
            let m = if t == SCRATCH { SECOND } else { SCRATCH };
            asm.vex(&vex::VPCMPEQD, ymm, m as u8, m as u8, m.into(), None);
            let (shift, by) = if single { (&vex::VPSLLD, 31) } else { (&vex::VPSLLQ, 63) };
            asm.vex(shift, ymm, 6, m as u8, m.into(), Some(by));
            asm.vex(&vex::VXORPS, ymm, t as u8, m as u8, lanes_operand(a), None);
        }
        MathOp::Min | MathOp::Max => {
            let each = match (op == MathOp::Min, single) {
                (true, true) => &vex::VMINPS,
                (true, false) => &vex::VMINPD,
                (false, true) => &vex::VMAXPS,
                (false, false) => &vex::VMAXPD,
            };
            // Each way round, as `Math` does for one (`MathOp::Min`).
            lanes_into(asm, SECOND, a, ymm);
            let b_reg = in_lanes(asm, b, SCRATCH, ymm);
            asm.vex(each, ymm, SCRATCH as u8, b_reg as u8, SECOND.into(), None);
            asm.vex(each, ymm, SECOND as u8, SECOND as u8, lanes_operand(b), None);
            if op == MathOp::Min {
                asm.vex(&vex::VORPS, ymm, t as u8, SECOND as u8, SCRATCH.into(), None);
            } else if t != SCRATCH {
                // The sign of both, then the rest of either.
                asm.vex(&vex::VANDPS, ymm, t as u8, SECOND as u8, SCRATCH.into(), None);
                asm.vex(&vex::VORPS, ymm, SECOND as u8, SECOND as u8, SCRATCH.into(), None);
                rest_mask(asm, SCRATCH, single, ymm);
                asm.vex(&vex::VANDPS, ymm, SECOND as u8, SECOND as u8, SCRATCH.into(), None);
                asm.vex(&vex::VORPS, ymm, t as u8, t as u8, SECOND.into(), None);
            } else {
                // With the result in the frame, its home holds what a third register would.
                let Loc::Stack(disp) = vreg_locs[dst] else { unreachable!("a result has a register or a home") };
                let home = Mem::frame(disp);
                asm.vex(&vex::VMOVUPS_TO, ymm, SCRATCH as u8, 0, home.into(), None);
                asm.vex(&vex::VANDPS, ymm, SCRATCH as u8, SECOND as u8, SCRATCH.into(), None);
                asm.vex(&vex::VORPS, ymm, SECOND as u8, SECOND as u8, home.into(), None);
                asm.vex(&vex::VMOVUPS_TO, ymm, SCRATCH as u8, 0, home.into(), None);
                rest_mask(asm, SCRATCH, single, ymm);
                asm.vex(&vex::VANDPS, ymm, SECOND as u8, SECOND as u8, SCRATCH.into(), None);
                asm.vex(&vex::VORPS, ymm, SECOND as u8, SECOND as u8, home.into(), None);
                asm.vex(&vex::VMOVUPS_TO, ymm, SECOND as u8, 0, home.into(), None);
                return;
            }
        }
        MathOp::Sqrt => asm.vex(if single { &vex::VSQRTPS } else { &vex::VSQRTPD }, ymm, t as u8, 0, lanes_operand(a), None),
        MathOp::Abs => {
            let m = if t == SCRATCH { SECOND } else { SCRATCH };
            rest_mask(asm, m, single, ymm);
            asm.vex(&vex::VANDPS, ymm, t as u8, m as u8, lanes_operand(a), None);
        }
        MathOp::CopySign => {
            // The sign of the second in one scratch register, the rest of the first in the other.
            rest_mask(asm, SCRATCH, single, ymm);
            asm.vex(&vex::VANDNPS, ymm, SECOND as u8, SCRATCH as u8, lanes_operand(b), None);
            asm.vex(&vex::VANDPS, ymm, SCRATCH as u8, SCRATCH as u8, lanes_operand(a), None);
            asm.vex(&vex::VORPS, ymm, t as u8, SCRATCH as u8, SECOND.into(), None);
        }
        MathOp::Floor | MathOp::Ceil | MathOp::Trunc | MathOp::Even => {
            let how = match op {
                MathOp::Floor => vex::round::DOWN,
                MathOp::Ceil => vex::round::UP,
                MathOp::Trunc => vex::round::ZERO,
                _ => vex::round::EVEN,
            };
            asm.vex(if single { &vex::VROUNDPS } else { &vex::VROUNDPD }, ymm, t as u8, 0, lanes_operand(a), Some(how));
        }
        MathOp::Fma => {
            let (v132, v213, v231) =
                if single { (&vex::VFMADD132PS, &vex::VFMADD213PS, &vex::VFMADD231PS) } else { (&vex::VFMADD132PD, &vex::VFMADD213PD, &vex::VFMADD231PD) };
            let is = |l: Loc| matches!(l, Loc::Xmm(x) if x == t);
            // As `Math` does for one: over whichever of the three the result's register holds, so that
            // of NaNs the same one's bits come out.
            if is(a) && !is(c) {
                // a = a * b + c
                let c = in_lanes(asm, c, SCRATCH, ymm);
                let b = last_lanes(asm, b);
                asm.vex(v132, ymm, t as u8, c as u8, b, None);
            } else if is(b) && !is(c) {
                // b = a * b + c
                let a = in_lanes(asm, a, SCRATCH, ymm);
                asm.vex(v213, ymm, t as u8, a as u8, lanes_operand(c), None);
            } else {
                // c = a * b + c
                lanes_into(asm, t, c, ymm);
                let a = in_lanes(asm, a, if t == SCRATCH { SECOND } else { SCRATCH }, ymm);
                let b = last_lanes(asm, b);
                asm.vex(v231, ymm, t as u8, a as u8, b, None);
            }
        }
        _ => unreachable!("{op:?} is not worked on lanes"),
    }
    write_lanes(asm, vreg_locs[dst], t, ymm);
}

fn emit_instr(
    asm: &mut Asm,
    folded_mem: Option<Mem>,
    ins: &Instr,
    slot_disps: &[i32],
    vreg_locs: &[Loc],
    made: &[Made],
    vreg_types: &[IrTy],
    externs: &[IrExtern],
    thread_locals: &[bool],
    relocs: &mut Vec<Reloc>,
    internal_calls: &mut Vec<(usize, FnId)>,
) {
    // A value with no location has no code at its definition; each use produces it.
    if let Instr::ConstInt { dst, .. } | Instr::ConstFloat { dst, .. } | Instr::SlotAddr { dst, .. } | Instr::AddImm { dst, .. } = ins
        && matches!(vreg_locs[*dst], Loc::FrameAddr(_) | Loc::Imm(_) | Loc::Float(_)) {
            return;
        }
    match ins {
        // Recorded by the caller as a line mark; it has no code.
        Instr::Pos { .. } => {}
        // Taken out by `crate::wide`; it has no code.
        Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } => {}
        Instr::WideLoad { .. } | Instr::WideStore { .. } | Instr::LoadWhere { .. } | Instr::StoreWhere { .. } | Instr::WideOp { .. } | Instr::WideMath { .. } | Instr::Splat { .. } | Instr::Shuffle { .. } | Instr::WideSelect { .. } | Instr::WideMask { .. } => {
            emit_wide(asm, folded_mem, ins, vreg_locs, vreg_types)
        }
        // Between a comparison and what reads its flags, a 0 is written with no `xor`.
        Instr::ConstInt { dst, val: 0 } if asm.flags.is_some() => match vreg_locs[*dst] {
            Loc::Reg(r) => asm.mov_zero_keep_flags(r),
            loc => {
                asm.mov_zero_keep_flags(Reg::Rax);
                write_vreg(asm, loc, Reg::Rax);
            }
        },
        Instr::ConstInt { dst, val } => match vreg_locs[*dst] {
            Loc::Reg(r) => asm.mov_ri64(r, *val),
            loc => {
                asm.mov_ri64(Reg::Rax, *val);
                write_vreg(asm, loc, Reg::Rax);
            }
        },
        // Of more than one value, or it would have been read where it is used.
        Instr::ConstFloat { dst, val } => {
            let c = if vreg_types[*dst] == IrTy::F32 { FloatConst::F32((*val as f32).to_bits()) } else { FloatConst::F64(val.to_bits()) };
            let x = result_xmm(vreg_locs[*dst]);
            read_xmm(asm, x, Loc::Float(c));
            write_xmm(asm, vreg_locs[*dst], x);
        }
        Instr::Copy { dst, src } if matches!(vreg_types[*dst], IrTy::Wide { .. }) => {
            let ymm = vreg_types[*dst].ymm();
            let x = in_lanes(asm, vreg_locs[*src], SCRATCH, ymm);
            match vreg_locs[*dst] { Loc::Xmm(d) => lanes_into(asm, d, Loc::Xmm(x), ymm), _ => write_lanes(asm, vreg_locs[*dst], x, ymm) }
        }
        Instr::Copy { dst, src } => match (vreg_locs[*dst], vreg_locs[*src]) {
            (Loc::Reg(d), s @ (Loc::FrameAddr(_) | Loc::Imm(_))) => read_vreg(asm, d, s),
            (d, s @ (Loc::FrameAddr(_) | Loc::Imm(_))) => {
                read_vreg(asm, Reg::Rax, s);
                write_vreg(asm, d, Reg::Rax);
            }
            (d, s @ Loc::Float(_)) => {
                let x = result_xmm(d);
                read_xmm(asm, x, s);
                write_xmm(asm, d, x);
            }
            (Loc::FrameAddr(_) | Loc::Imm(_) | Loc::Float(_) | Loc::Loaded | Loc::Passed, _) | (_, Loc::Loaded | Loc::Passed) => {
                unreachable!("copy into a value that has no location")
            }
            (Loc::Reg(d), Loc::Reg(s)) => asm.mov_rr(d, s),
            (Loc::Reg(d), Loc::Stack(sd)) => asm.load_rbp(d, sd),
            (Loc::Stack(dd), Loc::Reg(s)) => asm.store_rbp(dd, s),
            (Loc::Xmm(d), Loc::Xmm(s)) => asm.copy_xmm(d, s),
            (Loc::Xmm(d), Loc::Stack(sd)) => asm.v2(&vex::VMOVSD, d, Mem::frame(sd)),
            (Loc::Stack(dd), Loc::Xmm(s)) => asm.vstore(&vex::VMOVSD_TO, Mem::frame(dd), s),
            (Loc::Reg(d), Loc::Xmm(s)) => asm.vout(&vex::VMOVQ_OUT, d, s),
            (Loc::Xmm(d), Loc::Reg(s)) => asm.v2(&vex::VMOVQ_IN, d, s),
            (Loc::Stack(dd), Loc::Stack(sd)) => {
                if dd == sd {
                } else if vreg_types[*dst].is_float() {
                    asm.v2(&vex::VMOVSD, SCRATCH, Mem::frame(sd));
                    asm.vstore(&vex::VMOVSD_TO, Mem::frame(dd), SCRATCH);
                } else {
                    asm.load_rbp(Reg::Rax, sd);
                    asm.store_rbp(dd, Reg::Rax);
                }
            }
        },
        Instr::StringAddr { dst, str_id } => {
            let target_r = result_reg(vreg_locs[*dst]);
            let off = asm.lea_rip_rel32(target_r);
            relocs.push(Reloc {
                offset: off,
                kind: RelocKind::StringAddr(*str_id),
            });
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::GlobalAddr { dst, global_id } if thread_locals.get(*global_id).copied().unwrap_or(false) => {
            // This thread's copy: its TLS block (the thread's TLS array, `gs:[0x58]`, at the
            // module's index), plus the variable's offset in the template.
            let target_r = result_reg(vreg_locs[*dst]);
            let (index_off, offset_off) = asm.tls_addr(target_r);
            relocs.push(Reloc { offset: index_off, kind: RelocKind::TlsIndex });
            relocs.push(Reloc { offset: offset_off, kind: RelocKind::TlsOffset(*global_id) });
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::GlobalAddr { dst, global_id } => {
            let target_r = result_reg(vreg_locs[*dst]);
            let off = asm.lea_rip_rel32(target_r);
            relocs.push(Reloc {
                offset: off,
                kind: RelocKind::GlobalAddr(*global_id),
            });
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::FnAddr { dst, fn_id } => {
            let target_r = result_reg(vreg_locs[*dst]);
            let off = asm.lea_rip_rel32(target_r);
            internal_calls.push((off, *fn_id));
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::ExternAddr { dst, extern_id } => {
            // A DLL function's address is read from its import table entry; one in another
            // object file is the function itself. The relocation is the one a call uses.
            let target_r = result_reg(vreg_locs[*dst]);
            let off = if externs[*extern_id].dll == "obj" {
                asm.lea_rip_rel32(target_r)
            } else {
                asm.load_rip_rel32(target_r)
            };
            relocs.push(Reloc { offset: off, kind: RelocKind::CallExtern(*extern_id) });
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::SlotAddr { dst, slot } => match vreg_locs[*dst] {
            Loc::Reg(r) => asm.lea_rbp_disp(r, slot_disps[*slot]),
            loc => {
                asm.lea_rbp_disp(Reg::Rax, slot_disps[*slot]);
                write_vreg(asm, loc, Reg::Rax);
            }
        },
        Instr::Load {
            dst,
            addr,
            size,
            signed,
        } => {
            let mem = if let Some(m) = folded_mem { m } else { addr_mem(asm, vreg_locs[*addr], Reg::R11) };
            if matches!(vreg_locs[*dst], Loc::Loaded) {
                asm.loaded = Some(mem);
                asm.loaded_byte = *size == MemSize::B1;
                return;
            }
            if *size == MemSize::F64 {
                match vreg_locs[*dst] {
                    Loc::Xmm(x) => asm.v2(&vex::VMOVSD, x, mem),
                    Loc::Stack(disp) => {
                        asm.v2(&vex::VMOVSD, SCRATCH, mem);
                        asm.vstore(&vex::VMOVSD_TO, Mem::frame(disp), SCRATCH);
                    }
                    Loc::Reg(r) => asm.load64(r, mem),
                    _ => {
                        unreachable!("load into a value that has no location")
                    }
                }
            } else if *size == MemSize::F32 {
                match vreg_locs[*dst] {
                    Loc::Xmm(x) => asm.v2(&vex::VMOVSS, x, mem),
                    Loc::Stack(disp) => {
                        asm.v2(&vex::VMOVSS, SCRATCH, mem);
                        asm.vstore(&vex::VMOVSD_TO, Mem::frame(disp), SCRATCH);
                    }
                    Loc::Reg(r) => asm.load32_u(r, mem),
                    _ => {
                        unreachable!("load into a value that has no location")
                    }
                }
            } else {
                let dst_reg = result_reg(vreg_locs[*dst]);
                match size {
                    MemSize::Row { .. } => unreachable!("a row is read and written by `WideLoad` and `WideStore`"),
                    MemSize::B1 => {
                        if *signed {
                            asm.load8_s(dst_reg, mem);
                        } else {
                            asm.load8_u(dst_reg, mem);
                        }
                    }
                    MemSize::B2 => {
                        if *signed {
                            asm.load16_s(dst_reg, mem);
                        } else {
                            asm.load16_u(dst_reg, mem);
                        }
                    }
                    MemSize::B4 | MemSize::F32 => {
                        if *signed {
                            asm.load32_s(dst_reg, mem);
                        } else {
                            asm.load32_u(dst_reg, mem);
                        }
                    }
                    MemSize::B8 | MemSize::F64 => {
                        asm.load64(dst_reg, mem);
                    }
                }
                finish(asm, vreg_locs[*dst], Reg::Rax);
            }
        }
        Instr::Store { addr, val, size } => {
            let mem = if let Some(m) = folded_mem { m } else { addr_mem(asm, vreg_locs[*addr], Reg::R11) };
            // A constant is written straight into the store.
            if let Loc::Float(c) = vreg_locs[*val]
                && let Some((bytes, bits)) = c.stored()
            {
                asm.store_imm(mem, bytes, bits);
                return;
            }
            if let Loc::Imm(v) = vreg_locs[*val] {
                let bytes = match size {
                    MemSize::B1 => 1,
                    MemSize::B2 => 2,
                    MemSize::B4 => 4,
                    MemSize::B8 => 8,
                    _ => 0,
                };
                if bytes != 0 && i32::try_from(v).is_ok() {
                    asm.store_imm(mem, bytes, v as i32);
                    return;
                }
            }
            if *size == MemSize::F64 {
                match vreg_locs[*val] {
                    Loc::Xmm(x) => asm.vstore(&vex::VMOVSD_TO, mem, x),
                    loc => {
                        read_xmm(asm, SCRATCH, loc);
                        asm.vstore(&vex::VMOVSD_TO, mem, SCRATCH);
                    }
                }
            } else if *size == MemSize::F32 {
                match vreg_locs[*val] {
                    Loc::Xmm(x) => asm.vstore(&vex::VMOVSS_TO, mem, x),
                    loc => {
                        read_xmm(asm, SCRATCH, loc);
                        asm.vstore(&vex::VMOVSS_TO, mem, SCRATCH);
                    }
                }
            } else {
                let val_reg = in_reg(asm, vreg_locs[*val], Reg::Rax);
                if folded_mem.is_some() {
                    still_there(asm, mem);
                }
                match size {
                    MemSize::B1 => asm.store8(mem, val_reg),
                    MemSize::B2 => asm.store16(mem, val_reg),
                    MemSize::B4 | MemSize::F32 => asm.store32(mem, val_reg),
                    MemSize::B8 | MemSize::F64 => asm.store64(mem, val_reg),
                    MemSize::Row { .. } => unreachable!("a row is read and written by `WideLoad` and `WideStore`"),
                }
            }
        }
        Instr::MemCopy { dst, src, size, over, by_32 } => {
            if *size == 0 {
                return;
            }
            let (mut to, mut from) = (addr_mem(asm, vreg_locs[*dst], Reg::R10), addr_mem(asm, vreg_locs[*src], Reg::R11));
            let mut left = *size;
            if *over && left <= READ_FIRST {
                copy_held(asm, to, from, left, *by_32);
                return;
            }
            let backwards = over.then(|| {
                let from_the_back = copy_backwards(asm, to, from, left, *by_32);
                (to, from) = (Mem::at(Reg::R10, 0), Mem::at(Reg::R11, 0));
                from_the_back
            });
            if left > INLINE_BLOCK_BYTES {
                // A loop of 32 bytes a step, counted in RCX, then what is left from where it
                // stopped. (Eight bytes a step made a 208-byte record cost 26 trips round the loop.)
                asm.lea(Reg::R10, to);
                asm.lea(Reg::R11, from);
                (to, from) = (Mem::at(Reg::R10, 0), Mem::at(Reg::R11, 0));
                asm.mov_ri64(Reg::Rcx, (left / 32) as i64);
                let loop_top = asm.pos();
                for_each_chunk(32, *by_32, |at, chunk| copy_row(asm, to.plus(at), from.plus(at), chunk));
                asm.add_ri32(Reg::R10, 32);
                asm.add_ri32(Reg::R11, 32);
                asm.sub_ri32(Reg::Rcx, 1);
                let j = asm.jcc_rel32(Cond::Ne);
                asm.patch_rel32(j, loop_top);
                left %= 32;
            }
            for_each_chunk(left, *by_32, |at, chunk| {
                if chunk >= 16 {
                    copy_row(asm, to.plus(at), from.plus(at), chunk);
                } else {
                    asm.load_at(chunk, Reg::Rax, from.plus(at));
                    asm.store_at(chunk, to.plus(at), Reg::Rax);
                }
            });
            if let Some(done) = backwards {
                let here = asm.pos();
                asm.patch_rel32(done, here);
            }
        }
        Instr::MemZero { dst, size } => {
            if *size == 0 {
                return;
            }
            let mut to = addr_mem(asm, vreg_locs[*dst], Reg::R10);
            let mut left = *size;
            if left >= 16 {
                asm.zero_xmm(SCRATCH);
            }
            if left > INLINE_BLOCK_BYTES {
                // As for a copy.
                asm.lea(Reg::R10, to);
                to = Mem::at(Reg::R10, 0);
                asm.mov_ri64(Reg::Rcx, (left / 32) as i64);
                let loop_top = asm.pos();
                asm.vstore(&vex::VMOVUPS_TO, to, SCRATCH);
                asm.vstore(&vex::VMOVUPS_TO, to.plus(16), SCRATCH);
                asm.add_ri32(Reg::R10, 32);
                asm.sub_ri32(Reg::Rcx, 1);
                let j = asm.jcc_rel32(Cond::Ne);
                asm.patch_rel32(j, loop_top);
                left %= 32;
            }
            if left % 16 != 0 {
                asm.mov_ri64(Reg::Rax, 0);
            }
            for_each_chunk(left, false, |at, chunk| {
                if chunk == 16 {
                    asm.vstore(&vex::VMOVUPS_TO, to.plus(at), SCRATCH);
                } else {
                    asm.store_at(chunk, to.plus(at), Reg::Rax);
                }
            });
        }
        Instr::AddImm { dst, src, imm } => {
            let imm = &i32::try_from(*imm).expect("what is added to an address or a count has 32 bits");
            let target_r = result_reg(vreg_locs[*dst]);
            if let Loc::Reg(src_r) = vreg_locs[*src] {
                if src_r != target_r && *imm != 0 {
                    asm.lea_reg_disp(target_r, src_r, *imm);
                } else {
                    if src_r != target_r {
                        asm.mov_rr(target_r, src_r);
                    }
                    if *imm != 0 {
                        asm.add_ri32(target_r, *imm);
                    }
                }
            } else {
                read_vreg(asm, target_r, vreg_locs[*src]);
                if *imm != 0 {
                    asm.add_ri32(target_r, *imm);
                }
            }
            finish(asm, vreg_locs[*dst], Reg::Rax);
            if matches!((vreg_locs[*src], vreg_locs[*dst]), (Loc::Reg(from), Loc::Reg(to)) if from == to && *imm != 0) {
                asm.stepped = Some((asm.pos(), target_r));
            }
        }
        Instr::MulImm { dst, src, imm } => {
            let src_r = in_reg(asm, vreg_locs[*src], Reg::Rax);
            let target_r = result_reg(vreg_locs[*dst]);
            match *imm {
                // `x + x * 2`, `* 4` or `* 8`: one cycle where `imul` takes three, on the path a
                // loop's next turn waits for (`x * 3 + 1`, PERFORMANCE.md 49).
                3 | 5 | 9 => asm.lea(target_r, Mem::indexed(src_r, src_r, (*imm - 1).trailing_zeros() as u8, 0)),
                imm => asm.imul_rri(target_r, src_r, imm),
            }
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::DivImm { dst, src, divisor, signed, rem } => {
            read_vreg(asm, Reg::R11, vreg_locs[*src]);
            let out = if *signed {
                emit_signed_div_imm(asm, *divisor, *rem)
            } else {
                emit_unsigned_div_imm(asm, *divisor as u64, *rem)
            };
            write_vreg(asm, vreg_locs[*dst], out);
        }
        Instr::ShlImm { dst, src, shift } => {
            let target_r = result_reg(vreg_locs[*dst]);
            read_vreg(asm, target_r, vreg_locs[*src]);
            if *shift != 0 {
                asm.shl_imm8(target_r, *shift);
            }
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::ShrImm {
            dst,
            src,
            shift,
            signed,
        } => {
            let target_r = result_reg(vreg_locs[*dst]);
            read_vreg(asm, target_r, vreg_locs[*src]);
            if *shift != 0 {
                if *signed {
                    asm.sar_imm8(target_r, *shift);
                } else {
                    asm.shr_imm8(target_r, *shift);
                }
            }
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::Math { dst, op, args, .. } if op.asks() => {
            let [a, b, _] = args.map(|v| vreg_locs[v]);
            if !std::mem::take(&mut asm.answered) {
                match op {
                    MathOp::SubOver => {
                        let a = in_reg(asm, a, Reg::Rax);
                        let b = in_reg(asm, b, Reg::R11);
                        asm.cmp_rr(a, b);
                    }
                    MathOp::MulOverUnsigned => {
                        read_vreg(asm, Reg::Rax, a);
                        let b = in_reg(asm, b, Reg::R11);
                        asm.mul_r(b);
                    }
                    _ => {
                        read_vreg(asm, Reg::Rax, a);
                        let b = in_reg(asm, b, Reg::R11);
                        asm.op_rr(if *op == MathOp::AddOver { OpRm::Add } else { OpRm::Imul }, Reg::Rax, b);
                    }
                }
            }
            let flags = Flags { cc: Cond::O, nan: OrNan::Settled };
            match made[*dst] {
                Made::Flags => asm.flags = Some(flags),
                _ => write_bool(asm, flags, vreg_locs[*dst]),
            }
        }
        Instr::Math { dst, op, args, ty } => emit_math(asm, *op, args.map(|v| vreg_locs[v]), vreg_locs[*dst], *ty),
        Instr::UnOp { dst, op, src, ty } => match (ty, op) {
            (IrTy::I64, UnaryOp::Neg) => {
                let target_r = result_reg(vreg_locs[*dst]);
                read_vreg(asm, target_r, vreg_locs[*src]);
                asm.neg_r(target_r);
                finish(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::I64, UnaryOp::BitNot) => {
                let target_r = result_reg(vreg_locs[*dst]);
                read_vreg(asm, target_r, vreg_locs[*src]);
                asm.not_r(target_r);
                finish(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::I64, UnaryOp::Not) => {
                let from = in_reg(asm, vreg_locs[*src], Reg::Rax);
                asm.test_rr(from, from);
                write_bool(asm, Flags { cc: Cond::E, nan: OrNan::Settled }, vreg_locs[*dst]);
            }
            (IrTy::F32 | IrTy::F64, UnaryOp::Neg) => {
                // The sign turned over, and nothing else: a NaN's too.
                let sign = asm.constants.id(if *ty == IrTy::F32 { Constant::f32x4(1 << 31) } else { Constant::f64x2(1 << 63) });
                let dst_x = result_xmm(vreg_locs[*dst]);
                let src_x = in_xmm(asm, vreg_locs[*src], dst_x);
                asm.v3(&vex::VXORPS, dst_x, src_x, Mem::constant(sign));
                write_xmm(asm, vreg_locs[*dst], dst_x);
            }
            _ => unreachable!(),
        },
        Instr::BinOp {
            dst,
            op,
            lhs,
            rhs,
            ty,
            signed,
        } => match ty {
            IrTy::Wide { .. } => unreachable!("lanes are worked by `WideOp`"),
            _ if cmp_op_to_cond(*op, *signed).is_some() => match made[*dst] {
                // The choice does it.
                Made::Lesser | Made::Greater => {}
                Made::Mask { inverted } => {
                    let (first, second) = in_order(*op, *lhs, *rhs, vreg_locs);
                    let a = in_xmm(asm, first, SCRATCH);
                    let b = float_operand(asm, second);
                    let v = if *ty == IrTy::F32 { &vex::VCMPSS } else { &vex::VCMPSD };
                    asm.vex(v, false, SCRATCH as u8, a as u8, b, Some(predicate(*op, inverted)));
                }
                passed => {
                    let flags = set_flags(asm, *op, *lhs, *rhs, *ty, *signed, vreg_locs, made);
                    if passed == Made::Flags {
                        asm.flags = Some(flags);
                    } else {
                        write_bool(asm, flags, vreg_locs[*dst]);
                    }
                }
            },
            // The flags are set by the bits the two share, for the comparison with 0 that follows.
            _ if made[*dst] == Made::Tested => {
                let (a, b) = if matches!(vreg_locs[*lhs], Loc::Imm(_)) { (*rhs, *lhs) } else { (*lhs, *rhs) };
                let a = in_reg(asm, vreg_locs[a], Reg::Rax);
                match made[b] {
                    Made::Small(n) => asm.test_ri(a, n),
                    _ => {
                        let b = in_reg(asm, vreg_locs[b], Reg::R11);
                        asm.test_rr(a, b);
                    }
                }
            }
            IrTy::I64 => {
                let d = vreg_locs[*dst];
                let (mut l, mut r) = (vreg_locs[*lhs], vreg_locs[*rhs]);
                if matches!(l, Loc::Loaded) && cmp_op_to_cond(*op, *signed).is_none() {
                    std::mem::swap(&mut l, &mut r);
                }
                let as_reg = |loc: Loc| if let Loc::Reg(x) = loc { Some(x) } else { None };
                let (d_reg, l_reg, r_reg) = (as_reg(d), as_reg(l), as_reg(r));
                // The result is produced in its own register when it has one. That register
                // may also hold either operand, so each case below reads before it writes.
                let t = d_reg.unwrap_or(Reg::Rax);
                match op {
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor => {
                        // Where the right operand is in memory, unless the result's register is
                        // part of its address: that is loaded over it, and is then the operand.
                        let mut r_reg = r_reg;
                        let m = if matches!(r, Loc::Loaded) { Some(take_loaded(asm)) } else { None };
                        let m = m.filter(|m| {
                            let over = l_reg != Some(t) && (m.base == t || m.index.is_some_and(|(i, _)| i == t));
                            if over {
                                asm.load64(t, *m);
                                r_reg = Some(t);
                            }
                            !over
                        });
                        let named = match op {
                            BinaryOp::Add => OpRm::Add,
                            BinaryOp::Sub => OpRm::Sub,
                            BinaryOp::Mul => OpRm::Imul,
                            BinaryOp::BitAnd => OpRm::And,
                            BinaryOp::BitOr => OpRm::Or,
                            _ => OpRm::Xor,
                        };
                        // `t` worked on by `other`, a small constant written into the instruction.
                        let by = |asm: &mut Asm, named: OpRm, other: Loc| match other {
                            Loc::Imm(v) if i32::try_from(v).is_ok() => asm.op_ri(named, t, v as i32),
                            other => {
                                let other = in_reg(asm, other, Reg::R11);
                                asm.op_rr(named, t, other);
                            }
                        };
                        if let Some(m) = m {
                            debug_assert!(l_reg == Some(t) || registers_of(m) & regalloc::general(t) == 0);
                            read_vreg(asm, t, l);
                            asm.op_rm(named, t, m);
                        } else if r_reg == Some(t) && l_reg != Some(t) {
                            // The right operand already sits in the result register, so the left one
                            // cannot be moved in first. `l - r` is `-r + l`.
                            if named == OpRm::Sub {
                                asm.neg_r(t);
                                by(asm, OpRm::Add, l);
                            } else {
                                by(asm, named, l);
                            }
                        } else if let (OpRm::Add, Some(a), Some(b)) = (named, l_reg, r_reg)
                            && a != t
                        {
                            // One instruction for a move and an addition. With RBP's or R13's low
                            // bits as its base it would need a displacement, which makes it slow.
                            let (base, index) = if a.low3() == 5 { (b, a) } else { (a, b) };
                            asm.lea(t, Mem::indexed(base, index, 0, 0));
                        } else {
                            read_vreg(asm, t, l);
                            by(asm, named, r);
                        }
                        finish(asm, d, Reg::Rax);
                    }
                    BinaryOp::Div | BinaryOp::Mod => {
                        read_vreg(asm, Reg::Rax, l);
                        let other = in_reg(asm, r, Reg::R11);
                        // Two numbers below 2^32, as most that are divided are, take the
                        // 32-bit divide, which on processors before Ice Lake is a third of the
                        // 64-bit one's time; one test, when the program runs, tells (BUG 337).
                        // It leaves RDX zero, as that divide wants it, and both results come
                        // out with their high halves zero. Signed numbers that pass the test
                        // are neither negative, so the unsigned divide is theirs too.
                        let short_or = |asm: &mut Asm, wide: &dyn Fn(&mut Asm)| {
                            asm.mov_rr(Reg::Rdx, Reg::Rax);
                            asm.or_rr(Reg::Rdx, other);
                            asm.shr_imm8(Reg::Rdx, 32);
                            let long = asm.jcc_rel32(Cond::Ne);
                            asm.div_r32(other);
                            let done = asm.jmp_rel32();
                            asm.patch_rel32(long, asm.pos());
                            wide(asm);
                            asm.patch_rel32(done, asm.pos());
                        };
                        if *signed {
                            // `idiv` faults when the quotient does not fit, which is the lowest
                            // value divided by -1. That case has an answer: the remainder is 0,
                            // and the quotient wraps round to the lowest value, as the optimizer
                            // also folds it. A divisor of -1 is therefore done without `idiv`:
                            // the remainder is 0 and the quotient the negation.
                            let by_minus_one = |asm: &mut Asm| {
                                if *op == BinaryOp::Mod {
                                    asm.xor_rr(Reg::Rdx, Reg::Rdx);
                                } else {
                                    asm.neg_r(Reg::Rax);
                                }
                            };
                            match r {
                                Loc::Imm(-1) => by_minus_one(asm),
                                Loc::Imm(_) => {
                                    asm.cqo();
                                    asm.idiv_r(other);
                                }
                                _ => {
                                    asm.cmp_ri32(other, -1);
                                    let divide = asm.jcc_rel32(Cond::Ne);
                                    by_minus_one(asm);
                                    let done = asm.jmp_rel32();
                                    asm.patch_rel32(divide, asm.pos());
                                    short_or(asm, &|asm| {
                                        asm.cqo();
                                        asm.idiv_r(other);
                                    });
                                    asm.patch_rel32(done, asm.pos());
                                }
                            }
                        } else {
                            short_or(asm, &|asm| {
                                asm.xor_rr(Reg::Rdx, Reg::Rdx);
                                asm.div_r(other);
                            });
                        }
                        write_vreg(asm, d, if *op == BinaryOp::Mod { Reg::Rdx } else { Reg::Rax });
                    }
                    BinaryOp::Rotl64 | BinaryOp::Rotr64 | BinaryOp::Rotl32 | BinaryOp::Rotr32 => {
                        let left = matches!(op, BinaryOp::Rotl64 | BinaryOp::Rotl32);
                        let wide = matches!(op, BinaryOp::Rotl64 | BinaryOp::Rotr64);
                        // Whether or not it has a register too.
                        if let Made::Small(n) = made[*rhs] {
                            let value = in_reg(asm, l, t);
                            if value == t {
                                asm.rot_imm8(t, left, wide, n as u8);
                            } else {
                                // What is turned stays where it is.
                                let most = if wide { 63 } else { 31 };
                                let n = n as u8 & most;
                                asm.rorx(t, value, wide, if left { n.wrapping_neg() & most } else { n });
                            }
                        } else {
                            read_vreg(asm, Reg::Rcx, r);
                            read_vreg(asm, t, l);
                            asm.rot_cl(t, left, wide);
                        }
                        finish(asm, d, Reg::Rax);
                    }
                    BinaryOp::Shl | BinaryOp::Shr => {
                        let value = in_reg(asm, l, Reg::Rax);
                        let count = in_reg(asm, r, Reg::R11);
                        let v = match (op, *signed) {
                            (BinaryOp::Shl, _) => &vex::SHLX,
                            (_, true) => &vex::SARX,
                            (_, false) => &vex::SHRX,
                        };
                        asm.vcount(v, t, value, count);
                        finish(asm, d, Reg::Rax);
                    }
                    BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => unreachable!("written above"),
                    BinaryOp::And | BinaryOp::Or => unreachable!(),
                }
            }
            IrTy::F32 | IrTy::F64 => {
                let is_f32 = *ty == IrTy::F32;
                match op {
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                        let v = match (is_f32, op) {
                            (true, BinaryOp::Add) => &vex::VADDSS,
                            (true, BinaryOp::Sub) => &vex::VSUBSS,
                            (true, BinaryOp::Mul) => &vex::VMULSS,
                            (true, BinaryOp::Div) => &vex::VDIVSS,
                            (false, BinaryOp::Add) => &vex::VADDSD,
                            (false, BinaryOp::Sub) => &vex::VSUBSD,
                            (false, BinaryOp::Mul) => &vex::VMULSD,
                            (false, BinaryOp::Div) => &vex::VDIVSD,
                            _ => unreachable!(),
                        };
                        let dst_x = result_xmm(vreg_locs[*dst]);
                        // The left operand comes first: of two NaNs its is the one given. With a
                        // constant that is not one, either may, and the constant goes last.
                        let (mut l, mut r) = (vreg_locs[*lhs], vreg_locs[*rhs]);
                        if matches!(op, BinaryOp::Add | BinaryOp::Mul) && matches!(l, Loc::Float(c) if !c.is_nan()) {
                            std::mem::swap(&mut l, &mut r);
                        }
                        // A constant still on the left is read into the result's register, which the
                        // right operand is in only where it is the same value
                        // (`regalloc::read_after_result`).
                        let apart = matches!(l, Loc::Float(_)) && !matches!(r, Loc::Xmm(x) if x == dst_x);
                        let a = in_xmm(asm, l, if apart { dst_x } else { SCRATCH });
                        let b = float_operand(asm, r);
                        asm.v3(v, dst_x, a, b);
                        write_xmm(asm, vreg_locs[*dst], dst_x);
                    }
                    _ => unreachable!(),
                }
            }
        },
        Instr::Select { dst, cond, yes, no } if vreg_types[*dst].is_float() => {
            let single = vreg_types[*dst] == IrTy::F32;
            let dst_x = result_xmm(vreg_locs[*dst]);
            let (yes, no) = (vreg_locs[*yes], vreg_locs[*no]);
            match made[*cond] {
                // `a < b` gives `a` where it holds and `b` where it does not, a NaN's place and two
                // zeros among them: what the instruction gives.
                Made::Lesser | Made::Greater => {
                    let a = in_xmm(asm, yes, SCRATCH);
                    let b = float_operand(asm, no);
                    let v = match (made[*cond], single) {
                        (Made::Lesser, true) => &vex::VMINSS,
                        (Made::Lesser, false) => &vex::VMINSD,
                        (_, true) => &vex::VMAXSS,
                        (_, false) => &vex::VMAXSD,
                    };
                    asm.v3(v, dst_x, a, b);
                }
                Made::Mask { inverted } => {
                    let (holds, else_) = if inverted { (no, yes) } else { (yes, no) };
                    // The one taken where the mask is not set is in a register. A constant is read
                    // into the result's, `holds` being one too; with the result in the frame, where
                    // the mask is in what would be its register, the second scratch register is free.
                    let constant = matches!(else_, Loc::Float(_)) && dst_x != SCRATCH;
                    let a = in_xmm(asm, else_, if constant { dst_x } else { SECOND });
                    let b = float_operand(asm, holds);
                    asm.vex(if single { &vex::VBLENDVPS } else { &vex::VBLENDVPD }, false, dst_x as u8, a as u8, b, Some((SCRATCH as u8) << 4));
                }
                other => unreachable!("a float chosen by {other:?}"),
            }
            write_xmm(asm, vreg_locs[*dst], dst_x);
        }
        Instr::Select { dst, cond, yes, no } => {
            let flags = match made[*cond] {
                // Left there for the next that reads them.
                Made::Flags => asm.flags.expect("the comparison just before"),
                _ => {
                    let c = in_reg(asm, vreg_locs[*cond], Reg::Rax);
                    asm.test_rr(c, c);
                    Flags { cc: Cond::Ne, nan: OrNan::Settled }
                }
            };
            let t = result_reg(vreg_locs[*dst]);
            let (yes, no) = (vreg_locs[*yes], vreg_locs[*no]);
            let in_t = |l: Loc| matches!(l, Loc::Reg(r) if r == t);
            // One is put in place and the other moved over it, on one condition or on either of two.
            // No move changes the flags.
            let (first, over, when) = match flags.nan {
                OrNan::Never => (yes, no, [Some(flags.cc.invert()), Some(Cond::P)]),
                OrNan::Always => (no, yes, [Some(flags.cc), Some(Cond::P)]),
                OrNan::Settled if in_t(yes) => (yes, no, [Some(flags.cc.invert()), None]),
                OrNan::Settled => (no, yes, [Some(flags.cc), None]),
            };
            let into = if in_t(over) && !in_t(first) { Reg::R11 } else { t };
            read_vreg(asm, into, first);
            let over = match over {
                Loc::Stack(disp) => Err(Mem::frame(disp)),
                // `into` is R11 only where this is a register.
                over => Ok(in_reg(asm, over, Reg::R11)),
            };
            for cc in when.into_iter().flatten() {
                match over {
                    Ok(r) => asm.cmov_rr(cc, into, r),
                    Err(m) => asm.cmov_rm(cc, into, m),
                }
            }
            if into != t {
                asm.mov_rr(t, into);
            }
            finish(asm, vreg_locs[*dst], t);
        }
        Instr::IntToFloat { dst, src, signed } => {
            let is_f32 = vreg_types[*dst] == IrTy::F32;
            let src_r = in_reg(asm, vreg_locs[*src], Reg::Rax);
            let dst_x = result_xmm(vreg_locs[*dst]);
            let convert = |asm: &mut Asm, from: Reg| {
                let upper = asm.never_written.unwrap_or_else(|| {
                    asm.zero_xmm(dst_x);
                    dst_x
                });
                asm.v3(if is_f32 { &vex::VCVTSI2SS } else { &vex::VCVTSI2SD }, dst_x, upper, from);
            };
            if *signed {
                convert(asm, src_r);
            } else {
                // The machine conversion reads its operand as signed. An unsigned value with
                // the top bit set is halved first, keeping the bit shifted out so that the
                // rounding still comes out right, converted, and then doubled.
                asm.cmp_ri32(src_r, 0);
                let top_bit_set = asm.jcc_rel32(Cond::L);
                convert(asm, src_r);
                let done = asm.jmp_rel32();
                asm.patch_rel32(top_bit_set, asm.pos());
                asm.mov_ri64(Reg::R11, 1);
                asm.and_rr(Reg::R11, src_r);
                if src_r != Reg::Rax {
                    asm.mov_rr(Reg::Rax, src_r);
                }
                asm.shr_imm8(Reg::Rax, 1);
                asm.or_rr(Reg::Rax, Reg::R11);
                convert(asm, Reg::Rax);
                asm.v3(if is_f32 { &vex::VADDSS } else { &vex::VADDSD }, dst_x, dst_x, dst_x);
                asm.patch_rel32(done, asm.pos());
            }
            write_xmm(asm, vreg_locs[*dst], dst_x);
        }
        Instr::FloatToInt { dst, src, size, signed } => {
            let is_f32 = vreg_types[*src] == IrTy::F32;
            let src_x = in_xmm(asm, vreg_locs[*src], SCRATCH);
            let bits: u32 = match size {
                MemSize::B1 => 8,
                MemSize::B2 => 16,
                MemSize::B4 => 32,
                _ => 64,
            };
            // The limits of the target type, as they sit in a 64-bit register.
            let (min, max): (i64, i64) = match (bits, *signed) {
                (64, true) => (i64::MIN, i64::MAX),
                (64, false) => (0, -1),
                (b, true) => (-(1i64 << (b - 1)), (1i64 << (b - 1)) - 1),
                (b, false) => (0, (1i64 << b) - 1),
            };
            let compare_rax = |asm: &mut Asm, v: i64| match i32::try_from(v) {
                Ok(small) => asm.cmp_ri32(Reg::Rax, small),
                Err(_) => {
                    asm.mov_ri64(Reg::R11, v);
                    asm.cmp_rr(Reg::Rax, Reg::R11);
                }
            };

            // Truncate toward zero as a signed 64-bit number. Anything that does not fit in
            // one, and NaN, comes back as i64::MIN.
            asm.vout(if is_f32 { &vex::VCVTTSS2SI } else { &vex::VCVTTSD2SI }, Reg::Rax, src_x);
            let mut to_done: Vec<usize> = Vec::new();
            let mut to_max: Vec<usize> = Vec::new();

            // The usual case: the result is already inside the target type.
            match (bits, *signed) {
                (64, true) => {
                    compare_rax(asm, i64::MIN);
                    to_done.push(asm.jcc_rel32(Cond::Ne));
                }
                (64, false) => {
                    asm.cmp_ri32(Reg::Rax, 0);
                    to_done.push(asm.jcc_rel32(Cond::Ge));
                }
                _ => {
                    compare_rax(asm, max);
                    to_max.push(asm.jcc_rel32(Cond::G));
                    compare_rax(asm, min);
                    to_done.push(asm.jcc_rel32(Cond::Ge));
                }
            }

            // Otherwise look at the value itself, as an f64, to see which way it missed.
            let wide = if is_f32 {
                asm.v3(&vex::VCVTSS2SD, SCRATCH, src_x, src_x);
                SCRATCH
            } else {
                src_x
            };
            let to_zero;
            if bits == 64 && !*signed {
                // Below 2^63 here means negative, or NaN: both give zero.
                let two_to_63 = FloatConst::F64(0x43E0_0000_0000_0000).mem(asm);
                asm.v2(&vex::VUCOMISD, wide, two_to_63);
                to_zero = asm.jcc_rel32(Cond::B);
                // From 2^63 up: convert the part above 2^63 and put the top bit back. If
                // even that part does not fit, the value is 2^64 or more.
                asm.v3(&vex::VSUBSD, SCRATCH, wide, two_to_63);
                asm.vout(&vex::VCVTTSD2SI, Reg::Rax, SCRATCH);
                asm.mov_ri64(Reg::R11, i64::MIN);
                asm.cmp_rr(Reg::Rax, Reg::R11);
                to_max.push(asm.jcc_rel32(Cond::E));
                asm.xor_rr(Reg::Rax, Reg::R11);
                to_done.push(asm.jmp_rel32());
            } else {
                let zero = FloatConst::F64(0).mem(asm);
                asm.v2(&vex::VUCOMISD, wide, zero);
                to_zero = asm.jcc_rel32(Cond::P); // NaN
                to_max.push(asm.jcc_rel32(Cond::A)); // positive, so it was too large
                asm.mov_ri64(Reg::Rax, min);
                to_done.push(asm.jmp_rel32());
            }
            asm.patch_rel32(to_zero, asm.pos());
            asm.mov_ri64(Reg::Rax, 0);
            to_done.push(asm.jmp_rel32());
            for p in to_max {
                asm.patch_rel32(p, asm.pos());
            }
            asm.mov_ri64(Reg::Rax, max);
            for p in to_done {
                asm.patch_rel32(p, asm.pos());
            }
            write_vreg(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::FloatCast { dst, src, to_f32 } => {
            let dst_x = result_xmm(vreg_locs[*dst]);
            let src_x = in_xmm(asm, vreg_locs[*src], dst_x);
            asm.v3(if *to_f32 { &vex::VCVTSD2SS } else { &vex::VCVTSS2SD }, dst_x, src_x, src_x);
            write_xmm(asm, vreg_locs[*dst], dst_x);
        }
        Instr::Trunc {
            dst,
            src,
            size,
            signed,
        } => {
            let t = result_reg(vreg_locs[*dst]);
            let from = in_reg(asm, vreg_locs[*src], t);
            match size {
                MemSize::B1 => asm.ext_rr(t, from, 1, *signed),
                MemSize::B2 => asm.ext_rr(t, from, 2, *signed),
                MemSize::B4 => asm.ext_rr(t, from, 4, *signed),
                _ => {
                    if from != t {
                        asm.mov_rr(t, from);
                    }
                }
            }
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        // Every number at once: one may go where another came.
        Instr::Taken { .. } => {}
        Instr::Give { vals } => {
            let to = crate::given::registers(vals.iter().map(|v| v.1)).map(|r| r.map_or_else(Loc::Xmm, Loc::Reg));
            settle(asm, to.zip(vals).map(|(to, v)| (to, vreg_locs[v.0], v.1)).collect());
        }
        Instr::Call {
            dst,
            fn_id,
            args,
            ret_ty,
        } => {
            if asm.wide_upper {
                asm.vzeroupper();
            }
            load_call_args(asm, args, vreg_locs, false);
            let off = asm.call_rel32();
            internal_calls.push((off, *fn_id));
            store_call_ret(asm, *dst, *ret_ty, vreg_locs);
        }
        Instr::CallExtern {
            dst,
            extern_id,
            args,
            ret_ty,
        } => {
            if asm.wide_upper {
                asm.vzeroupper();
            }
            load_call_args(asm, args, vreg_locs, true);
            let off = if externs[*extern_id].dll == "obj" {
                // Direct REL32 call resolved across linked COFF .obj files
                asm.call_rel32()
            } else {
                // Indirect RIP-relative IAT call for Windows DLL imports
                asm.call_rip_rel32()
            };
            relocs.push(Reloc {
                offset: off,
                kind: RelocKind::CallExtern(*extern_id),
            });
            store_call_ret(asm, *dst, *ret_ty, vreg_locs);
        }
        Instr::CallIndirect {
            dst,
            callee,
            args,
            ret_ty,
            ..
        } => {
            let to = callee_reg(asm, vreg_locs[*callee]);
            if asm.wide_upper {
                asm.vzeroupper();
            }
            load_call_args(asm, args, vreg_locs, true);
            asm.call_r(to);
            store_call_ret(asm, *dst, *ret_ty, vreg_locs);
        }
        // An atomic load is a load, and so is every store but the strongest a store: the processor
        // keeps the order. The others take their address in RCX, a value in RAX (RDX for the new
        // value of a compare-exchange, R8 for the operand of a fetch-and-combine loop), and a result
        // comes back in RAX, extended to 64 bits as its type is held.
        Instr::Intrinsic { op: Intrinsic::AtomicLoad { bytes, signed, .. }, dst, args } => {
            let dst = vreg_locs[dst.expect("a load gives a value")];
            let from = addr_mem(asm, vreg_locs[args[0]], Reg::R11);
            let t = result_reg(dst);
            match (bytes, signed) {
                (1, false) => asm.load8_u(t, from),
                (1, true) => asm.load8_s(t, from),
                (2, false) => asm.load16_u(t, from),
                (2, true) => asm.load16_s(t, from),
                (4, false) => asm.load32_u(t, from),
                (4, true) => asm.load32_s(t, from),
                _ => asm.load64(t, from),
            }
            finish(asm, dst, t);
        }
        Instr::Intrinsic { op: Intrinsic::AtomicStore { bytes, order: MemOrder::SeqCst }, args, .. } => {
            read_vreg(asm, Reg::Rcx, vreg_locs[args[0]]);
            read_vreg(asm, Reg::Rax, vreg_locs[args[1]]);
            asm.xchg_rcx(*bytes as usize, Reg::Rax);
        }
        Instr::Intrinsic { op: Intrinsic::AtomicStore { bytes, .. }, args, .. } => {
            let to = addr_mem(asm, vreg_locs[args[0]], Reg::R11);
            let val = in_reg(asm, vreg_locs[args[1]], Reg::Rax);
            match bytes {
                1 => asm.store8(to, val),
                2 => asm.store16(to, val),
                4 => asm.store32(to, val),
                _ => asm.store64(to, val),
            }
        }
        Instr::Intrinsic { op: Intrinsic::AtomicXchg { bytes, signed, .. }, dst, args } => {
            read_vreg(asm, Reg::Rcx, vreg_locs[args[0]]);
            read_vreg(asm, Reg::Rax, vreg_locs[args[1]]);
            asm.xchg_rcx(*bytes as usize, Reg::Rax);
            asm.extend_rax(*bytes as usize, *signed);
            write_vreg(asm, vreg_locs[dst.expect("an exchange gives a value")], Reg::Rax);
        }
        Instr::Intrinsic { op: Intrinsic::AtomicCas { bytes, signed, .. }, dst, args } => {
            read_vreg(asm, Reg::Rcx, vreg_locs[args[0]]);
            read_vreg(asm, Reg::Rax, vreg_locs[args[1]]);
            read_vreg(asm, Reg::Rdx, vreg_locs[args[2]]);
            asm.lock_cmpxchg_rcx(*bytes as usize, Reg::Rdx);
            asm.extend_rax(*bytes as usize, *signed);
            write_vreg(asm, vreg_locs[dst.expect("a compare-exchange gives a value")], Reg::Rax);
        }
        Instr::Intrinsic { op: Intrinsic::AtomicFetch { op, bytes, signed, .. }, dst, args } => {
            let n = *bytes as usize;
            read_vreg(asm, Reg::Rcx, vreg_locs[args[0]]);
            match op {
                AtomicRmw::Add | AtomicRmw::Sub => {
                    read_vreg(asm, Reg::Rax, vreg_locs[args[1]]);
                    if *op == AtomicRmw::Sub {
                        asm.neg_r(Reg::Rax);
                    }
                    asm.lock_xadd_rcx(n, Reg::Rax);
                }
                _ => {
                    // No instruction gives the old value of an AND, OR or XOR: try to swap in
                    // the combined value until no other thread got there first.
                    read_vreg(asm, Reg::R8, vreg_locs[args[1]]);
                    match n {
                        1 => asm.load8_u(Reg::Rax, Reg::Rcx),
                        2 => asm.load16_u(Reg::Rax, Reg::Rcx),
                        4 => asm.load32_u(Reg::Rax, Reg::Rcx),
                        _ => asm.load64(Reg::Rax, Reg::Rcx),
                    }
                    let again = asm.pos();
                    asm.mov_rr(Reg::Rdx, Reg::Rax);
                    match op {
                        AtomicRmw::And => asm.and_rr(Reg::Rdx, Reg::R8),
                        AtomicRmw::Or => asm.or_rr(Reg::Rdx, Reg::R8),
                        _ => asm.xor_rr(Reg::Rdx, Reg::R8),
                    }
                    asm.lock_cmpxchg_rcx(n, Reg::Rdx);
                    let back = asm.jcc_rel32(Cond::Ne);
                    asm.patch_rel32(back, again);
                }
            }
            asm.extend_rax(n, *signed);
            write_vreg(asm, vreg_locs[dst.expect("a fetch gives a value")], Reg::Rax);
        }
        Instr::Intrinsic { op: Intrinsic::Fence { order }, .. } => {
            if *order == MemOrder::SeqCst {
                asm.fence();
            }
        }
        Instr::Intrinsic { op: Intrinsic::SpinHint, .. } => asm.pause(),
        // `cpuid` writes RBX, which the caller keeps: it waits in R11 meanwhile. The record
        // the registers go to is addressed through R8.
        Instr::Intrinsic { op: Intrinsic::Cpuid, args, .. } => {
            read_vreg(asm, Reg::R8, vreg_locs[args[2]]);
            read_vreg(asm, Reg::Rax, vreg_locs[args[0]]);
            read_vreg(asm, Reg::Rcx, vreg_locs[args[1]]);
            asm.mov_rr(Reg::R11, Reg::Rbx);
            asm.cpuid();
            asm.store32(Mem::at(Reg::R8, 0), Reg::Rax);
            asm.store32(Mem::at(Reg::R8, 4), Reg::Rbx);
            asm.store32(Mem::at(Reg::R8, 8), Reg::Rcx);
            asm.store32(Mem::at(Reg::R8, 12), Reg::Rdx);
            asm.mov_rr(Reg::Rbx, Reg::R11);
        }
        // `xgetbv` and `rdtsc` give their 64 bits in EDX:EAX.
        Instr::Intrinsic { op: op @ (Intrinsic::Xcr0 | Intrinsic::Cycles), dst, .. } => {
            if *op == Intrinsic::Xcr0 {
                asm.xor_rr(Reg::Rcx, Reg::Rcx);
                asm.xgetbv();
            } else {
                asm.rdtsc();
            }
            asm.shl_imm8(Reg::Rdx, 32);
            asm.or_rr(Reg::Rax, Reg::Rdx);
            write_vreg(asm, vreg_locs[dst.expect("the instruction gives a value")], Reg::Rax);
        }
        Instr::Intrinsic { op: Intrinsic::Prefetch, args, .. } => {
            let at = in_reg(asm, vreg_locs[args[0]], Reg::Rax);
            asm.prefetcht0(at);
        }
        Instr::Intrinsic { op: Intrinsic::Keep, .. } | Instr::Intrinsic { op: Intrinsic::Same, dst: None, .. } => {}
        Instr::Intrinsic { op: Intrinsic::Same, dst: Some(dst), args } => {
            emit_instr(asm, None, &Instr::Copy { dst: *dst, src: args[0] }, slot_disps, vreg_locs, made, vreg_types, externs, thread_locals, relocs, internal_calls);
        }
        Instr::Intrinsic { op: Intrinsic::Fault, .. } => unreachable!("a fault is made only for the compile-time interpreter"),
        Instr::Intrinsic { op: Intrinsic::DebugBuild | Intrinsic::Checked, .. } => unreachable!("answered when lowered"),
    }
}

fn cmp_op_to_cond(op: BinaryOp, signed: bool) -> Option<Cond> {
    match (op, signed) {
        (BinaryOp::Eq, _) => Some(Cond::E),
        (BinaryOp::Ne, _) => Some(Cond::Ne),
        (BinaryOp::Lt, true) => Some(Cond::L),
        (BinaryOp::Le, true) => Some(Cond::Le),
        (BinaryOp::Gt, true) => Some(Cond::G),
        (BinaryOp::Ge, true) => Some(Cond::Ge),
        (BinaryOp::Lt, false) => Some(Cond::B),
        (BinaryOp::Le, false) => Some(Cond::Be),
        (BinaryOp::Gt, false) => Some(Cond::A),
        (BinaryOp::Ge, false) => Some(Cond::Ae),
        _ => None,
    }
}

/// What is called through a pointer: the register it is in, or R11 with it moved there out of the
/// way of the arguments.
fn callee_reg(asm: &mut Asm, loc: Loc) -> Reg {
    match loc {
        Loc::Reg(r) if !ARGUMENT_REGS.contains(&r) => r,
        loc => {
            read_vreg(asm, Reg::R11, loc);
            Reg::R11
        }
    }
}

/// Put a call's arguments in place. `foreign`: what is called may be a C function of any number of
/// arguments, which looks for a float in the general register of its place.
fn load_call_args(asm: &mut Asm, args: &[(VReg, IrTy)], vreg_locs: &[Loc], foreign: bool) {
    for (idx, &(vreg, _)) in args.iter().enumerate().skip(4) {
        store_argument(asm, Mem::at(Reg::Rsp, 32 + ((idx - 4) * 8) as i32), vreg_locs[vreg]);
    }
    load_register_args(asm, args, vreg_locs, foreign);
}

/// Write an argument passed in memory.
fn store_argument(asm: &mut Asm, to: Mem, from: Loc) {
    match from {
        Loc::Reg(r) => asm.store64(to, r),
        Loc::Xmm(x) => asm.vstore(&vex::VMOVSD_TO, to, x),
        Loc::Imm(v) if i32::try_from(v).is_ok() => asm.store_imm(to, 8, v as i32),
        from => {
            read_vreg(asm, Reg::Rax, from);
            asm.store64(to, Reg::Rax);
        }
    }
}

/// Where the `idx`th argument is passed, of the first four.
fn argument(idx: usize, ty: IrTy) -> Loc {
    if ty == IrTy::I64 { Loc::Reg(ARGUMENT_REGS[idx]) } else { Loc::Xmm(ARGUMENT_XMMS[idx]) }
}

fn load_register_args(asm: &mut Asm, args: &[(VReg, IrTy)], vreg_locs: &[Loc], foreign: bool) {
    let first = || args.iter().take(4).enumerate();
    settle(asm, first().map(|(idx, &(v, ty))| (argument(idx, ty), vreg_locs[v], ty)).collect());
    if foreign {
        for (idx, &(_, ty)) in first() {
            match ty {
                IrTy::I64 => {}
                IrTy::F32 => asm.vout(&vex::VMOVD_OUT, ARGUMENT_REGS[idx], ARGUMENT_XMMS[idx]),
                IrTy::F64 => asm.vout(&vex::VMOVQ_OUT, ARGUMENT_REGS[idx], ARGUMENT_XMMS[idx]),
                // Half a row, which no C function is given.
                IrTy::Wide { .. } => {}
            }
        }
    }
}

/// Make every move of `moves` (where to, where from, of what kind) as if at once: each waits until nothing still
/// to be moved is where it goes. Where they go round in a ring, two registers change places, so no
/// other is needed.
fn settle(asm: &mut Asm, mut moves: Vec<(Loc, Loc, IrTy)>) {
    let same = |a: Loc, b: Loc| match (a, b) {
        (Loc::Reg(a), Loc::Reg(b)) => a == b,
        (Loc::Xmm(a), Loc::Xmm(b)) => a == b,
        _ => false,
    };
    loop {
        moves.retain(|&(to, from, _)| !same(to, from));
        if moves.is_empty() {
            return;
        }
        if let Some(i) = (0..moves.len()).find(|&i| !moves.iter().any(|&(_, from, _)| same(from, moves[i].0))) {
            match moves.remove(i) {
                (Loc::Xmm(x), from, ty @ IrTy::Wide { .. }) => lanes_into(asm, x, from, ty.ymm()),
                (to, Loc::Xmm(x), ty @ IrTy::Wide { .. }) => write_lanes(asm, to, x, ty.ymm()),
                (Loc::Reg(r), from, _) => read_vreg(asm, r, from),
                (Loc::Xmm(x), from, _) => read_xmm(asm, x, from),
                (to, Loc::Xmm(x), _) => write_xmm(asm, to, x),
                (to, Loc::Reg(r), _) => write_vreg(asm, to, r),
                _ => unreachable!("a move from one place in memory to another"),
            }
            continue;
        }
        // Every one is in a ring, so where each goes is where another comes from.
        let (a, b, _) = moves[0];
        match (a, b) {
            (Loc::Reg(a), Loc::Reg(b)) => asm.xchg_rr(a, b),
            (Loc::Xmm(a), Loc::Xmm(b)) => {
                // (Either may hold a whole row, whichever move is asked about here.)
                let ymm = moves.iter().any(|m| m.2.ymm());
                for (to, with) in [(a, b), (b, a), (a, b)] {
                    asm.vex(&vex::VXORPS, ymm, to as u8, to as u8, with.into(), None);
                }
            }
            _ => unreachable!("a ring is of registers of one kind"),
        }
        for (_, from, _) in &mut moves {
            if same(*from, a) {
                *from = b;
            } else if same(*from, b) {
                *from = a;
            }
        }
    }
}

fn store_call_ret(asm: &mut Asm, dst: Option<VReg>, ret_ty: Option<IrTy>, vreg_locs: &[Loc]) {
    if let Some(d) = dst {
        match ret_ty.unwrap_or(IrTy::I64) {
            IrTy::I64 => write_vreg(asm, vreg_locs[d], Reg::Rax),
            IrTy::F32 | IrTy::F64 => write_xmm(asm, vreg_locs[d], Xmm::Xmm0),
            IrTy::Wide { .. } => unreachable!("a call gives no lanes"),
        }
    }
}

#[cfg(test)]
mod tidy_jumps_tests {
    use super::*;

    const CONDS: [Cond; 12] =
        [Cond::E, Cond::Ne, Cond::L, Cond::Ge, Cond::Le, Cond::G, Cond::B, Cond::Ae, Cond::Be, Cond::A, Cond::P, Cond::Np];

    /// Run code made of `mov al, k` markers, `ret`, `jmp` and `jcc` from its start. A
    /// condition holds when bit `cc >> 1` of `flags` differs from `cc & 1`, so a condition and
    /// its opposite never both hold. Returns the markers passed (at most 64) and whether it
    /// returned; a loop with no markers is cut off after many steps.
    fn run(code: &[u8], flags: u8) -> (Vec<u8>, bool) {
        let holds = |cc: u8| (flags >> (cc >> 1)) & 1 != cc & 1;
        let (mut pc, mut trace) = (0usize, Vec::new());
        for _ in 0..100_000 {
            if trace.len() == 64 {
                break;
            }
            let rel8 = |at: usize| code[at] as i8 as i64;
            let rel32 = |at: usize| i32::from_le_bytes(code[at..at + 4].try_into().unwrap()) as i64;
            pc = match code[pc] {
                0xB0 => {
                    trace.push(code[pc + 1]);
                    pc + 2
                }
                0xC3 => return (trace, true),
                0xEB => (pc as i64 + 2 + rel8(pc + 1)) as usize,
                0xE9 => (pc as i64 + 5 + rel32(pc + 1)) as usize,
                op @ 0x70..=0x7F => if holds(op & 15) { (pc as i64 + 2 + rel8(pc + 1)) as usize } else { pc + 2 },
                0x0F => if holds(code[pc + 1] & 15) { (pc as i64 + 6 + rel32(pc + 2)) as usize } else { pc + 6 },
                other => panic!("unexpected byte {other:#x} at {pc}"),
            };
        }
        (trace, false)
    }

    /// A random function of `n` blocks, each an optional marker and an ending: falling
    /// through, `ret`, `jmp`, `jcc` (falling through otherwise) or `jcc` then `jmp` (both
    /// targets elsewhere, the way `emit_body` writes a branch). Blocks may be empty.
    fn random_code(seed: &mut u64, n: usize) -> Asm {
        let mut next = || {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed
        };
        let mut asm = Asm::new();
        asm.begin_function();
        let mut offsets = vec![0; n + 1];
        let mut patches: Vec<(usize, usize)> = Vec::new();
        for (b, offset) in offsets.iter_mut().enumerate().take(n) {
            *offset = asm.pos();
            if next() % 10 < 6 {
                asm.code.extend_from_slice(&[0xB0, b as u8]);
            }
            let to = (next() % (n as u64 + 1)) as usize; // block `n` is the final `ret`
            let cc = CONDS[(next() % 12) as usize];
            match next() % 6 {
                0 => {}
                1 => asm.ret(),
                2 => patches.push((asm.jmp_rel32(), to)),
                3 => patches.push((asm.jcc_rel32(cc), to)),
                4 => {
                    patches.push((asm.jcc_rel32(cc), to));
                    patches.push((asm.jmp_rel32(), (next() % (n as u64 + 1)) as usize));
                }
                _ => {
                    // jcc over a jmp, to the block right after it
                    patches.push((asm.jcc_rel32(cc), b + 1));
                    patches.push((asm.jmp_rel32(), to));
                }
            }
        }
        offsets[n] = asm.pos();
        asm.ret();
        for (p, b) in patches {
            asm.patch_rel32(p, offsets[b]);
        }
        asm
    }

    #[test]
    fn tidying_jumps_keeps_every_path() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let (mut before, mut after) = (0, 0);
        // Fewer in a debug build, where the interpreter is many times slower.
        let rounds = if cfg!(debug_assertions) { 150 } else { 1000 };
        for round in 0..rounds {
            let n = 2 + round % 14;
            let mut asm = random_code(&mut seed, n);
            let old = asm.code.clone();
            tidy_jumps(&mut asm, 0, 0, &mut [], &mut []);
            before += old.len();
            after += asm.code.len();
            assert!(asm.code.len() <= old.len());
            // Bit 0 is never read: no condition used is below 2.
            for flags in (0..=255u8).step_by(2) {
                assert_eq!(run(&old, flags), run(&asm.code, flags), "round {round}, flags {flags:#x}\nold {old:02X?}\nnew {:02X?}", asm.code);
            }
        }
        assert!(after < before * 3 / 4, "tidying should save code: {before} -> {after}");
    }

    #[test]
    fn tidying_jumps_cleans_up_each_shape() {
        // jcc over jmp; jmp to the next instruction; jmp to jmp; jmp to ret.
        let mut asm = Asm::new();
        asm.begin_function();
        asm.code.extend_from_slice(&[0xB0, 1]);
        let over = asm.jcc_rel32(Cond::E); // 2
        let skip = asm.jmp_rel32(); // 8
        let l1 = asm.pos(); // 13
        asm.code.extend_from_slice(&[0xB0, 2]);
        let to_next = asm.jmp_rel32(); // 15
        let l2 = asm.pos(); // 20
        let to_jmp = asm.jmp_rel32(); // 20: jumps to the jmp at `hop`
        asm.code.extend_from_slice(&[0xB0, 3]);
        let hop_at = asm.pos();
        let hop = asm.jmp_rel32();
        let m = asm.pos();
        asm.code.extend_from_slice(&[0xB0, 4]);
        let ret_at = asm.pos();
        asm.ret();
        asm.patch_rel32(over, l1);
        asm.patch_rel32(skip, m);
        asm.patch_rel32(to_next, l2);
        asm.patch_rel32(to_jmp, hop_at);
        asm.patch_rel32(hop, ret_at);
        let old = asm.code.clone();
        tidy_jumps(&mut asm, 0, 0, &mut [], &mut []);
        // mov al,1; jne M; mov al,2; (jmp to next: gone) ret (jmp to jmp to ret); mov al,3;
        // ret (jmp to ret); M: mov al,4; ret
        assert_eq!(asm.code, [0xB0, 1, 0x75, 6, 0xB0, 2, 0xC3, 0xB0, 3, 0xC3, 0xB0, 4, 0xC3]);
        for flags in 0..=255u8 {
            assert_eq!(run(&old, flags), run(&asm.code, flags));
        }
    }
}

#[cfg(test)]
mod placement_tests {
    #[test]
    fn a_short_loop_is_in_one_line_wherever_it_would_have_been() {
        // Thirty-two bytes, a comparison with its jump in the middle and one at the end.
        for at in 0..128 {
            let pad = super::pad_before(at, at + 32, &[(at + 9, at + 14), (at + 27, at + 32)], &[]);
            let (lo, hi) = (at + pad, at + pad + 31);
            assert_eq!(lo / super::LINE, hi / super::LINE, "at {at} with {pad} before it");
            for (s, e) in [(lo + 9, lo + 14), (lo + 27, lo + 32)] {
                assert_eq!(s / super::FETCHED, e / super::FETCHED, "at {at} with {pad} before it, a jump");
            }
        }
        // One that is well placed is left there.
        assert_eq!(super::pad_before(69, 101, &[(78, 83), (96, 101)], &[]), 0);
    }
}

#[cfg(test)]
mod division_tests {
    #[test]
    fn reciprocals_divide_exactly() {
        // The multiplier and shifts, applied as the emitted instructions apply them, give the
        // exact quotient: every small divisor, and others near powers of two, against edges.
        let mut divisors: Vec<u64> = (3..2000).collect();
        for k in 2..64 {
            divisors.extend([(1u64 << k) - 1, (1u64 << k) + 1, (1u64 << k) / 3 * 2 + 1]);
        }
        divisors.extend([u64::MAX, u64::MAX - 2, 1_000_000_007, 0xCCCC_CCCC_CCCC_CCCD]);
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for &d in divisors.iter().filter(|d| !d.is_power_of_two()) {
            let (m, l, add) = super::unsigned_reciprocal(d);
            let mut ns = vec![0, 1, d - 1, d, d.wrapping_add(1), u64::MAX, u64::MAX - 1, u64::MAX / d * d, u64::MAX / d * d - 1, 1 << 63];
            ns.extend((0..20).map(|_| next()));
            for n in ns {
                let t = ((m as u128 * n as u128) >> 64) as u64;
                let q = if add { (((n - t) >> 1) + t) >> l } else { t >> l };
                assert_eq!(q, n / d, "{n} / {d}");
            }
            if d < 1 << 63 {
                for sd in [d as i64, -(d as i64)] {
                    let (m, s) = super::signed_reciprocal(sd);
                    let mut ns = vec![0, 1, -1, sd - 1, sd, sd.wrapping_add(1), i64::MAX, i64::MIN, i64::MIN + 1, i64::MAX - 1];
                    ns.extend((0..20).map(|_| next() as i64));
                    for n in ns {
                        let mut q = ((m as i128 * n as i128) >> 64) as i64;
                        if sd > 0 && m < 0 {
                            q = q.wrapping_add(n);
                        } else if sd < 0 && m > 0 {
                            q = q.wrapping_sub(n);
                        }
                        q >>= s;
                        q += ((q as u64) >> 63) as i64;
                        assert_eq!(q, n.wrapping_div(sd), "{n} / {sd}");
                    }
                }
            }
        }
    }
}
