//! The processors a program runs on, and the check that says so (`docs/math.md`, "The
//! processors a program runs on"). The compiler assumes one set of instructions, x86-64-v3. The first thing a
//! program does is ask the processor whether it has the set, in instructions every 64-bit
//! processor has: on one that does not, the program names what is missing and ends, and never
//! reaches an instruction the processor does not know. The check picks no code.

use super::emit::{FnUnwindInfo, Reloc, RelocKind};
use super::x86_64::{Asm, Cond, Mem, Reg};
use crate::ir::{IrExtern, StringId};
use crate::types::ExternId;

/// What `cpuid` says of a processor that has the set.
pub mod set {
    /// The highest leaf asked of.
    pub const TOP_LEAF: u32 = 7;
    /// Leaf 1, `ecx`: SSE3, SSSE3, FMA, CX16, SSE4.1, SSE4.2, MOVBE, POPCNT, OSXSAVE, AVX and F16C.
    pub const LEAF_1_ECX: u32 = 1 | 1 << 9 | 1 << 12 | 1 << 13 | 1 << 19 | 1 << 20 | 1 << 22 | 1 << 23 | 1 << 27 | 1 << 28 | 1 << 29;
    /// Leaf 7, `ebx`: BMI1, AVX2 and BMI2.
    pub const LEAF_7_EBX: u32 = 1 << 3 | 1 << 5 | 1 << 8;
    /// Leaf 0x8000_0001, `ecx`: LZCNT.
    pub const EXTENDED_ECX: u32 = 1 << 5;
    /// XCR0: the system keeps the XMM and the YMM registers of a thread it sets aside.
    pub const XCR0: u32 = 0b110;
}

/// The exit code of a program on a processor it cannot run on: Windows' own code for a program
/// that is not for this machine (`net helpmsg 216`).
pub const EXIT_CODE: i64 = 216;

// What is missing is gathered in one word: leaf 1's bits where they are, leaf 7's where they are
// (none is one of leaf 1's), LZCNT moved to bit 6, and bit 2 for what the system does not keep.
const LZCNT: u32 = 1 << 6;
const NOT_KEPT: u32 = 1 << 2;

// What a program asks for only where it has an instruction of it: leaf 1's, where they are.
const AES: u32 = 1 << 25;
const PCLMULQDQ: u32 = 1 << 1;

/// The bits of what `ir` uses past the set.
pub(super) fn more_than_the_set(ir: &crate::ir::IrProgram) -> u32 {
    use crate::ir::{Instr, MathOp};
    ir.functions.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.instrs).fold(0, |all, i| match i {
        Instr::Math { op: MathOp::Aes { .. } | MathOp::AesKey, .. } | Instr::WideMath { op: MathOp::Aes { .. } | MathOp::AesKey, .. } => all | AES,
        Instr::Math { op: MathOp::NoCarry(_), .. } | Instr::WideMath { op: MathOp::NoCarry(_), .. } => all | PCLMULQDQ,
        _ => all,
    })
}

/// Each thing that may be missing, as it is named, at most 24 bytes with what follows it.
const NAMES: [(u32, &str); 17] = [
    (AES, "AES, "),
    (PCLMULQDQ, "PCLMULQDQ, "),
    (1, "SSE3, "),
    (1 << 9, "SSSE3, "),
    (1 << 13, "CMPXCHG16B, "),
    (1 << 19, "SSE4.1, "),
    (1 << 20, "SSE4.2, "),
    (1 << 23, "POPCNT, "),
    (1 << 28, "AVX, "),
    (1 << 27 | NOT_KEPT, "AVX's registers, "),
    (1 << 5, "AVX2, "),
    (1 << 12, "FMA, "),
    (1 << 29, "F16C, "),
    (1 << 3, "BMI1, "),
    (1 << 8, "BMI2, "),
    (LZCNT, "LZCNT, "),
    (1 << 22, "MOVBE, "),
];

// What the program needs beside the set stands between the two.
const HEAD: &str = "\nerror: this program needs a processor with the x86-64-v3 instructions (Intel Core since 2013, AMD Ryzen)";
const BOTH: &str = ", AES and PCLMULQDQ,";
const TAIL: &str = " and a system that keeps their registers. Missing here: ";

