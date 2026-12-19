use crate::ast::{BinaryOp, SimdBinOp, UnaryOp};
use crate::builtins::{AtomicRmw, Intrinsic, MemOrder};
use crate::codegen::regalloc;
use crate::codegen::x86_64::{Asm, Cond, Mem, Reg, Xmm};
use crate::ir::*;
use crate::types::{ExternId, FnId, GlobalId, align_up};

#[derive(Debug, Clone)]
pub enum RelocKind {
    CallExtern(ExternId),
    StringAddr(StringId),
    GlobalAddr(GlobalId),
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
    /// The bytes the function's prologue reserves below its saved registers.
    pub frame_size: u32,
}

/// A local or parameter in a function's frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSym {
    pub name: String,
    pub rbp_offset: i32,
    /// Its type in `CompiledObject::debug_types`.
    pub ty: usize,
}

/// The start of a statement's code and where the statement is in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineMark {
    pub offset: u32,
    pub file: u32,
    pub line: u32,
    pub col: u32,
    /// For inlined code, the file and line of the call it was inlined at (`Instr::Pos`).
    pub called_from: Option<(u32, u32)>,
}

#[derive(Debug, Clone)]
pub struct CompiledObject {
    pub text: Vec<u8>,
    pub relocs: Vec<Reloc>,
    pub fn_symbols: Vec<FnSymbol>,
    pub strings: Vec<Vec<u8>>,
    pub externs: Vec<IrExtern>,
    pub globals: Vec<IrGlobal>,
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
}

/// A value that can be produced on demand instead of being kept somewhere.
#[derive(Clone, Copy)]
enum Remat {
    /// `&slot + offset`
    Frame(usize, i64),
    Imm(i64),
}

/// Find the vregs that are a stack-slot address or an integer constant. Each must have
/// exactly one definition, so its value is the same wherever it is used.
fn find_remat(f: &IrFn) -> Vec<Option<Remat>> {
    let n = f.vreg_types.len();
    let mut defs = vec![0usize; n];
    for &(p, _) in &f.params {
        defs[p] += 2; // a parameter arrives in a register and is never one of these
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def(ins) {
                defs[d] += 1;
            }
        }
    }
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
                        if let Some(Remat::Frame(slot, off)) = out[src] {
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

/// Block copies and zeroes up to this size are expanded inline; larger ones use a loop.
pub(super) const INLINE_BLOCK_BYTES: usize = 128;

/// The size of a page of stack. Windows commits the stack one page at a time.
const STACK_PAGE: usize = 4096;

/// General registers a call preserves. A function saves the ones it uses.
pub(super) const ALLOC_REGS: [Reg; 7] = [
    Reg::Rbx,
    Reg::Rsi,
    Reg::Rdi,
    Reg::R12,
    Reg::R13,
    Reg::R14,
    Reg::R15,
];

/// Float registers a call preserves (XMM6 and up, under the Windows x64 convention).
pub(super) const ALLOC_XMMS: [Xmm; 6] = [
    Xmm::Xmm6,
    Xmm::Xmm7,
    Xmm::Xmm8,
    Xmm::Xmm9,
    Xmm::Xmm10,
    Xmm::Xmm11,
];

pub fn codegen_program(ir: &IrProgram) -> CompiledObject {
    codegen_with_mode(ir, false)
}

pub fn codegen_dll(ir: &IrProgram) -> CompiledObject {
    codegen_with_mode(ir, true)
}

fn codegen_with_mode(ir: &IrProgram, is_dll: bool) -> CompiledObject {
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
    // A program reports running out of stack itself; see `emit_overflow_handler`.
    let overflow = (!is_dll).then(|| OverflowReport::new(&mut externs, &mut strings, &mut globals));

    // 1. Entry stub at offset 0: `_start` (EXE) or `DllMain` (DLL)
    let entry_offset = asm.pos();
    let mut handler_disp = None;
    let (entry_sym_name, entry_unwind) = if is_dll {
        // DllMain(hinstDLL, fdwReason, lpvReserved) -> TRUE (1)
        asm.mov_ri64(Reg::Rax, 1);
        asm.ret();
        ("DllMain", FnUnwindInfo::default())
    } else {
        // Windows starts entry point with RSP % 16 == 8. Allocate 40 bytes (32 shadow + 8 align).
        asm.sub_ri32(Reg::Rsp, 40);
        let prolog_end = (asm.pos() - entry_offset) as u8;
        handler_disp = Some(overflow.as_ref().expect("a program reports overflow").install(&mut asm, &mut relocs));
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
        frame_size: 0,
    });

    for f in &ir.functions {
        while !asm.pos().is_multiple_of(16) {
            asm.code.push(0x90);
        }
        let start = asm.pos();
        fn_offsets[f.id] = start;
        let (nr, nc) = (relocs.len(), internal_calls.len());
        asm.begin_function();
        let mut locals = Vec::new();
        let unwind = emit_function(&mut asm, f, &externs, &thread_locals, &mut relocs, &mut internal_calls, &mut locals);
        let frame_size = unwind.stack_alloc.map_or(0, |(_, n)| n);
        tidy_jumps(&mut asm, start, start + unwind.prolog_size as usize, &mut relocs[nr..], &mut internal_calls[nc..]);
        let jump_tables = write_switch_tables(&mut asm);
        let end = asm.pos();
        // Shortening jumps can bring two marks to one place; the later statement is what runs.
        let mut lines: Vec<LineMark> = Vec::new();
        for (at, file, line, col, called_from) in std::mem::take(&mut asm.line_marks) {
            let mark = LineMark { offset: (at - start) as u32, file, line, col, called_from };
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
            locals,
            frame_size,
        });
    }

    // The stack overflow handler, after the functions so they keep their symbol order.
    if let (Some(report), Some(disp)) = (&overflow, handler_disp) {
        while !asm.pos().is_multiple_of(16) {
            asm.code.push(0x90);
        }
        let start = asm.pos();
        asm.patch_rel32(disp, start);
        asm.begin_function();
        let unwind = report.emit_handler(&mut asm, &mut relocs);
        fn_symbols.push(FnSymbol {
            name: "strata_stack_overflow".to_string(),
            offset: start,
            size: asm.pos() - start,
            unwind,
            jump_tables: Vec::new(),
            lines: Vec::new(),
            locals: Vec::new(),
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
        externs,
        globals,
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
/// looks only at stack overflow: it writes one line to standard error and lets Windows go on,
/// so the program still ends with STATUS_STACK_OVERFLOW (0xC00000FD) and nothing is resumed.
struct OverflowReport {
    set_guarantee: ExternId,
    current_thread: ExternId,
    add_handler: ExternId,
    std_handle: ExternId,
    write_file: ExternId,
    on_main: (StringId, usize),
    on_thread: (StringId, usize),
    main_thread: GlobalId,
}

/// Stack Windows keeps back on each thread for the handler: what dispatching an exception
/// and writing one line take, with room to spare.
const OVERFLOW_GUARANTEE: i32 = 32 * 1024;
const STATUS_STACK_OVERFLOW: i64 = 0xC000_00FD;
const STD_ERROR_HANDLE: i64 = -12;

impl OverflowReport {
    fn new(externs: &mut Vec<IrExtern>, strings: &mut Vec<Vec<u8>>, globals: &mut Vec<crate::ir::IrGlobal>) -> Self {
        let mut import = |name: &str| -> ExternId {
            if let Some(e) = externs.iter().find(|e| e.dll.eq_ignore_ascii_case("kernel32.dll") && e.name == name) {
                return e.id;
            }
            let id = externs.len();
            externs.push(IrExtern { id, dll: "kernel32.dll".to_string(), name: name.to_string() });
            id
        };
        let set_guarantee = import("SetThreadStackGuarantee");
        let current_thread = import("GetCurrentThreadId");
        let add_handler = import("AddVectoredExceptionHandler");
        let std_handle = import("GetStdHandle");
        let write_file = import("WriteFile");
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
        Self { set_guarantee, current_thread, add_handler, std_handle, write_file, on_main, on_thread, main_thread }
    }

    fn call(&self, asm: &mut Asm, relocs: &mut Vec<Reloc>, id: ExternId) {
        let disp = asm.call_rip_rel32();
        relocs.push(Reloc { offset: disp, kind: RelocKind::CallExtern(id) });
    }

    /// Emit the entry stub's part, inside its 40-byte frame. Returns where the handler's
    /// address goes, to be patched once the handler is placed.
    fn install(&self, asm: &mut Asm, relocs: &mut Vec<Reloc>) -> usize {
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

    /// The handler, `LONG handler(EXCEPTION_POINTERS*)`. Returns its unwind information.
    fn emit_handler(&self, asm: &mut Asm, relocs: &mut Vec<Reloc>) -> FnUnwindInfo {
        let start = asm.pos();
        // 32 bytes for callees, WriteFile's fifth argument at 32, the count it writes at 40,
        // the handle at 48; with the return address the frame keeps RSP 16-byte aligned.
        asm.sub_ri32(Reg::Rsp, 56);
        let prolog = (asm.pos() - start) as u8;
        // Any exception but running out of stack is left alone.
        asm.load64(Reg::Rax, Mem::at(Reg::Rcx, 0)); // ExceptionRecord
        asm.load32_u(Reg::Rax, Mem::at(Reg::Rax, 0)); // ExceptionCode
        asm.mov_ri64(Reg::R10, STATUS_STACK_OVERFLOW);
        asm.cmp_rr(Reg::Rax, Reg::R10);
        let not_overflow = asm.jcc_rel32(Cond::Ne);
        asm.mov_ri64(Reg::Rcx, STD_ERROR_HANDLE);
        self.call(asm, relocs, self.std_handle);
        asm.store64(Mem::at(Reg::Rsp, 48), Reg::Rax);
        self.call(asm, relocs, self.current_thread);
        let g = asm.lea_rip_rel32(Reg::Rcx);
        relocs.push(Reloc { offset: g, kind: RelocKind::GlobalAddr(self.main_thread) });
        asm.load32_u(Reg::Rcx, Mem::at(Reg::Rcx, 0));
        asm.cmp_rr(Reg::Rax, Reg::Rcx);
        let message = |asm: &mut Asm, relocs: &mut Vec<Reloc>, (id, len): (StringId, usize)| {
            let d = asm.lea_rip_rel32(Reg::Rdx);
            relocs.push(Reloc { offset: d, kind: RelocKind::StringAddr(id) });
            asm.mov_ri64(Reg::R8, len as i64);
        };
        let other_thread = asm.jcc_rel32(Cond::Ne);
        message(asm, relocs, self.on_main);
        let to_write = asm.jmp_rel32();
        asm.patch_rel32(other_thread, asm.pos());
        message(asm, relocs, self.on_thread);
        asm.patch_rel32(to_write, asm.pos());
        // WriteFile(handle, text, len, &written, null)
        asm.load64(Reg::Rcx, Mem::at(Reg::Rsp, 48));
        asm.lea_reg_disp(Reg::R9, Reg::Rsp, 40);
        asm.store_imm(Mem::at(Reg::Rsp, 32), 8, 0);
        self.call(asm, relocs, self.write_file);
        asm.patch_rel32(not_overflow, asm.pos());
        // EXCEPTION_CONTINUE_SEARCH: Windows goes on and ends the program as it would have.
        asm.xor_rr(Reg::Rax, Reg::Rax);
        asm.add_ri32(Reg::Rsp, 56);
        asm.ret();
        FnUnwindInfo {
            prolog_size: prolog,
            uses_rbp: false,
            pushed_regs: Vec::new(),
            stack_alloc: Some((prolog, 56)),
            saved_xmms: Vec::new(),
        }
    }
}

/// How many times each value is read.
pub(super) fn count_uses(f: &IrFn) -> Vec<usize> {
    let mut uses = vec![0usize; f.vreg_types.len()];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            for_each_use(ins, |u| uses[u] += 1);
        }
        for_each_term_use(&bb.term, |u| uses[u] += 1);
    }
    uses
}

/// A block that ends by comparing two integers and branching on the result, where nothing
/// else reads that result, is emitted as one compare-and-jump with no 0/1 value in
/// between. Returns the two operands and the condition to jump on.
pub(super) fn fused_compare(bb: &BasicBlock, uses: &[usize]) -> Option<(VReg, VReg, Cond)> {
    let Terminator::Branch { cond, .. } = bb.term else {
        return None;
    };
    if uses[cond] != 1 {
        return None;
    }
    match bb.instrs.last() {
        Some(Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed }) if *dst == cond => {
            cmp_op_to_cond(*op, *signed).map(|cc| (*lhs, *rhs, cc))
        }
        _ => None,
    }
}

pub(super) fn instr_def(ins: &Instr) -> Option<VReg> {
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
        | Instr::IntToFloat { dst, .. }
        | Instr::FloatToInt { dst, .. }
        | Instr::FloatCast { dst, .. }
        | Instr::Trunc { dst, .. } => Some(*dst),
        Instr::Call { dst, .. }
        | Instr::CallExtern { dst, .. }
        | Instr::CallIndirect { dst, .. }
        | Instr::Intrinsic { dst, .. } => *dst,
        Instr::Store { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } | Instr::Pos { .. } => None,
    }
}