/// Ask the processor, leaving what is missing in R10 and the flags set by it: zero for nothing.
/// Changes RAX, RCX, RDX and R11; RBX, which `cpuid` writes, is kept in R9 meanwhile.
pub(super) fn ask(asm: &mut Asm, more: u32) {
    asm.mov_rr(Reg::R9, Reg::Rbx);
    let leaf = |asm: &mut Asm, n: i64| {
        asm.mov_ri64(Reg::Rax, n);
        asm.mov_ri64(Reg::Rcx, 0);
        asm.cpuid();
    };
    // Put the bits of `want` that `have` does not have into R10, moved up by `up`.
    let lacking = |asm: &mut Asm, have: Reg, want: u32, up: u8| {
        asm.not_r(have);
        asm.mov_ri64(Reg::R11, want as i64);
        asm.and_rr(Reg::R11, have);
        if up > 0 {
            asm.shl_imm8(Reg::R11, up);
        }
        asm.or_rr(Reg::R10, Reg::R11);
    };
    // A processor too old to be asked has none of it.
    leaf(asm, 0);
    asm.mov_ri64(Reg::R10, (set::LEAF_1_ECX | more | set::LEAF_7_EBX | LZCNT) as i64);
    asm.cmp_ri32(Reg::Rax, set::TOP_LEAF as i32);
    let too_old = asm.jcc_rel32(Cond::B);
    asm.mov_ri64(Reg::R10, 0);
    leaf(asm, 1);
    lacking(asm, Reg::Rcx, set::LEAF_1_ECX | more, 0);
    // `xgetbv` is there only with OSXSAVE: the system's word that it uses it.
    asm.mov_ri64(Reg::R11, 1 << 27);
    asm.and_rr(Reg::R11, Reg::R10);
    let no_xgetbv = asm.jcc_rel32(Cond::Ne);
    asm.mov_ri64(Reg::Rcx, 0);
    asm.xgetbv();
    asm.mov_ri64(Reg::R11, set::XCR0 as i64);
    asm.and_rr(Reg::Rax, Reg::R11);
    asm.cmp_rr(Reg::Rax, Reg::R11);
    let kept = asm.jcc_rel32(Cond::E);
    asm.mov_ri64(Reg::R11, NOT_KEPT as i64);
    asm.or_rr(Reg::R10, Reg::R11);
    asm.patch_rel32(kept, asm.pos());
    asm.patch_rel32(no_xgetbv, asm.pos());
    leaf(asm, set::TOP_LEAF as i64);
    lacking(asm, Reg::Rbx, set::LEAF_7_EBX, 0);
    // The extended leaves are numbered apart; asked for one it lacks, a processor answers with
    // another's, so the highest is asked first.
    leaf(asm, 0x8000_0000);
    asm.mov_ri64(Reg::R11, 0x8000_0001);
    asm.mov_ri64(Reg::Rcx, 0);
    asm.cmp_rr(Reg::Rax, Reg::R11);
    let none_extended = asm.jcc_rel32(Cond::B);
    leaf(asm, 0x8000_0001);
    asm.patch_rel32(none_extended, asm.pos());
    lacking(asm, Reg::Rcx, set::EXTENDED_ECX, 1);
    asm.patch_rel32(too_old, asm.pos());
    asm.mov_rr(Reg::Rbx, Reg::R9);
    asm.test_rr(Reg::R10, Reg::R10);
}

/// What a program says on a processor it cannot run on.
pub(super) struct Refusal {
    std_handle: ExternId,
    write_file: ExternId,
    exit_process: ExternId,
    /// A windowed program has no console to write to: it shows a message too.
    message_box: Option<ExternId>,
    head: StringId,
    head_len: usize,
    names: StringId,
    count: i64,
    title: StringId,
}

impl Refusal {
    pub(super) fn new(more: u32, windowed: bool, externs: &mut Vec<IrExtern>, strings: &mut Vec<Vec<u8>>) -> Self {
        let mut import = |dll: &str, name: &str| -> ExternId {
            if let Some(e) = externs.iter().find(|e| e.dll.eq_ignore_ascii_case(dll) && e.name == name) {
                return e.id;
            }
            let id = externs.len();
            externs.push(IrExtern { id, dll: dll.to_string(), name: name.to_string(), own: None });
            id
        };
        let (std_handle, write_file, exit_process) =
            (import("kernel32.dll", "GetStdHandle"), import("kernel32.dll", "WriteFile"), import("kernel32.dll", "ExitProcess"));
        let message_box = windowed.then(|| import("user32.dll", "MessageBoxA"));
        let mut text = |bytes: Vec<u8>| -> StringId {
            strings.push(bytes);
            strings.len() - 1
        };
        // Each name with the bits it is for and its length before it: 4, 4 and 24 bytes.
        let mut names = Vec::new();
        let asked = NAMES.iter().filter(|n| n.0 & (AES | PCLMULQDQ) == 0 || n.0 & more != 0);
        let count = asked.clone().count() as i64;
        for (bits, name) in asked {
            names.extend(bits.to_le_bytes());
            names.extend((name.len() as u32).to_le_bytes());
            names.extend(name.bytes());
            names.resize(names.len().next_multiple_of(ENTRY as usize), 0);
        }
        let beside = match (more & AES != 0, more & PCLMULQDQ != 0) {
            (false, false) => "",
            (true, false) => ", AES,",
            (false, true) => ", PCLMULQDQ,",
            (true, true) => BOTH,
        };
        let head = format!("{HEAD}{beside}{TAIL}").into_bytes();
        Self {
            std_handle,
            write_file,
            exit_process,
            message_box,
            head_len: head.len(),
            head: text(head),
            names: text(names),
            count,
            title: text(b"This program cannot run on this processor\0".to_vec()),
        }
    }