/// Call `f` with each value `ins` reads: for code generation, and for a tool that reads the IR.
pub fn for_each_use(ins: &Instr, mut f: impl FnMut(VReg)) {
    match ins {
        Instr::Pos { .. }
        | Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::ExternAddr { .. }
        | Instr::SlotAddr { .. } => {}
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
pub(super) fn for_each_term_use(term: &Terminator, mut f: impl FnMut(VReg)) {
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
        Loc::Xmm(x) => asm.movq_r_xmm(dst, x),
        Loc::Stack(disp) => asm.load_rbp(dst, disp),
        Loc::FrameAddr(disp) => asm.lea_rbp_disp(dst, disp),
        // Neither form touches the flags, so a value can be read between a compare and
        // the jump that uses it.
        Loc::Imm(0) => asm.mov_zero_keep_flags(dst),
        Loc::Imm(val) => asm.mov_ri64(dst, val),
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
        Loc::Xmm(x) => asm.movq_xmm_r(x, src),
        Loc::Stack(disp) => asm.store_rbp(disp, src),
        Loc::FrameAddr(_) | Loc::Imm(_) => unreachable!("write to a value that has no location"),
    }
}

#[inline]
fn read_xmm(asm: &mut Asm, dst: Xmm, loc: Loc) {
    match loc {
        Loc::Xmm(x) => asm.movsd_rr(dst, x),
        Loc::Stack(disp) => asm.load_sd_rbp(dst, disp),
        Loc::Reg(r) => asm.movq_xmm_r(dst, r),
        loc @ (Loc::FrameAddr(_) | Loc::Imm(_)) => {
            read_vreg(asm, Reg::Rax, loc);
            asm.movq_xmm_r(dst, Reg::Rax);
        }
    }
}

#[inline]
fn write_xmm(asm: &mut Asm, loc: Loc, src: Xmm) {
    match loc {
        Loc::Xmm(x) => asm.movsd_rr(x, src),
        Loc::Stack(disp) => asm.store_sd_rbp(disp, src),
        Loc::Reg(r) => asm.movq_r_xmm(r, src),
        Loc::FrameAddr(_) | Loc::Imm(_) => unreachable!("write to a value that has no location"),
    }
}

fn emit_function(
    asm: &mut Asm,
    f: &IrFn,
    externs: &[IrExtern],
    thread_locals: &[bool],
    relocs: &mut Vec<Reloc>,
    internal_calls: &mut Vec<(usize, FnId)>,
    locals: &mut Vec<LocalSym>,
) -> FnUnwindInfo {
    // A slot address is free to recompute, so it never competes for a register. A constant
    // may take one if there is room, which keeps loop bounds in registers; otherwise it is
    // loaded where it is used.
    let remat = find_remat(f);
    let skip: Vec<bool> = remat
        .iter()
        .map(|r| matches!(r, Some(Remat::Frame(..))))
        .collect();
    let regalloc::Assignment { conflicts, alone, regs: reg_map, saved_regs, xmms: xmm_map, saved_xmms } =
        regalloc::assign_registers(f, &skip);

    // Callee-saved GPRs occupy [rbp - 8 .. rbp - 8 * saved_regs.len()]
    let saved_bytes = saved_regs.len() * 8;
    let mut cur_off = saved_bytes;

    // Callee-saved XMM6..XMM11 occupy 16-byte slots right after saved GPRs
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
            locals.push(LocalSym { name: name.clone(), rbp_offset: slot_disps[slot], ty: *ty });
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
        remat[v].is_none() && reg_map[v].is_none() && xmm_map[v].is_none() && mentioned[v]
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
    let mut home_disp = Vec::with_capacity(colours);
    for _ in 0..colours {
        cur_off = align_up(cur_off + 8, 8);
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
        } else if !mentioned[v] {
            vreg_locs.push(Loc::Imm(0));
        } else {
            vreg_locs.push(Loc::Stack(home_disp[colour[v].unwrap()]));
        }
    }

    // Refuse to emit code from an assignment that would let one value overwrite another.
    if let Err(problem) = regalloc::check_assignment(f, &vreg_locs) {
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
    let total_frame = align_up(cur_off + outgoing_bytes, 16);
    let sub_rsp_bytes = total_frame - saved_bytes;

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
        emit_param_moves_frameless(asm, f, &vreg_locs);
        return emit_body(asm, f, externs, thread_locals, relocs, internal_calls, &slot_disps, vreg_locs, None);
    }

    // Prologue: push rbp; mov rbp, rsp; push saved_regs...; sub rsp, sub_rsp_bytes; then the
    // callee-saved XMM registers are stored in the frame.
    //
    // The unwind information describes the frame by RSP, which never moves after the
    // prologue: RBP is recorded as a pushed register, not as a frame register. That lets it
    // record the XMM saves too, whose offsets Windows counts upward from the frame base; with
    // RBP as the base they would lie below it. Without them, an exception unwinding through
    // this frame would hand its catcher our XMM6-XMM15 instead of its own.
    asm.push(Reg::Rbp);
    let mut unwind_pushed = Vec::with_capacity(saved_regs.len() + 1);
    unwind_pushed.push(((asm.pos() - fn_start) as u8, Reg::Rbp as u8));
    asm.mov_rr(Reg::Rbp, Reg::Rsp);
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
        asm.store_upd_rbp(disp, x);
        // RSP after the allocation is `total_frame` bytes below RBP.
        let from_rsp = (total_frame as i64 + disp as i64) as u32;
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
    let int_param_regs = [Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9];
    let flt_param_regs = [Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm2, Xmm::Xmm3];
    let mut param_moves: Vec<(Loc, Reg)> = Vec::new();
    for (idx, &(vreg, ty)) in f.params.iter().enumerate() {
        let loc = vreg_locs[vreg];
        if idx == 4 {
            // Parameters passed on the stack are loaded once the registers are settled.
            emit_param_moves(asm, std::mem::take(&mut param_moves));
        }
        if idx < 4 {
            match ty {
                IrTy::I64 => param_moves.push((loc, int_param_regs[idx])),
                IrTy::F32 | IrTy::F64 => write_xmm(asm, loc, flt_param_regs[idx]),
            }
        } else {
            let caller_disp = 48 + ((idx - 4) * 8) as i32;
            match loc {
                Loc::Reg(r) => asm.load_rbp(r, caller_disp),
                Loc::Xmm(x) => asm.load_sd_rbp(x, caller_disp),
                Loc::Stack(disp) => {
                    asm.load_rbp(Reg::Rax, caller_disp);
                    asm.store_rbp(disp, Reg::Rax);
                }
                Loc::FrameAddr(_) | Loc::Imm(_) => unreachable!("parameter with no location"),
            }
        }
    }

    emit_param_moves(asm, std::mem::take(&mut param_moves));
    let frame = Frame { saved_xmms, xmm_save_disps, saved_regs, alloc: sub_rsp_bytes };
    emit_body(asm, f, externs, thread_locals, relocs, internal_calls, &slot_disps, vreg_locs, Some(&frame));
    unwind_info
}