    /// `strata_processor_refused(missing)`: write the line and end the program. Never returns.
    pub(super) fn emit(&self, asm: &mut Asm, relocs: &mut Vec<Reloc>) -> FnUnwindInfo {
        let start = asm.pos();
        // 32 bytes for callees, WriteFile's fifth argument at 32 and its count at 40, then the
        // line. With the return address the frame keeps RSP 16-byte aligned.
        const LINE: i32 = 48;
        const FRAME: i32 = 792;
        const { assert!(LINE as usize + HEAD.len() + BOTH.len() + TAIL.len() + NAMES.len() * ENTRY as usize <= FRAME as usize) };
        asm.sub_ri32(Reg::Rsp, FRAME);
        let prolog = (asm.pos() - start) as u8;
        let address = |asm: &mut Asm, relocs: &mut Vec<Reloc>, to: Reg, id: StringId| {
            let d = asm.lea_rip_rel32(to);
            relocs.push(Reloc { offset: d, kind: RelocKind::StringAddr(id) });
        };
        let call = |asm: &mut Asm, relocs: &mut Vec<Reloc>, id: ExternId| {
            let d = asm.call_rip_rel32();
            relocs.push(Reloc { offset: d, kind: RelocKind::CallExtern(id) });
        };
        let step = |asm: &mut Asm, count: Reg, top: usize| {
            asm.sub_ri32(count, 1);
            let j = asm.jcc_rel32(Cond::Ne);
            asm.patch_rel32(j, top);
        };
        asm.mov_rr(Reg::R10, Reg::Rcx);
        // R9 is where the next byte of the line goes.
        asm.lea_reg_disp(Reg::R9, Reg::Rsp, LINE);
        address(asm, relocs, Reg::R8, self.head);
        asm.mov_ri64(Reg::Rcx, self.head_len as i64);
        let top = asm.pos();
        asm.load_at(1, Reg::Rax, Mem::at(Reg::R8, 0));
        asm.store_at(1, Mem::at(Reg::R9, 0), Reg::Rax);
        asm.add_ri32(Reg::R8, 1);
        asm.add_ri32(Reg::R9, 1);
        step(asm, Reg::Rcx, top);
        // Each name whose bits are among the missing, all 24 bytes of it, the next one written
        // over what follows it.
        address(asm, relocs, Reg::R8, self.names);
        asm.mov_ri64(Reg::Rcx, self.count);
        let top = asm.pos();
        asm.load32_u(Reg::Rax, Mem::at(Reg::R8, 0));
        asm.and_rr(Reg::Rax, Reg::R10);
        let there = asm.jcc_rel32(Cond::E);
        for at in [0, 8, 16] {
            asm.load64(Reg::Rax, Mem::at(Reg::R8, 8 + at));
            asm.store64(Mem::at(Reg::R9, at), Reg::Rax);
        }
        asm.load32_u(Reg::Rax, Mem::at(Reg::R8, 4));
        asm.add_rr(Reg::R9, Reg::Rax);
        asm.patch_rel32(there, asm.pos());
        asm.add_ri32(Reg::R8, ENTRY);
        step(asm, Reg::Rcx, top);
        // The last ", " becomes the end of the line, and a NUL for the message box.
        asm.store_imm(Mem::at(Reg::R9, -2), 4, i32::from_le_bytes(*b".\n\0\0"));
        asm.store64(Mem::at(Reg::Rsp, 40), Reg::R9);
        asm.mov_ri64(Reg::Rcx, -12);
        call(asm, relocs, self.std_handle);
        // WriteFile(handle, line, its length, &written, null)
        asm.mov_rr(Reg::Rcx, Reg::Rax);
        asm.lea_reg_disp(Reg::Rdx, Reg::Rsp, LINE);
        asm.load64(Reg::R8, Mem::at(Reg::Rsp, 40));
        asm.sub_rr(Reg::R8, Reg::Rdx);
        asm.lea_reg_disp(Reg::R9, Reg::Rsp, 40);
        asm.store_imm(Mem::at(Reg::Rsp, 32), 8, 0);
        call(asm, relocs, self.write_file);
        if let Some(show) = self.message_box {
            // MessageBoxA(null, line, title, MB_ICONERROR)
            asm.mov_ri64(Reg::Rcx, 0);
            asm.lea_reg_disp(Reg::Rdx, Reg::Rsp, LINE);
            address(asm, relocs, Reg::R8, self.title);
            asm.mov_ri64(Reg::R9, 0x10);
            call(asm, relocs, show);
        }
        asm.mov_ri64(Reg::Rcx, EXIT_CODE);
        call(asm, relocs, self.exit_process);
        asm.ret();
        FnUnwindInfo { prolog_size: prolog, uses_rbp: false, pushed_regs: Vec::new(), stack_alloc: Some((prolog, FRAME as u32)), saved_xmms: Vec::new() }
    }
}

/// The bytes of one entry of the names.
const ENTRY: i32 = 32;