/// Lay out the used slots so that slots whose lives do not overlap share
/// memory. A slot's life is the range of blocks, in layout order, that mention an address
/// inside it, widened to cover every loop it meets: a value stored in it can only be read
/// back along a path that stays inside that range. A slot whose address is stored, passed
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
                    Instr::Load { addr, .. } => addr == u,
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
        return;
    }
    js.sort_unstable_by_key(|j| j.start);

    // Jumps to jumps go to the last one's target. A cycle of jumps stops where it started
    // looking (any jump in a cycle is as good as another).
    let jmp_at: std::collections::HashMap<usize, usize> =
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
    let targeted: std::collections::HashSet<usize> =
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
    let fits = |j: &JumpIns| (-128..=127).contains(&(j.target as i64 - j.end() as i64));
    let old = asm.code.split_off(start);
    let mut out: Vec<u8> = Vec::with_capacity(old.len());
    let mut cut: Vec<(usize, usize)> = Vec::with_capacity(js.len());
    let mut saved = 0usize;
    let mut from = 0usize; // index into `old`
    // For each kept jump: its new displacement position and whether that is one byte.
    let mut placed: Vec<Option<(usize, bool)>> = Vec::with_capacity(js.len());
    for j in &js {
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
                let short = !j.fixed && fits(j);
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
    asm.code.extend_from_slice(&out);
    let map = |p: usize| -> usize {
        // bytes saved by changed jumps that end at or before `p`
        let k = cut.partition_point(|&(end, _)| end <= p);
        if k == 0 { p } else { p - cut[k - 1].1 }
    };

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
    mems: std::collections::HashMap<(usize, usize), Mem>,
    skip: std::collections::HashSet<(usize, usize)>,
}

fn fold_addresses(f: &IrFn, uses: &[usize], locs: &[Loc]) -> Folded {
    let mut out = Folded { mems: Default::default(), skip: Default::default() };
    let reg = |v: VReg| if let Loc::Reg(r) = locs[v] { Some(r) } else { None };
    // An instruction that emits nothing: a constant or slot address made at each use.
    let codeless = |ins: &Instr| match *ins {
        Instr::Pos { .. } => true,
        Instr::ConstInt { dst, .. } | Instr::SlotAddr { dst, .. } | Instr::AddImm { dst, .. } => {
            matches!(locs[dst], Loc::Imm(_) | Loc::FrameAddr(_))
        }
        _ => false,
    };
    for (bi, bb) in f.blocks.iter().enumerate() {
        // The instruction before `at` that emits code, if any.
        let before = |at: usize| -> Option<usize> { (0..at).rev().find(|&j| !codeless(&bb.instrs[j])) };
        for k in 1..bb.instrs.len() {
            let addr = match bb.instrs[k] {
                Instr::Load { addr, .. } | Instr::Store { addr, .. } => addr,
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
            if let Some((m, with_shift)) = mem {
                out.mems.insert((bi, k), m);
                out.skip.insert((bi, d));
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
    /// The `sub rsp` of the prologue, undone first by the epilogue.
    alloc: usize,
}

fn teardown(asm: &mut Asm, frame: Option<&Frame>) {
    if let Some(fr) = frame {
        emit_frame_teardown(asm, &fr.saved_xmms, &fr.xmm_save_disps, &fr.saved_regs, fr.alloc);
    }
}

fn emit_param_moves_frameless(asm: &mut Asm, f: &IrFn, vreg_locs: &[Loc]) {
    let int_param_regs = [Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9];
    let flt_param_regs = [Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm2, Xmm::Xmm3];
    let mut param_moves: Vec<(Loc, Reg)> = Vec::new();
    for (idx, &(vreg, ty)) in f.params.iter().enumerate() {
        let loc = vreg_locs[vreg];
        match ty {
            IrTy::I64 => param_moves.push((loc, int_param_regs[idx])),
            IrTy::F32 | IrTy::F64 => write_xmm(asm, loc, flt_param_regs[idx]),
        }
    }
    emit_param_moves(asm, param_moves);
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
    frame: Option<&Frame>,
) -> FnUnwindInfo {
    let slot_disps = slot_disps.to_vec();
    let vreg_use_count = count_uses(f);
    let placement = regalloc::Placement::one_place_per_value(vreg_locs);
    let folded = fold_addresses(f, &vreg_use_count, placement.at(0, 0));
    // The last block that produces code; a return there falls into the epilogue.
    let last_emitted = f
        .blocks
        .iter()
        .rposition(|b| !(b.instrs.is_empty() && matches!(b.term, Terminator::None)));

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

    for (idx, bb) in f.blocks.iter().enumerate() {
        bb_offsets[bb.id] = asm.pos();
        // Where values are found while this block's ending runs.
        let vreg_locs = placement.at(bb.id, bb.instrs.len());
        if bb.instrs.is_empty() && matches!(bb.term, Terminator::None) {
            continue;
        }

        let fused_cmp = fused_compare(bb, &vreg_use_count);

        // The block's code belongs to the statement it starts in, when that is not the one the
        // marks already say (see `starts_in`).
        if let Some((file, line, col, called_from)) = starts_in[idx]
            && written_at != starts_in[idx]
        {
            let at = asm.pos();
            if asm.line_marks.last().is_some_and(|m| m.0 == at) {
                asm.line_marks.pop();
            }
            asm.line_marks.push((at, file, line, col, called_from));
            written_at = starts_in[idx];
        }

        let emit_len = if fused_cmp.is_some() {
            bb.instrs.len() - 1
        } else {
            bb.instrs.len()
        };
        for (k, ins) in bb.instrs[..emit_len].iter().enumerate() {
            if folded.skip.contains(&(idx, k)) {
                continue;
            }
            // A statement starts here. Of several with no code between them, the last wins.
            if let Instr::Pos { file, line, col, called_from } = *ins {
                let at = asm.pos();
                if asm.line_marks.last().is_some_and(|m| m.0 == at) {
                    asm.line_marks.pop();
                }
                asm.line_marks.push((at, file, line, col, called_from));
                written_at = Some((file, line, col, called_from));
                continue;
            }
            emit_instr(
                asm,
                folded.mems.get(&(idx, k)).copied(),
                ins,
                &slot_disps,
                placement.at(bb.id, k),
                &f.vreg_types,
                externs,
                thread_locals,
                relocs,
                internal_calls,
            );
        }
        let next_bb_id = f.blocks.get(idx + 1).map(|b| b.id);
        match &bb.term {
            Terminator::None => {}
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
                let cc = if let Some((lhs, rhs, cmp_cc)) = fused_cmp {
                    let lhs_reg = in_reg(asm, vreg_locs[lhs], Reg::Rax);
                    match vreg_locs[rhs] {
                        Loc::Imm(val) if i32::try_from(val).is_ok() => {
                            asm.cmp_ri32(lhs_reg, val as i32)
                        }
                        Loc::Reg(r) => asm.cmp_rr(lhs_reg, r),
                        loc => {
                            read_vreg(asm, Reg::R11, loc);
                            asm.cmp_rr(lhs_reg, Reg::R11);
                        }
                    }
                    cmp_cc
                } else {
                    match vreg_locs[*cond] {
                        Loc::Reg(r) => asm.test_rr(r, r),
                        loc => {
                            read_vreg(asm, Reg::Rax, loc);
                            asm.test_rr(Reg::Rax, Reg::Rax);
                        }
                    }
                    Cond::Ne
                };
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
            }
            Terminator::Ret(opt_v) => {
                if let Some((vreg, ty)) = opt_v {
                    match ty {
                        IrTy::I64 => read_vreg(asm, Reg::Rax, vreg_locs[*vreg]),
                        IrTy::F32 | IrTy::F64 => read_xmm(asm, Xmm::Xmm0, vreg_locs[*vreg]),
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
                for (idx, &(vreg, ty)) in args.iter().enumerate().skip(4) {
                    stack_arg_to_rax(asm, vreg, ty, vreg_locs);
                    asm.store_rbp(48 + ((idx - 4) * 8) as i32, Reg::Rax);
                }
                if let TailTarget::Indirect(callee) = target {
                    read_vreg(asm, Reg::R11, vreg_locs[*callee]);
                }
                load_register_args(asm, args, vreg_locs);
                // The teardown only touches callee-saved registers, RSP and RBP, so the
                // argument registers and R11 survive into the callee.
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
                    TailTarget::Indirect(_) => asm.jmp_r(Reg::R11),
                }
            }
        }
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

    // Nothing reaches the epilogue when every path ends in a tail call.
    let last_falls_through = match last_emitted {
        Some(i) => matches!(f.blocks[i].term, Terminator::None),
        None => true,
    };
    if !epilogue_patches.is_empty() || falls_into_epilogue || last_falls_through {
        teardown(asm, frame);
        asm.ret();
    }
    FnUnwindInfo::default()
}

/// Restore callee-saved XMM and GPR registers and pop the frame, leaving RSP pointing at the
/// return address. Followed by `ret`, or by `jmp` for a tail call. Both share this exact
/// sequence so the Windows unwinder recognizes either as an epilogue.
fn emit_frame_teardown(
    asm: &mut Asm,
    saved_xmms: &[Xmm],
    xmm_save_disps: &[i32],
    saved_regs: &[Reg],
    alloc: usize,
) {
    for (&x, &disp) in saved_xmms.iter().zip(xmm_save_disps.iter()) {
        asm.load_upd_rbp(x, disp);
    }
    // RSP is where the prologue left it, so undoing the allocation reaches the pushes. This
    // is the epilogue form Windows recognises: `add rsp, N`, the pops, then `ret` or `jmp`.
    if alloc > 0 {
        asm.add_ri32(Reg::Rsp, alloc as i32);
    }
    for &r in saved_regs.iter().rev() {
        asm.pop(r);
    }
    asm.pop(Reg::Rbp);
}

fn emit_instr(
    asm: &mut Asm,
    folded_mem: Option<Mem>,
    ins: &Instr,
    slot_disps: &[i32],
    vreg_locs: &[Loc],
    vreg_types: &[IrTy],
    externs: &[IrExtern],
    thread_locals: &[bool],
    relocs: &mut Vec<Reloc>,
    internal_calls: &mut Vec<(usize, FnId)>,
) {
    // A value with no location has no code at its definition; each use produces it.
    if let Instr::ConstInt { dst, .. } | Instr::SlotAddr { dst, .. } | Instr::AddImm { dst, .. } = ins
        && matches!(vreg_locs[*dst], Loc::FrameAddr(_) | Loc::Imm(_)) {
            return;
        }
    match ins {
        // Recorded by the caller as a line mark; it has no code.
        Instr::Pos { .. } => {}
        Instr::ConstInt { dst, val } => match vreg_locs[*dst] {
            Loc::Reg(r) => asm.mov_ri64(r, *val),
            loc => {
                asm.mov_ri64(Reg::Rax, *val);
                write_vreg(asm, loc, Reg::Rax);
            }
        },
        Instr::ConstFloat { dst, val } => {
            if vreg_types[*dst] == IrTy::F32 {
                let bits = (*val as f32).to_bits() as u64 as i64;
                asm.mov_ri64(Reg::Rax, bits);
            } else {
                asm.mov_ri64(Reg::Rax, val.to_bits() as i64);
            }
            write_vreg(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::Copy { dst, src } => match (vreg_locs[*dst], vreg_locs[*src]) {
            (Loc::Reg(d), s @ (Loc::FrameAddr(_) | Loc::Imm(_))) => read_vreg(asm, d, s),
            (d, s @ (Loc::FrameAddr(_) | Loc::Imm(_))) => {
                read_vreg(asm, Reg::Rax, s);
                write_vreg(asm, d, Reg::Rax);
            }
            (Loc::FrameAddr(_) | Loc::Imm(_), _) => {
                unreachable!("copy into a value that has no location")
            }
            (Loc::Reg(d), Loc::Reg(s)) => asm.mov_rr(d, s),
            (Loc::Reg(d), Loc::Stack(sd)) => asm.load_rbp(d, sd),
            (Loc::Stack(dd), Loc::Reg(s)) => asm.store_rbp(dd, s),
            (Loc::Xmm(d), Loc::Xmm(s)) => asm.movsd_rr(d, s),
            (Loc::Xmm(d), Loc::Stack(sd)) => asm.load_sd_rbp(d, sd),
            (Loc::Stack(dd), Loc::Xmm(s)) => asm.store_sd_rbp(dd, s),
            (Loc::Reg(d), Loc::Xmm(s)) => asm.movq_r_xmm(d, s),
            (Loc::Xmm(d), Loc::Reg(s)) => asm.movq_xmm_r(d, s),
            (Loc::Stack(dd), Loc::Stack(sd)) => {
                if dd != sd {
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
            if *size == MemSize::F64 {
                match vreg_locs[*dst] {
                    Loc::Xmm(x) => asm.load_sd_mem(x, mem),
                    Loc::Stack(disp) => {
                        asm.load_sd_mem(Xmm::Xmm0, mem);
                        asm.store_sd_rbp(disp, Xmm::Xmm0);
                    }
                    Loc::Reg(r) => asm.load64(r, mem),
                    Loc::FrameAddr(_) | Loc::Imm(_) => {
                        unreachable!("load into a value that has no location")
                    }
                }
            } else if *size == MemSize::F32 {
                match vreg_locs[*dst] {
                    Loc::Xmm(x) => asm.load_ss_mem(x, mem),
                    Loc::Stack(disp) => {
                        asm.load_ss_mem(Xmm::Xmm0, mem);
                        asm.store_sd_rbp(disp, Xmm::Xmm0);
                    }
                    Loc::Reg(r) => asm.load32_u(r, mem),
                    Loc::FrameAddr(_) | Loc::Imm(_) => {
                        unreachable!("load into a value that has no location")
                    }
                }
            } else {
                let dst_reg = result_reg(vreg_locs[*dst]);
                match size {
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
                    Loc::Xmm(x) => asm.store_sd_mem(mem, x),
                    loc => {
                        read_xmm(asm, Xmm::Xmm0, loc);
                        asm.store_sd_mem(mem, Xmm::Xmm0);
                    }
                }
            } else if *size == MemSize::F32 {
                match vreg_locs[*val] {
                    Loc::Xmm(x) => asm.store_ss_mem(mem, x),
                    loc => {
                        read_xmm(asm, Xmm::Xmm0, loc);
                        asm.store_ss_mem(mem, Xmm::Xmm0);
                    }
                }
            } else {
                let val_reg = in_reg(asm, vreg_locs[*val], Reg::Rax);
                match size {
                    MemSize::B1 => asm.store8(mem, val_reg),
                    MemSize::B2 => asm.store16(mem, val_reg),
                    MemSize::B4 | MemSize::F32 => asm.store32(mem, val_reg),
                    MemSize::B8 | MemSize::F64 => asm.store64(mem, val_reg),
                }
            }
        }
        Instr::MemCopy { dst, src, size } => {
            if *size == 0 {
                return;
            }
            read_vreg(asm, Reg::R10, vreg_locs[*dst]);
            read_vreg(asm, Reg::R11, vreg_locs[*src]);
            if *size <= INLINE_BLOCK_BYTES {
                // Sixteen bytes at a time through XMM0, then at most one move each of 8, 4,
                // 2 and 1 bytes. Offsets are fixed, so neither pointer is stepped, and each
                // chunk is loaded in full before it is stored.
                let mut rem = *size;
                let mut off = 0i32;
                while rem >= 16 {
                    asm.movups_load(Xmm::Xmm0, Mem::at(Reg::R11, off));
                    asm.movups_store(Mem::at(Reg::R10, off), Xmm::Xmm0);
                    off += 16;
                    rem -= 16;
                }
                for chunk in [8usize, 4, 2, 1] {
                    if rem >= chunk {
                        asm.load_at(chunk, Reg::Rax, Mem::at(Reg::R11, off));
                        asm.store_at(chunk, Mem::at(Reg::R10, off), Reg::Rax);
                        off += chunk as i32;
                        rem -= chunk;
                    }
                }
            } else {
                // A loop of 32 bytes a step through XMM0, counted in RCX, then fixed-offset moves
                // of 16, 8, 4, 2 and 1 bytes from where it stopped. (Eight bytes a step made a
                // 208-byte record cost 26 trips round the loop.)
                asm.mov_ri64(Reg::Rcx, (*size / 32) as i64);
                let loop_top = asm.pos();
                asm.movups_load(Xmm::Xmm0, Mem::at(Reg::R11, 0));
                asm.movups_store(Mem::at(Reg::R10, 0), Xmm::Xmm0);
                asm.movups_load(Xmm::Xmm0, Mem::at(Reg::R11, 16));
                asm.movups_store(Mem::at(Reg::R10, 16), Xmm::Xmm0);
                asm.add_ri32(Reg::R10, 32);
                asm.add_ri32(Reg::R11, 32);
                asm.sub_ri32(Reg::Rcx, 1);
                let j = asm.jcc_rel32(Cond::Ne);
                asm.patch_rel32(j, loop_top);
                let mut rem = *size % 32;
                let mut off = 0i32;
                for chunk in [16usize, 8, 4, 2, 1] {
                    if rem >= chunk {
                        if chunk == 16 {
                            asm.movups_load(Xmm::Xmm0, Mem::at(Reg::R11, off));
                            asm.movups_store(Mem::at(Reg::R10, off), Xmm::Xmm0);
                        } else {
                            asm.load_at(chunk, Reg::Rax, Mem::at(Reg::R11, off));
                            asm.store_at(chunk, Mem::at(Reg::R10, off), Reg::Rax);
                        }
                        off += chunk as i32;
                        rem -= chunk;
                    }
                }
            }
        }
        Instr::MemZero { dst, size } => {
            if *size == 0 {
                return;
            }
            read_vreg(asm, Reg::R10, vreg_locs[*dst]);
            if *size <= INLINE_BLOCK_BYTES {
                let mut rem = *size;
                let mut off = 0i32;
                if rem >= 16 {
                    asm.xorps_self(Xmm::Xmm0);
                }
                while rem >= 16 {
                    asm.movups_store(Mem::at(Reg::R10, off), Xmm::Xmm0);
                    off += 16;
                    rem -= 16;
                }
                if rem > 0 {
                    asm.mov_ri64(Reg::Rax, 0);
                }
                for chunk in [8usize, 4, 2, 1] {
                    if rem >= chunk {
                        asm.store_at(chunk, Mem::at(Reg::R10, off), Reg::Rax);
                        off += chunk as i32;
                        rem -= chunk;
                    }
                }
            } else {
                // As for a copy: 32 bytes a step, then fixed-offset stores of what is left.
                asm.xorps_self(Xmm::Xmm0);
                asm.mov_ri64(Reg::Rax, 0);
                asm.mov_ri64(Reg::Rcx, (*size / 32) as i64);
                let loop_top = asm.pos();
                asm.movups_store(Mem::at(Reg::R10, 0), Xmm::Xmm0);
                asm.movups_store(Mem::at(Reg::R10, 16), Xmm::Xmm0);
                asm.add_ri32(Reg::R10, 32);
                asm.sub_ri32(Reg::Rcx, 1);
                let j = asm.jcc_rel32(Cond::Ne);
                asm.patch_rel32(j, loop_top);
                let mut rem = *size % 32;
                let mut off = 0i32;
                for chunk in [16usize, 8, 4, 2, 1] {
                    if rem >= chunk {
                        if chunk == 16 {
                            asm.movups_store(Mem::at(Reg::R10, off), Xmm::Xmm0);
                        } else {
                            asm.store_at(chunk, Mem::at(Reg::R10, off), Reg::Rax);
                        }
                        off += chunk as i32;
                        rem -= chunk;
                    }
                }
            }
        }
        Instr::AddImm { dst, src, imm } => {
            let target_r = result_reg(vreg_locs[*dst]);
            if let Loc::Reg(src_r) = vreg_locs[*src] {
                if src_r != target_r && *imm != 0 {
                    asm.lea_reg_disp(target_r, src_r, *imm as i32);
                } else {
                    if src_r != target_r {
                        asm.mov_rr(target_r, src_r);
                    }
                    if *imm != 0 {
                        asm.add_ri32(target_r, *imm as i32);
                    }
                }
            } else {
                read_vreg(asm, target_r, vreg_locs[*src]);
                if *imm != 0 {
                    asm.add_ri32(target_r, *imm as i32);
                }
            }
            finish(asm, vreg_locs[*dst], Reg::Rax);
        }
        Instr::MulImm { dst, src, imm } => {
            let src_r = in_reg(asm, vreg_locs[*src], Reg::Rax);
            let target_r = result_reg(vreg_locs[*dst]);
            asm.imul_rri(target_r, src_r, *imm);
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
                asm.setcc_al(Cond::E);
                asm.movzx_rax_al();
                write_vreg(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::I64, UnaryOp::Popcnt) => {
                let src_r = in_reg(asm, vreg_locs[*src], Reg::R11);
                let target_r = result_reg(vreg_locs[*dst]);
                asm.popcnt_rr(target_r, src_r);
                finish(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::I64, UnaryOp::Ctz) => {
                read_vreg(asm, Reg::R11, vreg_locs[*src]);
                asm.mov_ri64(Reg::Rax, 64);
                asm.test_rr(Reg::R11, Reg::R11);
                let p = asm.jcc_rel32(Cond::E);
                asm.bsf_rr(Reg::Rax, Reg::R11);
                let done = asm.pos();
                asm.patch_rel32(p, done);
                write_vreg(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::I64, UnaryOp::Clz) => {
                read_vreg(asm, Reg::R11, vreg_locs[*src]);
                asm.mov_ri64(Reg::Rax, 64);
                asm.test_rr(Reg::R11, Reg::R11);
                let p = asm.jcc_rel32(Cond::E);
                asm.bsr_rr(Reg::Rdx, Reg::R11);
                asm.mov_ri64(Reg::Rax, 63);
                asm.sub_rr(Reg::Rax, Reg::Rdx);
                let done = asm.pos();
                asm.patch_rel32(p, done);
                write_vreg(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::F32, UnaryOp::Neg) => {
                read_vreg(asm, Reg::Rax, vreg_locs[*src]);
                asm.mov_ri64(Reg::R11, 0x80000000u32 as i64);
                asm.xor_rr(Reg::Rax, Reg::R11);
                write_vreg(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::F64, UnaryOp::Neg) => {
                read_vreg(asm, Reg::Rax, vreg_locs[*src]);
                asm.mov_ri64(Reg::R11, i64::MIN);
                asm.xor_rr(Reg::Rax, Reg::R11);
                write_vreg(asm, vreg_locs[*dst], Reg::Rax);
            }
            (IrTy::F32, UnaryOp::Sqrt) => {
                let dst_x = match vreg_locs[*dst] {
                    Loc::Xmm(d) => d,
                    _ => Xmm::Xmm0,
                };
                read_xmm(asm, dst_x, vreg_locs[*src]);
                asm.sqrtss(dst_x, dst_x);
                if !matches!(vreg_locs[*dst], Loc::Xmm(_)) {
                    write_xmm(asm, vreg_locs[*dst], dst_x);
                }
            }
            (IrTy::F64, UnaryOp::Sqrt) => {
                let src_x = match vreg_locs[*src] {
                    Loc::Xmm(x) => x,
                    loc => {
                        read_xmm(asm, Xmm::Xmm0, loc);
                        Xmm::Xmm0
                    }
                };
                match vreg_locs[*dst] {
                    Loc::Xmm(d) => asm.sqrtsd(d, src_x),
                    loc => {
                        asm.sqrtsd(Xmm::Xmm0, src_x);
                        write_xmm(asm, loc, Xmm::Xmm0);
                    }
                }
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
            IrTy::I64 => {
                let d = vreg_locs[*dst];
                let l = vreg_locs[*lhs];
                let r = vreg_locs[*rhs];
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
                        let apply = |asm: &mut Asm, a: Reg, b: Reg| match op {
                            BinaryOp::Add => asm.add_rr(a, b),
                            BinaryOp::Sub => asm.sub_rr(a, b),
                            BinaryOp::Mul => asm.imul_rr(a, b),
                            BinaryOp::BitAnd => asm.and_rr(a, b),
                            BinaryOp::BitOr => asm.or_rr(a, b),
                            _ => asm.xor_rr(a, b),
                        };
                        if r_reg == Some(t) && l_reg != Some(t) {
                            // The right operand already sits in the result register, so
                            // the left one cannot be moved in first.
                            if *op == BinaryOp::Sub {
                                read_vreg(asm, Reg::Rax, l);
                                asm.sub_rr(Reg::Rax, t);
                                asm.mov_rr(t, Reg::Rax);
                            } else {
                                let other = in_reg(asm, l, Reg::R11);
                                apply(asm, t, other);
                            }
                        } else {
                            read_vreg(asm, t, l);
                            match (op, r) {
                                (BinaryOp::Add, Loc::Imm(v)) if i32::try_from(v).is_ok() => {
                                    asm.add_ri32(t, v as i32)
                                }
                                (BinaryOp::Sub, Loc::Imm(v)) if i32::try_from(v).is_ok() => {
                                    asm.sub_ri32(t, v as i32)
                                }
                                _ => {
                                    let other = in_reg(asm, r, Reg::R11);
                                    apply(asm, t, other);
                                }
                            }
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
                        if let Loc::Imm(n) = r {
                            read_vreg(asm, t, l);
                            asm.rot_imm8(t, left, wide, n as u8);
                        } else {
                            read_vreg(asm, Reg::Rcx, r);
                            read_vreg(asm, t, l);
                            asm.rot_cl(t, left, wide);
                        }
                        finish(asm, d, Reg::Rax);
                    }
                    BinaryOp::Shl | BinaryOp::Shr => {
                        // The count goes to CL first, so it survives if it shares the
                        // result register.
                        read_vreg(asm, Reg::Rcx, r);
                        read_vreg(asm, t, l);
                        match (op, *signed) {
                            (BinaryOp::Shl, _) => asm.shl_cl(t),
                            (_, true) => asm.sar_cl(t),
                            (_, false) => asm.shr_cl(t),
                        }
                        finish(asm, d, Reg::Rax);
                    }
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge => {
                        let a = in_reg(asm, l, Reg::Rax);
                        match r {
                            Loc::Imm(v) if i32::try_from(v).is_ok() => asm.cmp_ri32(a, v as i32),
                            Loc::Reg(x) => asm.cmp_rr(a, x),
                            loc => {
                                read_vreg(asm, Reg::R11, loc);
                                asm.cmp_rr(a, Reg::R11);
                            }
                        }
                        let cc = cmp_op_to_cond(*op, *signed).expect("comparison");
                        asm.setcc_al(cc);
                        asm.movzx_rax_al();
                        write_vreg(asm, d, Reg::Rax);
                    }
                    BinaryOp::And | BinaryOp::Or => unreachable!(),
                }
            }
            IrTy::F32 | IrTy::F64 => {
                let is_f32 = *ty == IrTy::F32;
                let rhs_x = match vreg_locs[*rhs] {
                    Loc::Xmm(x) => x,
                    loc => {
                        read_xmm(asm, Xmm::Xmm1, loc);
                        Xmm::Xmm1
                    }
                };
                match op {
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                        let dst_x = match vreg_locs[*dst] {
                            Loc::Xmm(d) if d != rhs_x => d,
                            _ => Xmm::Xmm0,
                        };
                        read_xmm(asm, dst_x, vreg_locs[*lhs]);
                        match (is_f32, op) {
                            (true, BinaryOp::Add) => asm.addss(dst_x, rhs_x),
                            (true, BinaryOp::Sub) => asm.subss(dst_x, rhs_x),
                            (true, BinaryOp::Mul) => asm.mulss(dst_x, rhs_x),
                            (true, BinaryOp::Div) => asm.divss(dst_x, rhs_x),
                            (false, BinaryOp::Add) => asm.addsd(dst_x, rhs_x),
                            (false, BinaryOp::Sub) => asm.subsd(dst_x, rhs_x),
                            (false, BinaryOp::Mul) => asm.mulsd(dst_x, rhs_x),
                            (false, BinaryOp::Div) => asm.divsd(dst_x, rhs_x),
                            _ => unreachable!(),
                        }
                        write_xmm(asm, vreg_locs[*dst], dst_x);
                    }
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge => {
                        let lhs_x = match vreg_locs[*lhs] {
                            Loc::Xmm(x) => x,
                            loc => {
                                read_xmm(asm, Xmm::Xmm0, loc);
                                Xmm::Xmm0
                            }
                        };
                        // A NaN operand makes the compare "unordered": ZF = PF = CF = 1.
                        // "Above" (CF = 0) is then false, so `<` and `<=` are emitted as
                        // `>` and `>=` with the operands swapped. `==` and `!=` test parity.
                        let (first, second) = match op {
                            BinaryOp::Lt | BinaryOp::Le => (rhs_x, lhs_x),
                            _ => (lhs_x, rhs_x),
                        };
                        if is_f32 {
                            asm.ucomiss(first, second);
                        } else {
                            asm.ucomisd(first, second);
                        }
                        match op {
                            BinaryOp::Lt | BinaryOp::Gt => {
                                asm.setcc_al(Cond::A);
                                asm.movzx_rax_al();
                            }
                            BinaryOp::Le | BinaryOp::Ge => {
                                asm.setcc_al(Cond::Ae);
                                asm.movzx_rax_al();
                            }
                            BinaryOp::Eq | BinaryOp::Ne => {
                                // Eq: ZF && !PF. Ne: !ZF || PF. `setcc`, `movzx` and `mov`
                                // leave the flags alone, so both are read from one compare.
                                let (zero, parity) = if *op == BinaryOp::Eq {
                                    (Cond::E, Cond::Np)
                                } else {
                                    (Cond::Ne, Cond::P)
                                };
                                asm.setcc_al(zero);
                                asm.movzx_rax_al();
                                asm.mov_rr(Reg::R11, Reg::Rax);
                                asm.setcc_al(parity);
                                asm.movzx_rax_al();
                                if *op == BinaryOp::Eq {
                                    asm.and_rr(Reg::Rax, Reg::R11);
                                } else {
                                    asm.or_rr(Reg::Rax, Reg::R11);
                                }
                            }
                            _ => unreachable!(),
                        }
                        write_vreg(asm, vreg_locs[*dst], Reg::Rax);
                    }
                    _ => unreachable!(),
                }
            }
        },
        Instr::IntToFloat { dst, src, signed } => {
            let is_f32 = vreg_types[*dst] == IrTy::F32;
            let src_r = in_reg(asm, vreg_locs[*src], Reg::Rax);
            let dst_x = match vreg_locs[*dst] {
                Loc::Xmm(d) => d,
                _ => Xmm::Xmm0,
            };
            let convert = |asm: &mut Asm, from: Reg| {
                if is_f32 {
                    asm.cvtsi2ss(dst_x, from);
                } else {
                    asm.cvtsi2sd(dst_x, from);
                }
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
                if is_f32 {
                    asm.addss(dst_x, dst_x);
                } else {
                    asm.addsd(dst_x, dst_x);
                }
                asm.patch_rel32(done, asm.pos());
            }
            if !matches!(vreg_locs[*dst], Loc::Xmm(_)) {
                write_xmm(asm, vreg_locs[*dst], Xmm::Xmm0);
            }
        }
        Instr::FloatToInt { dst, src, size, signed } => {
            let is_f32 = vreg_types[*src] == IrTy::F32;
            let src_x = match vreg_locs[*src] {
                Loc::Xmm(x) => x,
                loc => {
                    read_xmm(asm, Xmm::Xmm0, loc);
                    Xmm::Xmm0
                }
            };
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
            if is_f32 {
                asm.cvttss2si(Reg::Rax, src_x);
            } else {
                asm.cvttsd2si(Reg::Rax, src_x);
            }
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
                asm.cvtss2sd(Xmm::Xmm0, src_x);
                Xmm::Xmm0
            } else {
                src_x
            };
            let to_zero;
            if bits == 64 && !*signed {
                // Below 2^63 here means negative, or NaN: both give zero.
                asm.mov_ri64(Reg::R11, 0x43E0_0000_0000_0000); // 2^63 as an f64
                asm.movq_xmm_r(Xmm::Xmm1, Reg::R11);
                asm.ucomisd(wide, Xmm::Xmm1);
                to_zero = asm.jcc_rel32(Cond::B);
                // From 2^63 up: convert the part above 2^63 and put the top bit back. If
                // even that part does not fit, the value is 2^64 or more.
                if wide != Xmm::Xmm0 {
                    asm.movsd_rr(Xmm::Xmm0, wide);
                }
                asm.subsd(Xmm::Xmm0, Xmm::Xmm1);
                asm.cvttsd2si(Reg::Rax, Xmm::Xmm0);
                asm.mov_ri64(Reg::R11, i64::MIN);
                asm.cmp_rr(Reg::Rax, Reg::R11);
                to_max.push(asm.jcc_rel32(Cond::E));
                asm.xor_rr(Reg::Rax, Reg::R11);
                to_done.push(asm.jmp_rel32());
            } else {
                asm.xorps_self(Xmm::Xmm1);
                asm.ucomisd(wide, Xmm::Xmm1);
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
            let src_x = match vreg_locs[*src] {
                Loc::Xmm(x) => x,
                loc => {
                    read_xmm(asm, Xmm::Xmm0, loc);
                    Xmm::Xmm0
                }
            };
            match vreg_locs[*dst] {
                Loc::Xmm(d) => {
                    if *to_f32 {
                        asm.cvtsd2ss(d, src_x);
                    } else {
                        asm.cvtss2sd(d, src_x);
                    }
                }
                loc => {
                    if *to_f32 {
                        asm.cvtsd2ss(Xmm::Xmm0, src_x);
                    } else {
                        asm.cvtss2sd(Xmm::Xmm0, src_x);
                    }
                    write_xmm(asm, loc, Xmm::Xmm0);
                }
            }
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
        Instr::Call {
            dst,
            fn_id,
            args,
            ret_ty,
        } => {
            load_call_args(asm, args, vreg_locs);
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
            load_call_args(asm, args, vreg_locs);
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
        } => {
            read_vreg(asm, Reg::R11, vreg_locs[*callee]);
            load_call_args(asm, args, vreg_locs);
            asm.call_r(Reg::R11);
            store_call_ret(asm, *dst, *ret_ty, vreg_locs);
        }
        // Atomics: the address goes in RCX, a value in RAX (RDX for the new value of a
        // compare-exchange, R8 for the operand of a fetch-and-combine loop), and a result comes
        // back in RAX, extended to 64 bits as its type is held.
        Instr::Intrinsic { op: Intrinsic::AtomicLoad { bytes, signed, .. }, dst, args } => {
            read_vreg(asm, Reg::Rcx, vreg_locs[args[0]]);
            match (bytes, signed) {
                (1, false) => asm.load8_u(Reg::Rax, Reg::Rcx),
                (1, true) => asm.load8_s(Reg::Rax, Reg::Rcx),
                (2, false) => asm.load16_u(Reg::Rax, Reg::Rcx),
                (2, true) => asm.load16_s(Reg::Rax, Reg::Rcx),
                (4, false) => asm.load32_u(Reg::Rax, Reg::Rcx),
                (4, true) => asm.load32_s(Reg::Rax, Reg::Rcx),
                _ => asm.load64(Reg::Rax, Reg::Rcx),
            }
            write_vreg(asm, vreg_locs[dst.expect("a load gives a value")], Reg::Rax);
        }
        Instr::Intrinsic { op: Intrinsic::AtomicStore { bytes, order }, args, .. } => {
            read_vreg(asm, Reg::Rcx, vreg_locs[args[0]]);
            read_vreg(asm, Reg::Rax, vreg_locs[args[1]]);
            if *order == MemOrder::SeqCst {
                asm.xchg_rcx(*bytes as usize, Reg::Rax);
            } else {
                match bytes {
                    1 => asm.store8(Reg::Rcx, Reg::Rax),
                    2 => asm.store16(Reg::Rcx, Reg::Rax),
                    4 => asm.store32(Reg::Rcx, Reg::Rax),
                    _ => asm.store64(Reg::Rcx, Reg::Rax),
                }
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
                asm.mfence();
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
            read_vreg(asm, Reg::Rax, vreg_locs[args[0]]);
            asm.prefetcht0(Reg::Rax);
        }
        Instr::Intrinsic { op: Intrinsic::Fault, .. } => unreachable!("a fault is made only for the compile-time interpreter"),
        Instr::Intrinsic { op: Intrinsic::DebugBuild, .. } => unreachable!("`debug_build()` is lowered to a constant"),
        Instr::Intrinsic { op: Intrinsic::Simd(op), args, .. } => {
            read_vreg(asm, Reg::Rcx, vreg_locs[args[0]]);
            read_vreg(asm, Reg::Rdx, vreg_locs[args[1]]);
            read_vreg(asm, Reg::R8, vreg_locs[args[2]]);
            match op {
                SimdBinOp::AddF64x2
                | SimdBinOp::SubF64x2
                | SimdBinOp::MulF64x2
                | SimdBinOp::DivF64x2
                | SimdBinOp::AddI32x4
                | SimdBinOp::SubI32x4 => {
                    asm.movupd_load(Xmm::Xmm0, Reg::Rdx);
                    asm.movupd_load(Xmm::Xmm1, Reg::R8);
                    let op2 = match op {
                        SimdBinOp::AddF64x2 => 0x58, // addpd
                        SimdBinOp::SubF64x2 => 0x5C, // subpd
                        SimdBinOp::MulF64x2 => 0x59, // mulpd
                        SimdBinOp::DivF64x2 => 0x5E, // divpd
                        SimdBinOp::AddI32x4 => 0xFE, // paddd
                        SimdBinOp::SubI32x4 => 0xFA, // psubd
                        _ => unreachable!(),
                    };
                    asm.sse2_packed_rr(op2, Xmm::Xmm0, Xmm::Xmm1);
                    asm.movupd_store(Reg::Rcx, Xmm::Xmm0);
                }
                SimdBinOp::AddF64x4
                | SimdBinOp::SubF64x4
                | SimdBinOp::MulF64x4
                | SimdBinOp::DivF64x4
                | SimdBinOp::AddF32x8
                | SimdBinOp::SubF32x8
                | SimdBinOp::MulF32x8
                | SimdBinOp::DivF32x8
                | SimdBinOp::AddI32x8
                | SimdBinOp::SubI32x8 => {
                    let (pp, op2) = match op {
                        SimdBinOp::AddF64x4 => (1, 0x58), // vaddpd
                        SimdBinOp::SubF64x4 => (1, 0x5C), // vsubpd
                        SimdBinOp::MulF64x4 => (1, 0x59), // vmulpd
                        SimdBinOp::DivF64x4 => (1, 0x5E), // vdivpd
                        SimdBinOp::AddF32x8 => (0, 0x58), // vaddps
                        SimdBinOp::SubF32x8 => (0, 0x5C), // vsubps
                        SimdBinOp::MulF32x8 => (0, 0x59), // vmulps
                        SimdBinOp::DivF32x8 => (0, 0x5E), // vdivps
                        SimdBinOp::AddI32x8 => (1, 0xFE), // vpaddd
                        SimdBinOp::SubI32x8 => (1, 0xFA), // vpsubd
                        _ => unreachable!(),
                    };
                    asm.vmovupd_load256(Xmm::Xmm0, Reg::Rdx);
                    asm.vmovupd_load256(Xmm::Xmm1, Reg::R8);
                    asm.avx256_packed_rrr(pp, op2, Xmm::Xmm0, Xmm::Xmm0, Xmm::Xmm1);
                    asm.vmovupd_store256(Reg::Rcx, Xmm::Xmm0);
                    asm.vzeroupper();
                }
            }
        }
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

fn load_call_args(asm: &mut Asm, args: &[(VReg, IrTy)], vreg_locs: &[Loc]) {
    for (idx, &(vreg, ty)) in args.iter().enumerate().skip(4) {
        stack_arg_to_rax(asm, vreg, ty, vreg_locs);
        let sp_disp = 32 + ((idx - 4) * 8) as i32;
        asm.store_rsp(sp_disp, Reg::Rax);
    }
    load_register_args(asm, args, vreg_locs);
}

/// Load the bits of a stack-passed argument into RAX.
fn stack_arg_to_rax(asm: &mut Asm, vreg: VReg, ty: IrTy, vreg_locs: &[Loc]) {
    match ty {
        IrTy::I64 => read_vreg(asm, Reg::Rax, vreg_locs[vreg]),
        IrTy::F32 => {
            read_xmm(asm, Xmm::Xmm0, vreg_locs[vreg]);
            asm.movd_r_xmm(Reg::Rax, Xmm::Xmm0);
        }
        IrTy::F64 => {
            read_xmm(asm, Xmm::Xmm0, vreg_locs[vreg]);
            asm.movq_r_xmm(Reg::Rax, Xmm::Xmm0);
        }
    }
}

/// Where an argument register's value comes from.
#[derive(Clone, Copy)]
enum ArgSrc {
    Int(Loc),
    /// A float goes to its XMM register and is mirrored into the integer one.
    Float(Loc, Xmm, bool),
}

/// Load the first four arguments into RCX/RDX/R8/R9, with floats also in XMM0..XMM3.
/// An argument may itself be sitting in one of those registers, so each move waits until
/// nothing still needs the register it overwrites. A cycle is broken through RAX.
fn load_register_args(asm: &mut Asm, args: &[(VReg, IrTy)], vreg_locs: &[Loc]) {
    let int_regs = [Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9];
    let flt_regs = [Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm2, Xmm::Xmm3];
    let mut moves: Vec<(Reg, ArgSrc)> = Vec::new();
    for (idx, &(vreg, ty)) in args.iter().take(4).enumerate() {
        let src = match ty {
            IrTy::I64 => ArgSrc::Int(vreg_locs[vreg]),
            IrTy::F32 => ArgSrc::Float(vreg_locs[vreg], flt_regs[idx], true),
            IrTy::F64 => ArgSrc::Float(vreg_locs[vreg], flt_regs[idx], false),
        };
        moves.push((int_regs[idx], src));
    }
    let src_reg = |s: &ArgSrc| match s {
        ArgSrc::Int(Loc::Reg(r)) => Some(*r),
        _ => None,
    };
    moves.retain(|(d, s)| src_reg(s) != Some(*d));
    while !moves.is_empty() {
        let ready = (0..moves.len()).find(|&i| {
            !moves.iter().enumerate().any(|(j, (_, s))| j != i && src_reg(s) == Some(moves[i].0))
        });
        match ready {
            Some(i) => {
                let (dst, src) = moves.remove(i);
                match src {
                    ArgSrc::Int(loc) => read_vreg(asm, dst, loc),
                    ArgSrc::Float(loc, x, is_f32) => {
                        read_xmm(asm, x, loc);
                        if is_f32 {
                            asm.movd_r_xmm(dst, x);
                        } else {
                            asm.movq_r_xmm(dst, x);
                        }
                    }
                }
            }
            None => {
                // Every register about to be written is still needed by another move.
                let held = moves[0].0;
                asm.mov_rr(Reg::Rax, held);
                for (_, s) in moves.iter_mut() {
                    if src_reg(s) == Some(held) {
                        *s = ArgSrc::Int(Loc::Reg(Reg::Rax));
                    }
                }
            }
        }
    }
}

/// Move incoming parameters from RCX/RDX/R8/R9 to where the function keeps them, which may
/// be those same registers in another order.
fn emit_param_moves(asm: &mut Asm, mut moves: Vec<(Loc, Reg)>) {
    moves.retain(|(d, s)| !matches!(d, Loc::Reg(r) if r == s));
    while !moves.is_empty() {
        let ready = (0..moves.len()).find(|&i| match moves[i].0 {
            Loc::Reg(d) => !moves.iter().enumerate().any(|(j, (_, s))| j != i && *s == d),
            _ => true,
        });
        match ready {
            Some(i) => {
                let (dst, src) = moves.remove(i);
                write_vreg(asm, dst, src);
            }
            None => {
                let held = match moves[0].0 {
                    Loc::Reg(d) => d,
                    _ => unreachable!("a store is always ready"),
                };
                asm.mov_rr(Reg::Rax, held);
                for (_, s) in moves.iter_mut() {
                    if *s == held {
                        *s = Reg::Rax;
                    }
                }
            }
        }
    }
}

fn store_call_ret(asm: &mut Asm, dst: Option<VReg>, ret_ty: Option<IrTy>, vreg_locs: &[Loc]) {
    if let Some(d) = dst {
        match ret_ty.unwrap_or(IrTy::I64) {
            IrTy::I64 => write_vreg(asm, vreg_locs[d], Reg::Rax),
            IrTy::F32 | IrTy::F64 => write_xmm(asm, vreg_locs[d], Xmm::Xmm0),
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
