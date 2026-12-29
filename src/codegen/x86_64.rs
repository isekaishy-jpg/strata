//! Hand-written x86_64 machine code encoder for Windows x64. The float and the wide
//! instructions are in `vex.rs`.

use super::constants::{ConstantId, Constants};
use super::vex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsp = 4,
    Rbp = 5,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
    R11 = 11,
    R12 = 12,
    R13 = 13,
    R14 = 14,
    R15 = 15,
}

impl Reg {
    #[inline]
    pub fn low3(self) -> u8 {
        (self as u8) & 7
    }
    #[inline]
    pub fn is_ext(self) -> bool {
        (self as u8) >= 8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Xmm {
    Xmm0 = 0,
    Xmm1 = 1,
    Xmm2 = 2,
    Xmm3 = 3,
    Xmm4 = 4,
    Xmm5 = 5,
    Xmm6 = 6,
    Xmm7 = 7,
    Xmm8 = 8,
    Xmm9 = 9,
    Xmm10 = 10,
    Xmm11 = 11,
    Xmm12 = 12,
    Xmm13 = 13,
    Xmm14 = 14,
    Xmm15 = 15,
}

impl Xmm {
    #[inline]
    pub fn low3(self) -> u8 {
        (self as u8) & 7
    }

    #[inline]
    pub fn is_ext(self) -> bool {
        (self as u8) >= 8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cond {
    /// A sum or a product did not fit, and the opposite.
    O = 0,
    No = 1,
    E = 0x4,  // ==
    Ne = 0x5, // !=
    L = 0xC,  // signed <
    Ge = 0xD, // signed >=
    Le = 0xE, // signed <=
    G = 0xF,  // signed >
    B = 0x2,  // unsigned <
    Ae = 0x3, // unsigned >=
    Be = 0x6, // unsigned <=
    A = 0x7,  // unsigned >
    P = 0xA,  // parity: a float compare was unordered (NaN)
    Np = 0xB, // no parity: a float compare was ordered
}

impl Cond {
    pub fn invert(self) -> Cond {
        match self {
            Cond::O => Cond::No,
            Cond::No => Cond::O,
            Cond::E => Cond::Ne,
            Cond::Ne => Cond::E,
            Cond::L => Cond::Ge,
            Cond::Ge => Cond::L,
            Cond::Le => Cond::G,
            Cond::G => Cond::Le,
            Cond::B => Cond::Ae,
            Cond::Ae => Cond::B,
            Cond::Be => Cond::A,
            Cond::A => Cond::Be,
            Cond::P => Cond::Np,
            Cond::Np => Cond::P,
        }
    }
}

/// A memory operand `[base + disp]`. A bare register converts to `[base]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mem {
    pub base: Reg,
    pub disp: i32,
    /// `index << scale` added to the address.
    pub index: Option<(Reg, u8)>,
    /// A constant in read-only data, found from the instruction's own address, in place of all
    /// the rest.
    pub constant: Option<ConstantId>,
}

impl Mem {
    pub fn at(base: Reg, disp: i32) -> Self {
        Mem { base, disp, index: None, constant: None }
    }

    pub fn constant(id: ConstantId) -> Self {
        Mem { base: Reg::Rax, disp: 0, index: None, constant: Some(id) }
    }

    pub fn indexed(base: Reg, index: Reg, scale: u8, disp: i32) -> Self {
        Mem { base, disp, index: Some((index, scale)), constant: None }
    }

    /// `[rbp + disp]`: a place in the frame.
    pub fn frame(disp: i32) -> Self {
        Mem::at(Reg::Rbp, disp)
    }

    /// `bytes` further on.
    pub fn plus(self, bytes: i32) -> Self {
        debug_assert!(self.constant.is_none());
        Mem { disp: self.disp + bytes, ..self }
    }

    pub(super) fn x(&self) -> bool {
        self.index.is_some_and(|(r, _)| r.is_ext())
    }
}

impl From<Reg> for Mem {
    fn from(base: Reg) -> Self {
        Mem::at(base, 0)
    }
}

/// What a comparison left in the flags: it holds where `cc` does, and for floats where that and
/// the parity flag agree, which is set when either was a NaN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    pub cc: Cond,
    pub nan: OrNan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrNan {
    /// `cc` alone says.
    Settled,
    /// Not where either was a NaN, whatever `cc` (`==`).
    Never,
    /// Wherever either was a NaN as well (`!=`).
    Always,
}

/// The arithmetic that takes its second operand from memory, by its opcode (after `0F` for a
/// multiplication).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpRm {
    Add = 0x03,
    Or = 0x0B,
    And = 0x23,
    Sub = 0x2B,
    Xor = 0x33,
    Cmp = 0x3B,
    Imul = 0xAF,
}

#[derive(Default)]
pub struct Asm {
    pub code: Vec<u8>,
    /// The function being written uses all 256 bits of a register (`IrTy::ymm`): their upper halves
    /// are cleared before each call and return, for code that knows only the older instructions.
    pub wide_upper: bool,
    /// The jumps of the function being emitted: where each one's 4-byte displacement is, and
    /// where it was patched to go. The emitter shortens the ones that reach afterwards.
    jumps: Vec<(usize, Option<usize>)>,
    /// Jump number by displacement position.
    jump_at: crate::quick::HashMap<usize, usize>,
    /// The jump tables of the function being emitted, written after its code once the
    /// emitter has shortened its jumps and every position is final.
    pub switch_tables: Vec<SwitchTable>,
    /// Where each of the function's innermost loops begins and ends, for the emitter to place.
    pub loops: Vec<(usize, usize)>,
    /// For a conditional jump, by where its displacement is, where the comparison it goes by begins.
    pub compared_at: Vec<(usize, usize)>,
    /// Where each statement's code starts in the function being emitted, with its source
    /// position (`crate::ir::Instr::Pos`). Kept in step when the emitter shortens jumps.
    pub line_marks: Vec<StatementMark>,
    /// The program's constants, and where the instructions since the last `take_constant_uses`
    /// keep the displacement of each one they read.
    pub constants: Constants,
    constant_uses: Vec<(usize, ConstantId)>,
    /// The registers written since this was last cleared, as a `regalloc::RegSet` numbers them:
    /// every method that writes one says so, and the emitter holds each instruction of the program
    /// to what `regalloc::works_in` says of it.
    pub wrote: u32,
    /// And every one since the function began.
    pub all_wrote: u32,
    /// A float register nothing writes in this function, if there is one.
    pub never_written: Option<Xmm>,
    /// What the last comparison left in the flags, for what is written next to go by.
    pub flags: Option<Flags>,
    /// How far above RSP the frame's base is, in a function that keeps no register for it: what is
    /// written as found from RBP is found from RSP.
    pub frame_up: Option<i32>,
    /// Where the value the next instruction reads from memory is (`emit::Loc::Loaded`).
    pub loaded: Option<Mem>,
    /// It is a byte.
    pub loaded_byte: bool,
    /// Where the low half of the product goes whose high half is next.
    pub low_half: Option<Reg>,
    /// What the next instruction asks is in the flags already.
    pub answered: bool,
    /// Where the addition to this register that was written last ends. Nothing being written since, the
    /// flags say whether the register is 0.
    pub stepped: Option<(usize, Reg)>,
    /// A register an `and`, `or` or `xor` has just written, and where the code was then: the flags say
    /// of it what `test` would, so a `test` of it there is not written. Cleared where a block begins.
    pub said: Option<(Reg, usize)>,
}

/// Where a statement's code starts, and what it is.
pub type StatementMark = (usize, crate::ir::PosAt);

/// A jump table still to be written: where the `lea` that finds it keeps its displacement,
/// and the code position of each entry's target.
pub struct SwitchTable {
    pub lea_disp: usize,
    pub targets: Vec<usize>,
}

impl Asm {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start recording the jumps of another function.
    pub fn begin_function(&mut self) {
        (self.wrote, self.all_wrote) = (0, 0);
        self.jumps.clear();
        self.jump_at.clear();
        self.switch_tables.clear();
        self.loops.clear();
        self.compared_at.clear();
        self.frame_up = None;
        self.line_marks.clear();
    }

    /// The jumps recorded since `begin_function`: displacement position and target.
    pub fn jump_list(&self) -> Vec<(usize, usize)> {
        self.jumps.iter().filter_map(|&(at, t)| t.map(|t| (at, t))).collect()
    }

    /// Where each constant read since the last call has its displacement, for relocations.
    pub fn take_constant_uses(&mut self) -> Vec<(usize, ConstantId)> {
        std::mem::take(&mut self.constant_uses)
    }

    /// The registers written since this was last asked.
    pub fn take_wrote(&mut self) -> u32 {
        self.all_wrote |= self.wrote;
        std::mem::take(&mut self.wrote)
    }

    fn writes(&mut self, r: Reg) {
        self.wrote |= 1 << r as u32;
    }

    fn record_jump(&mut self, disp_offset: usize) {
        self.jump_at.insert(disp_offset, self.jumps.len());
        self.jumps.push((disp_offset, None));
    }

    pub fn pos(&self) -> usize {
        self.code.len()
    }

    pub(super) fn emit(&mut self, b: u8) {
        self.code.push(b);
    }

    fn emit_u32(&mut self, v: u32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_i32(&mut self, v: i32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_u64(&mut self, v: u64) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn rex(&mut self, w: bool, r: bool, x: bool, b: bool) {
        let val = 0x40
            | if w { 0x08 } else { 0 }
            | if r { 0x04 } else { 0 }
            | if x { 0x02 } else { 0 }
            | if b { 0x01 } else { 0 };
        self.emit(val);
    }

    fn rex_opt(&mut self, w: bool, r: bool, x: bool, b: bool) {
        if w || r || x || b {
            self.rex(w, r, x, b);
        }
    }

    pub(super) fn modrm(&mut self, md: u8, reg: u8, rm: u8) {
        self.emit(((md & 3) << 6) | ((reg & 7) << 3) | (rm & 7));
    }

    pub fn patch_rel32(&mut self, disp_offset: usize, target: usize) {
        if let Some(&j) = self.jump_at.get(&disp_offset) {
            self.jumps[j].1 = Some(target);
        }
        let next_ip = (disp_offset + 4) as i64;
        let rel = (target as i64) - next_ip;
        let bytes = (rel as i32).to_le_bytes();
        self.code[disp_offset..disp_offset + 4].copy_from_slice(&bytes);
    }

    // ---- Stack & Control ----

    pub fn push(&mut self, r: Reg) {
        if r.is_ext() {
            self.rex(false, false, false, true);
        }
        self.emit(0x50 + r.low3());
    }

    pub fn pop(&mut self, r: Reg) {
        if r.is_ext() {
            self.rex(false, false, false, true);
        }
        self.emit(0x58 + r.low3());
    }

    pub fn ret(&mut self) {
        self.emit(0xC3);
    }

    /// `jmp rel32` — returns offset of disp32 for patching
    pub fn jmp_rel32(&mut self) -> usize {
        self.emit(0xE9);
        let off = self.pos();
        self.emit_i32(0);
        self.record_jump(off);
        off
    }

    /// `jcc rel32` — returns offset of disp32 for patching
    pub fn jcc_rel32(&mut self, cc: Cond) -> usize {
        self.emit(0x0F);
        self.emit(0x80 + (cc as u8));
        let off = self.pos();
        self.emit_i32(0);
        self.record_jump(off);
        off
    }

    /// `call rel32` — returns offset of disp32 for patching
    pub fn call_rel32(&mut self) -> usize {
        self.emit(0xE8);
        let off = self.pos();
        self.emit_i32(0);
        off
    }

    /// `call qword ptr [rip + disp32]` (IAT indirect call) — returns offset of disp32
    pub fn call_rip_rel32(&mut self) -> usize {
        self.emit(0xFF);
        self.emit(0x15);
        let off = self.pos();
        self.emit_i32(0);
        off
    }

    /// `rex.W jmp qword ptr [rip + disp32]` (IAT tail jump) — returns offset of disp32.
    /// The REX.W prefix is redundant for the CPU but marks the jump as an epilogue
    /// terminator for the Windows unwinder, matching MSVC's tail jumps.
    pub fn jmp_rip_rel32(&mut self) -> usize {
        self.emit(0x48);
        self.emit(0xFF);
        self.emit(0x25);
        let off = self.pos();
        self.emit_i32(0);
        off
    }

    /// `rex.W jmp r64` (indirect tail jump through register); REX.W as for `jmp_rip_rel32`.
    pub fn jmp_away_r(&mut self, r: Reg) {
        self.rex(true, false, false, r.is_ext());
        self.emit(0xFF);
        self.modrm(3, 4, r.low3());
    }

    /// `jmp r64`, to a place in the same function (a jump table's). With REX.W the Windows unwinder
    /// would take the function for one that is leaving, and lose its callers (BUG 665).
    pub fn jmp_r(&mut self, r: Reg) {
        if r.is_ext() {
            self.rex(false, false, false, true);
        }
        self.emit(0xFF);
        self.modrm(3, 4, r.low3());
    }

    /// `call r64` (indirect call through register)
    pub fn call_r(&mut self, r: Reg) {
        if r.is_ext() {
            self.rex(false, false, false, true);
        }
        self.emit(0xFF);
        self.modrm(3, 2, r.low3());
    }

    // ---- Moves & Addressing ----

    pub fn mov_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        if dst == src {
            return;
        }
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x89);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn mov_ri64(&mut self, dst: Reg, imm: i64) {
        self.writes(dst);
        if imm == 0 {
            // `xor r32, r32` (2-3 bytes, zero-extends to 64-bit)
            self.rex_opt(false, dst.is_ext(), false, dst.is_ext());
            self.emit(0x31);
            self.modrm(3, dst.low3(), dst.low3());
        } else if imm > 0 && imm <= u32::MAX as i64 {
            // `mov r32, imm32` (5-6 bytes, zero-extends to 64-bit)
            self.rex_opt(false, false, false, dst.is_ext());
            self.emit(0xB8 + dst.low3());
            self.emit_u32(imm as u32);
        } else if imm >= i32::MIN as i64 && imm <= i32::MAX as i64 {
            // `mov r64, sign-ext imm32` (7 bytes)
            self.rex(true, false, false, dst.is_ext());
            self.emit(0xC7);
            self.modrm(3, 0, dst.low3());
            self.emit_i32(imm as i32);
        } else {
            // Full 10-byte `movabs r64, imm64`
            self.rex(true, false, false, dst.is_ext());
            self.emit(0xB8 + dst.low3());
            self.emit_u64(imm as u64);
        }
    }

    /// `lea dst, [rip + disp32]` — returns offset of disp32
    pub fn lea_rip_rel32(&mut self, dst: Reg) -> usize {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, false);
        self.emit(0x8D);
        self.modrm(0, dst.low3(), 5);
        let off = self.pos();
        self.emit_i32(0);
        off
    }

    /// The address of this thread's copy of a thread-local, in `dst` alone:
    ///
    /// ```text
    /// mov  dst32, [rip + _tls_index]
    /// shl  dst, 3
    /// add  dst, gs:[0x58]          ; the thread's TLS array
    /// mov  dst, [dst]              ; this module's block
    /// lea  dst, [dst + offset32]   ; the variable within it
    /// ```
    ///
    /// Returns the offsets of the index's RIP-relative displacement and of the variable's
    /// section-relative offset, for their relocations.
    pub fn tls_addr(&mut self, dst: Reg) -> (usize, usize) {
        self.writes(dst);
        let (ext, low) = (dst.is_ext(), dst.low3());
        // mov dst32, [rip + disp32]
        self.rex_opt(false, ext, false, false);
        self.emit(0x8B);
        self.modrm(0, low, 5);
        let index_off = self.pos();
        self.emit_i32(0);
        // shl dst, 3
        self.rex(true, false, false, ext);
        self.emit(0xC1);
        self.modrm(3, 4, low);
        self.emit(3);
        // add dst, gs:[0x58]: no base and no index (SIB base 101 with mod 00)
        self.emit(0x65);
        self.rex(true, ext, false, false);
        self.emit(0x03);
        self.modrm(0, low, 4);
        self.emit(0x25);
        self.emit_i32(0x58);
        // mov dst, [dst + 0]: a disp8 form, since `[rbp]`/`[r13]` with no displacement
        // would mean RIP-relative; `rsp`/`r12` as a base need a SIB byte.
        self.rex(true, ext, false, ext);
        self.emit(0x8B);
        self.modrm(1, low, low);
        if low == 4 {
            self.emit(0x24);
        }
        self.emit(0);
        // lea dst, [dst + disp32]
        self.rex(true, ext, false, ext);
        self.emit(0x8D);
        self.modrm(2, low, low);
        if low == 4 {
            self.emit(0x24);
        }
        let offset_off = self.pos();
        self.emit_i32(0);
        (index_off, offset_off)
    }

    /// `mov dst, [rip + disp32]`; returns the displacement's offset for a relocation.
    pub fn load_rip_rel32(&mut self, dst: Reg) -> usize {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, false);
        self.emit(0x8B);
        self.modrm(0, dst.low3(), 5);
        let off = self.pos();
        self.emit_i32(0);
        off
    }

    fn emit_rbp_disp(&mut self, reg_field: u8, disp: i32) {
        self.emit_mem(reg_field, Mem::frame(disp));
    }

    /// `lea dst, [rbp + disp]`
    pub fn lea_rbp_disp(&mut self, dst: Reg, disp: i32) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, false);
        self.emit(0x8D);
        self.emit_rbp_disp(dst.low3(), disp);
    }

    /// `lea dst, [base + disp]` — compact 3-operand add-immediate (4B for disp8, 7B for disp32).
    pub fn lea_reg_disp(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, base.is_ext());
        self.emit(0x8D);
        if (-128..=127).contains(&disp) {
            self.modrm(1, dst.low3(), base.low3());
            if base.low3() == 4 {
                self.emit(0x24); // SIB required for RSP / R12
            }
            self.emit(disp as i8 as u8);
        } else {
            self.modrm(2, dst.low3(), base.low3());
            if base.low3() == 4 {
                self.emit(0x24);
            }
            self.emit_i32(disp);
        }
    }

    /// `mov dst, [rbp + disp]`
    /// The address `m` names, in `dst`: nothing where `dst` holds it already.
    pub fn lea(&mut self, dst: Reg, m: Mem) {
        if (m.base, m.disp, m.index) == (dst, 0, None) {
            return;
        }
        self.writes(dst);
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x8D);
        self.emit_mem(dst.low3(), m);
    }

    pub fn load_rbp(&mut self, dst: Reg, disp: i32) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, false);
        self.emit(0x8B);
        self.emit_rbp_disp(dst.low3(), disp);
    }

    /// `mov [rbp + disp], src`
    pub fn store_rbp(&mut self, disp: i32, src: Reg) {
        self.rex(true, src.is_ext(), false, false);
        self.emit(0x89);
        self.emit_rbp_disp(src.low3(), disp);
    }

    /// `mov [rsp + disp32], src`
    pub fn store_rsp(&mut self, disp: i32, src: Reg) {
        self.rex(true, src.is_ext(), false, false);
        self.emit(0x89);
        self.modrm(2, src.low3(), 4); // SIB follows
        self.emit(0x24); // SIB: scale=0, index=none(4), base=rsp(4)
        self.emit_i32(disp);
    }

    /// `mov dst, [rsp + disp32]`
    pub fn load_rsp(&mut self, dst: Reg, disp: i32) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, false);
        self.emit(0x8B);
        self.modrm(2, dst.low3(), 4);
        self.emit(0x24);
        self.emit_i32(disp);
    }

    /// Helper: emit `[base]` ModR/M (handles rbp/rsp/r12/r13 edge cases safely)
    fn emit_mem_base(&mut self, reg_field: u8, base: Reg) {
        match base.low3() {
            4 => {
                // RSP or R12 requires SIB byte
                self.modrm(0, reg_field, 4);
                self.emit(0x24);
            }
            5 => {
                // RBP or R13 requires disp8=0
                self.modrm(1, reg_field, 5);
                self.emit(0);
            }
            low => {
                self.modrm(0, reg_field, low);
            }
        }
    }

    /// ModR/M, SIB and displacement bytes for a `Mem` operand.
    pub(super) fn emit_mem(&mut self, reg_field: u8, m: Mem) {
        if let Some(id) = m.constant {
            self.modrm(0, reg_field, 5);
            self.constant_uses.push((self.pos(), id));
            self.emit_i32(0);
            return;
        }
        // Both registers are among the first eight, so the prefix written already is right for either.
        let m = match self.frame_up {
            Some(up) if m.base == Reg::Rbp => Mem { base: Reg::Rsp, disp: m.disp + up, ..m },
            _ => m,
        };
        if let Some((idx, scale)) = m.index {
            // A base of RBP or R13 has no mod-0 form: it takes a zero displacement.
            let md = if m.disp == 0 && m.base.low3() != 5 {
                0
            } else if (-128..=127).contains(&m.disp) {
                1
            } else {
                2
            };
            self.modrm(md, reg_field, 4);
            self.emit((scale << 6) | (idx.low3() << 3) | m.base.low3());
            match md {
                1 => self.emit(m.disp as i8 as u8),
                2 => self.emit_i32(m.disp),
                _ => {}
            }
            return;
        }
        if m.disp == 0 {
            return self.emit_mem_base(reg_field, m.base);
        }
        let short = (-128..=127).contains(&m.disp);
        self.modrm(if short { 1 } else { 2 }, reg_field, m.base.low3());
        if m.base.low3() == 4 {
            self.emit(0x24); // RSP or R12 as a base needs a SIB byte
        }
        if short {
            self.emit(m.disp as i8 as u8);
        } else {
            self.emit_i32(m.disp);
        }
    }

    /// `mov size ptr [mem], imm`, the constant sign-extended for 8 bytes.
    pub fn store_imm(&mut self, m: Mem, bytes: u8, imm: i32) {
        if bytes == 2 {
            self.emit(0x66);
        }
        self.rex_opt(bytes == 8, false, m.x(), m.base.is_ext());
        self.emit(if bytes == 1 { 0xC6 } else { 0xC7 });
        self.emit_mem(0, m);
        match bytes {
            1 => self.emit(imm as u8),
            2 => {
                self.emit(imm as u8);
                self.emit((imm >> 8) as u8)
            }
            _ => self.emit_i32(imm),
        }
    }

    /// Load `bytes` (8, 4, 2 or 1) from `[mem]` into a general register, zero-extended.
    pub fn load_at(&mut self, bytes: usize, dst: Reg, m: Mem) {
        self.writes(dst);
        match bytes {
            8 => {
                self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x8B);
            }
            4 => {
                self.rex_opt(false, dst.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x8B);
            }
            2 => {
                self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x0F);
                self.emit(0xB7);
            }
            1 => {
                self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x0F);
                self.emit(0xB6);
            }
            _ => unreachable!("load_at width {bytes}"),
        }
        self.emit_mem(dst.low3(), m);
    }

    /// Store the low `bytes` (8, 4, 2 or 1) of a general register to `[mem]`.
    pub fn store_at(&mut self, bytes: usize, m: Mem, src: Reg) {
        match bytes {
            8 => {
                self.rex(true, src.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x89);
            }
            4 => {
                self.rex_opt(false, src.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x89);
            }
            2 => {
                self.emit(0x66);
                self.rex_opt(false, src.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x89);
            }
            1 => {
                // A REX prefix is always emitted so SIL/DIL are addressable as byte registers.
                self.rex(false, src.is_ext(), m.x(), m.base.is_ext());
                self.emit(0x88);
            }
            _ => unreachable!("store_at width {bytes}"),
        }
        self.emit_mem(src.low3(), m);
    }

    /// `mov dst, qword ptr [base]`
    pub fn load64(&mut self, dst: Reg, mem: impl Into<Mem>) {
        self.writes(dst);
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x8B);
        self.emit_mem(dst.low3(), m);
    }

    /// `mov dst, dword ptr [base]` (zero-extends to 64-bit)
    pub fn load32_u(&mut self, dst: Reg, mem: impl Into<Mem>) {
        self.writes(dst);
        let m = mem.into();
        self.rex_opt(false, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x8B);
        self.emit_mem(dst.low3(), m);
    }

    /// `movsxd dst, dword ptr [base]`
    pub fn load32_s(&mut self, dst: Reg, mem: impl Into<Mem>) {
        self.writes(dst);
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x63);
        self.emit_mem(dst.low3(), m);
    }

    /// `movzx dst, word ptr [base]`
    pub fn load16_u(&mut self, dst: Reg, mem: impl Into<Mem>) {
        self.writes(dst);
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0xB7);
        self.emit_mem(dst.low3(), m);
    }

    /// `movsx dst, word ptr [base]`
    pub fn load16_s(&mut self, dst: Reg, mem: impl Into<Mem>) {
        self.writes(dst);
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0xBF);
        self.emit_mem(dst.low3(), m);
    }

    /// `movzx dst, byte ptr [base]`
    pub fn load8_u(&mut self, dst: Reg, mem: impl Into<Mem>) {
        self.writes(dst);
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0xB6);
        self.emit_mem(dst.low3(), m);
    }

    /// `movsx dst, byte ptr [base]`
    pub fn load8_s(&mut self, dst: Reg, mem: impl Into<Mem>) {
        self.writes(dst);
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0xBE);
        self.emit_mem(dst.low3(), m);
    }

    /// `mov qword ptr [base], src`
    pub fn store64(&mut self, mem: impl Into<Mem>, src: Reg) {
        let m = mem.into();
        self.rex(true, src.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x89);
        self.emit_mem(src.low3(), m);
    }

    /// `mov dword ptr [base], src32`
    pub fn store32(&mut self, mem: impl Into<Mem>, src: Reg) {
        let m = mem.into();
        self.rex_opt(false, src.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x89);
        self.emit_mem(src.low3(), m);
    }

    /// `mov word ptr [base], src16`
    pub fn store16(&mut self, mem: impl Into<Mem>, src: Reg) {
        let m = mem.into();
        self.emit(0x66);
        self.rex_opt(false, src.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x89);
        self.emit_mem(src.low3(), m);
    }

    /// `mov byte ptr [base], src8`
    pub fn store8(&mut self, mem: impl Into<Mem>, src: Reg) {
        let m = mem.into();
        // Always emit REX if src is rsi/rdi/rbp/rsp or extended
        self.rex(false, src.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x88);
        self.emit_mem(src.low3(), m);
    }

    // ---- Integer ALU ----

    pub fn add_ri32(&mut self, dst: Reg, imm: i32) {
        self.writes(dst);
        if imm == 0 {
            return;
        }
        self.rex(true, false, false, dst.is_ext());
        if (-128..=127).contains(&imm) {
            self.emit(0x83);
            self.modrm(3, 0, dst.low3());
            self.emit(imm as i8 as u8);
        } else {
            self.emit(0x81);
            self.modrm(3, 0, dst.low3());
            self.emit_i32(imm);
        }
    }

    pub fn sub_ri32(&mut self, dst: Reg, imm: i32) {
        self.writes(dst);
        if imm == 0 {
            return;
        }
        self.rex(true, false, false, dst.is_ext());
        if (-128..=127).contains(&imm) {
            self.emit(0x83);
            self.modrm(3, 5, dst.low3());
            self.emit(imm as i8 as u8);
        } else {
            self.emit(0x81);
            self.modrm(3, 5, dst.low3());
            self.emit_i32(imm);
        }
    }

    pub fn add_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x01);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn sub_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x29);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn imul_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xAF);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `imul dst, src, imm` (3-operand immediate multiply: 4-byte imm8 or 7-byte imm32)
    pub fn imul_rri(&mut self, dst: Reg, src: Reg, imm: i32) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        if (-128..=127).contains(&imm) {
            self.emit(0x6B);
            self.modrm(3, dst.low3(), src.low3());
            self.emit(imm as i8 as u8);
        } else {
            self.emit(0x69);
            self.modrm(3, dst.low3(), src.low3());
            self.emit_i32(imm);
        }
    }

    pub fn cqo(&mut self) {
        self.writes(Reg::Rdx);
        self.rex(true, false, false, false);
        self.emit(0x99);
    }

    pub fn idiv_r(&mut self, divisor: Reg) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rdx);
        self.rex(true, false, false, divisor.is_ext());
        self.emit(0xF7);
        self.modrm(3, 7, divisor.low3());
    }

    /// `mul src`: RDX:RAX = RAX * src, unsigned.
    pub fn mul_r(&mut self, src: Reg) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rdx);
        self.rex(true, false, false, src.is_ext());
        self.emit(0xF7);
        self.modrm(3, 4, src.low3());
    }

    /// `imul src` (one operand): RDX:RAX = RAX * src, signed.
    pub fn imul_wide_r(&mut self, src: Reg) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rdx);
        self.rex(true, false, false, src.is_ext());
        self.emit(0xF7);
        self.modrm(3, 5, src.low3());
    }

    /// `adc r, 0`, or `sbb r, 0`: the carry added to it, or taken away.
    pub fn carry_into(&mut self, r: Reg, away: bool) {
        self.writes(r);
        self.rex(true, false, false, r.is_ext());
        self.emit(0x83);
        self.modrm(3, if away { 3 } else { 2 }, r.low3());
        self.emit(0);
    }

    /// `bswap r`: its eight bytes the other way round.
    pub fn bswap_r(&mut self, r: Reg) {
        self.writes(r);
        self.rex(true, false, false, r.is_ext());
        self.emit(0x0F);
        self.emit(0xC8 + r.low3());
    }

    pub fn div_r(&mut self, divisor: Reg) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rdx);
        self.rex(true, false, false, divisor.is_ext());
        self.emit(0xF7);
        self.modrm(3, 6, divisor.low3());
    }

    /// `div r32`: EAX = EDX:EAX / the divisor's low half, EDX what is left; both are then
    /// zero in their high halves.
    pub fn div_r32(&mut self, divisor: Reg) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rdx);
        self.rex_opt(false, false, false, divisor.is_ext());
        self.emit(0xF7);
        self.modrm(3, 6, divisor.low3());
    }

    pub fn and_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x21);
        self.modrm(3, src.low3(), dst.low3());
        self.said_of(dst);
    }

    pub fn or_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x09);
        self.modrm(3, src.low3(), dst.low3());
        self.said_of(dst);
    }

    pub fn xor_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x31);
        self.modrm(3, src.low3(), dst.low3());
        self.said_of(dst);
    }

    /// `dst` was written by an `and`, `or` or `xor` of all of it, which leave the flags as `test dst,
    /// dst` would: its zero, sign and parity, no carry and no overflow.
    fn said_of(&mut self, dst: Reg) {
        self.said = Some((dst, self.pos()));
    }

    pub fn neg_r(&mut self, dst: Reg) {
        self.writes(dst);
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xF7);
        self.modrm(3, 3, dst.low3());
    }

    pub fn not_r(&mut self, dst: Reg) {
        self.writes(dst);
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xF7);
        self.modrm(3, 2, dst.low3());
    }

    /// `not r32`: the low 32 bits turned over, and the rest cleared.
    pub fn not_32(&mut self, dst: Reg) {
        self.writes(dst);
        if dst.is_ext() {
            self.rex(false, false, false, true);
        }
        self.emit(0xF7);
        self.modrm(3, 2, dst.low3());
    }

    /// `rol`/`ror` by CL, of all 64 bits (`wide`) or of the low 32 (the rest are cleared).
    pub fn rot_cl(&mut self, dst: Reg, left: bool, wide: bool) {
        self.writes(dst);
        self.rex_opt(wide, false, false, dst.is_ext());
        self.emit(0xD3);
        self.modrm(3, if left { 0 } else { 1 }, dst.low3());
    }

    /// `rol`/`ror` by a constant, of all 64 bits (`wide`) or of the low 32.
    pub fn rot_imm8(&mut self, dst: Reg, left: bool, wide: bool, n: u8) {
        self.writes(dst);
        self.rex_opt(wide, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, if left { 0 } else { 1 }, dst.low3());
        self.emit(n & if wide { 63 } else { 31 });
    }

    pub fn shl_imm8(&mut self, dst: Reg, shift: u8) {
        self.writes(dst);
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, 4, dst.low3());
        self.emit(shift & 63);
    }

    pub fn sar_imm8(&mut self, dst: Reg, shift: u8) {
        self.writes(dst);
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, 7, dst.low3());
        self.emit(shift & 63);
    }

    pub fn shr_imm8(&mut self, dst: Reg, shift: u8) {
        self.writes(dst);
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, 5, dst.low3());
        self.emit(shift & 63);
    }

    /// `mov r32, 0`, which zero-extends. Unlike `xor r, r` it leaves the flags alone.
    pub fn mov_zero_keep_flags(&mut self, dst: Reg) {
        self.writes(dst);
        self.rex_opt(false, false, false, dst.is_ext());
        self.emit(0xB8 + dst.low3());
        self.emit_u32(0);
    }

    /// `op r64, qword ptr [mem]`, for the arithmetic a general register has (`cmp` among it).
    pub fn op_rm(&mut self, op: OpRm, dst: Reg, m: Mem) {
        if op != OpRm::Cmp {
            self.writes(dst);
        }
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        if op == OpRm::Imul {
            self.emit(0x0F);
        }
        self.emit(op as u8);
        self.emit_mem(dst.low3(), m);
        if matches!(op, OpRm::And | OpRm::Or | OpRm::Xor) {
            self.said_of(dst);
        }
    }

    /// `cmp qword ptr [mem], r64`
    pub fn cmp_mr(&mut self, m: Mem, rhs: Reg) {
        self.rex(true, rhs.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x39);
        self.emit_mem(rhs.low3(), m);
    }

    /// `cmp qword ptr [mem], imm` (sign-extended), the address not a constant's.
    pub fn cmp_mi(&mut self, m: Mem, imm: i32) {
        self.rex(true, false, m.x(), m.base.is_ext());
        let short = i8::try_from(imm).is_ok();
        self.emit(if short { 0x83 } else { 0x81 });
        self.emit_mem(7, m);
        if short {
            self.emit(imm as u8);
        } else {
            self.emit_i32(imm);
        }
    }

    /// `cmp r64, imm32` (sign-extended)
    pub fn cmp_ri32(&mut self, lhs: Reg, imm: i32) {
        self.rex(true, false, false, lhs.is_ext());
        if (-128..=127).contains(&imm) {
            self.emit(0x83);
            self.modrm(3, 7, lhs.low3());
            self.emit(imm as i8 as u8);
        } else {
            self.emit(0x81);
            self.modrm(3, 7, lhs.low3());
            self.emit_i32(imm);
        }
    }

    pub fn cmp_rr(&mut self, lhs: Reg, rhs: Reg) {
        self.rex(true, rhs.is_ext(), false, lhs.is_ext());
        self.emit(0x39);
        self.modrm(3, rhs.low3(), lhs.low3());
    }

    pub fn test_rr(&mut self, a: Reg, b: Reg) {
        if a == b && self.said == Some((a, self.pos())) {
            return;
        }
        self.rex(true, b.is_ext(), false, a.is_ext());
        self.emit(0x85);
        self.modrm(3, b.low3(), a.low3());
    }

    /// 1 in the whole of `dst` where the condition holds, and 0 where it does not.
    pub fn set_to(&mut self, cc: Cond, dst: Reg) {
        self.set_low(cc, dst);
        self.low_byte_only(dst);
    }

    /// `set<cc> r8`: the low byte of `dst`, and only that.
    pub fn set_low(&mut self, cc: Cond, dst: Reg) {
        self.writes(dst);
        self.byte_rex(false, dst);
        self.emit(0x0F);
        self.emit(0x90 + (cc as u8));
        self.modrm(3, 0, dst.low3());
    }

    /// `movzx r32, r8`: `dst` with all but its low byte cleared.
    pub fn low_byte_only(&mut self, dst: Reg) {
        self.writes(dst);
        self.byte_rex(dst.is_ext(), dst);
        self.emit(0x0F);
        self.emit(0xB6);
        self.modrm(3, dst.low3(), dst.low3());
    }

    /// The prefix an instruction on the low byte of `r` needs: without one, the numbers from 4 to 7
    /// name the second bytes of the first four registers.
    fn byte_rex(&mut self, reg_ext: bool, r: Reg) {
        if reg_ext || r as u8 >= 4 {
            self.emit(0x40 | (reg_ext as u8) << 2 | r.is_ext() as u8);
        }
    }

    /// `xchg a, b`
    pub fn xchg_rr(&mut self, a: Reg, b: Reg) {
        self.writes(a);
        self.writes(b);
        self.rex(true, b.is_ext(), false, a.is_ext());
        self.emit(0x87);
        self.modrm(3, b.low3(), a.low3());
    }

    /// `op r64, r64`
    pub fn op_rr(&mut self, op: OpRm, dst: Reg, src: Reg) {
        match op {
            OpRm::Add => self.add_rr(dst, src),
            OpRm::Or => self.or_rr(dst, src),
            OpRm::And => self.and_rr(dst, src),
            OpRm::Sub => self.sub_rr(dst, src),
            OpRm::Xor => self.xor_rr(dst, src),
            OpRm::Cmp => self.cmp_rr(dst, src),
            OpRm::Imul => self.imul_rr(dst, src),
        }
    }

    /// `op r64, imm` (sign-extended), for the arithmetic `OpRm` names but the multiplication.
    pub fn op_ri(&mut self, op: OpRm, dst: Reg, imm: i32) {
        match op {
            OpRm::Imul => return self.imul_rri(dst, dst, imm),
            OpRm::Add => return self.add_ri32(dst, imm),
            OpRm::Sub => return self.sub_ri32(dst, imm),
            OpRm::Cmp => {}
            _ => self.writes(dst),
        }
        // What is kept of a number by a constant that is not negative is in its low half, and the
        // instruction on that half clears the other.
        self.rex_opt(op != OpRm::And || imm < 0, false, false, dst.is_ext());
        let short = i8::try_from(imm).is_ok();
        self.emit(if short { 0x83 } else { 0x81 });
        self.modrm(3, (op as u8) >> 3, dst.low3());
        if short {
            self.emit(imm as u8);
        } else {
            self.emit_i32(imm);
        }
        // Of the low half alone where the other is cleared, whose top bit is then 0 as the whole's is.
        if matches!(op, OpRm::And | OpRm::Or | OpRm::Xor) {
            self.said_of(dst);
        }
    }

    /// Extend the low 1, 2 or 4 bytes of `src` into the whole of `dst`.
    pub fn ext_rr(&mut self, dst: Reg, src: Reg, bytes: u8, signed: bool) {
        self.writes(dst);
        match (bytes, signed) {
            (4, false) => {
                // mov r32, r/m32 clears the upper half
                self.rex_opt(false, dst.is_ext(), false, src.is_ext());
                self.emit(0x8B);
            }
            (4, true) => {
                self.rex(true, dst.is_ext(), false, src.is_ext());
                self.emit(0x63);
            }
            (1, _) => {
                self.rex(true, dst.is_ext(), false, src.is_ext());
                self.emit(0x0F);
                self.emit(if signed { 0xBE } else { 0xB6 });
            }
            (2, _) => {
                self.rex(true, dst.is_ext(), false, src.is_ext());
                self.emit(0x0F);
                self.emit(if signed { 0xBF } else { 0xB7 });
            }
            _ => unreachable!("ext_rr width"),
        }
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn movzx_rax_al(&mut self) {
        self.writes(Reg::Rax);
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xB6);
        self.modrm(3, 0, 0);
    }

    pub fn movsx_rax_al(&mut self) {
        self.writes(Reg::Rax);
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xBE);
        self.modrm(3, 0, 0);
    }

    pub fn movzx_rax_ax(&mut self) {
        self.writes(Reg::Rax);
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xB7);
        self.modrm(3, 0, 0);
    }

    pub fn movsx_rax_ax(&mut self) {
        self.writes(Reg::Rax);
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xBF);
        self.modrm(3, 0, 0);
    }

    pub fn mov_eax_eax(&mut self) {
        self.writes(Reg::Rax);
        // Zero-extends eax into rax
        self.emit(0x89);
        self.modrm(3, 0, 0);
    }

    pub fn movsxd_rax_eax(&mut self) {
        self.writes(Reg::Rax);
        self.rex(true, false, false, false);
        self.emit(0x63);
        self.modrm(3, 0, 0);
    }

    /// Copy one vector register to another: the whole of it, so that nothing waits for what the
    /// destination held.
    pub fn copy_xmm(&mut self, dst: Xmm, src: Xmm) {
        if dst == src {
            return;
        }
        if src as u8 >= 8 && (dst as u8) < 8 {
            // Named from the other end, which is a byte shorter.
            self.vex(&vex::VMOVAPS_TO, false, src as u8, 0, dst.into(), None);
        } else {
            self.v2(&vex::VMOVAPS, dst, src);
        }
    }

    /// Zero a vector register, which no processor waits for anything to do.
    pub fn zero_xmm(&mut self, x: Xmm) {
        self.v3(&vex::VXORPS, x, x, x);
    }

    /// `vzeroupper`: clear the upper halves before code that may use the older instructions,
    /// which would wait for them.
    pub fn vzeroupper(&mut self) {
        self.emit(0xC5);
        self.emit(0xF8);
        self.emit(0x77);
    }

    /// `popcnt r64, r64` (SSE4.2 hardware population count)
    pub fn popcnt_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.emit(0xF3);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xB8);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `lzcnt r64, r64`: how many zeros stand above the highest set bit, 64 for zero.
    pub fn lzcnt_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.emit(0xF3);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xBD);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `tzcnt r64, r64`: how many zeros stand below the lowest set bit, 64 for zero.
    pub fn tzcnt_rr(&mut self, dst: Reg, src: Reg) {
        self.writes(dst);
        self.emit(0xF3);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xBC);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `cmovcc r64, r64`: `dst` becomes `src` where the flags say `cc`, with no branch.
    pub fn cmov_rr(&mut self, cc: Cond, dst: Reg, src: Reg) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x40 + (cc as u8));
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `cmov<cc> r64, [mem]`
    pub fn cmov_rm(&mut self, cc: Cond, dst: Reg, m: Mem) {
        self.writes(dst);
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0x40 + (cc as u8));
        self.emit_mem(dst.low3(), m);
    }

    /// `cmp byte ptr [mem], imm8`
    pub fn cmp_byte_mi(&mut self, m: Mem, imm: u8) {
        self.rex_opt(false, false, m.x(), m.base.is_ext());
        self.emit(0x80);
        self.emit_mem(7, m);
        self.emit(imm);
    }

    /// `test r32, imm32` or `test r8, imm8`: whether `r` has any bit of `imm`, which is not
    /// negative: neither reads further than its bits go.
    pub fn test_ri(&mut self, r: Reg, imm: i32) {
        debug_assert!(imm >= 0);
        if imm < 128 {
            // The low byte of any register takes a REX prefix past RBX.
            self.rex_opt(false, false, false, r.is_ext());
            if !r.is_ext() && r.low3() >= 4 {
                self.rex(false, false, false, false);
            }
            self.emit(0xF6);
            self.modrm(3, 0, r.low3());
            self.emit(imm as u8);
        } else {
            self.rex_opt(false, false, false, r.is_ext());
            self.emit(0xF7);
            self.modrm(3, 0, r.low3());
            self.emit_i32(imm);
        }
    }

    // ---- Hardware Atomics (x86_64 LOCK prefix) ----

    /// An instruction on `bytes` bytes at `[rcx]` with register `reg` (RAX or RDX), whose
    /// opcode is `op8` for a byte and `op` otherwise: `lock` first if asked, then the
    /// operand-size prefix for 2 bytes or REX.W for 8.
    fn rcx_mem_op(&mut self, lock: bool, bytes: usize, op8: &[u8], op: &[u8], reg: Reg) {
        if lock {
            self.emit(0xF0);
        }
        if bytes == 2 {
            self.emit(0x66);
        }
        if bytes == 8 {
            self.rex(true, false, false, false);
        }
        for &b in if bytes == 1 { op8 } else { op } {
            self.emit(b);
        }
        self.modrm(0, reg.low3(), Reg::Rcx.low3());
    }

    /// `xchg [rcx], reg` of `bytes` bytes: locked without a prefix.
    pub fn xchg_rcx(&mut self, bytes: usize, reg: Reg) {
        self.writes(reg);
        self.rcx_mem_op(false, bytes, &[0x86], &[0x87], reg);
    }

    /// `lock xadd [rcx], reg` of `bytes` bytes.
    pub fn lock_xadd_rcx(&mut self, bytes: usize, reg: Reg) {
        self.writes(reg);
        self.rcx_mem_op(true, bytes, &[0x0F, 0xC0], &[0x0F, 0xC1], reg);
    }

    /// `lock cmpxchg [rcx], reg` of `bytes` bytes: compares with the same width of RAX.
    pub fn lock_cmpxchg_rcx(&mut self, bytes: usize, reg: Reg) {
        self.writes(Reg::Rax);
        self.rcx_mem_op(true, bytes, &[0x0F, 0xB0], &[0x0F, 0xB1], reg);
    }

    /// `lock or dword ptr [rsp], 0`: every earlier load and store is done before any later one, as after
    /// any locked instruction, and it changes nothing. Cheaper than `mfence`, which also orders what goes
    /// round the caches; no store here does. It writes the flags.
    pub fn fence(&mut self) {
        for b in [0xF0, 0x83, 0x0C, 0x24, 0x00] {
            self.emit(b);
        }
    }

    /// `pause`: a hint that this is a spin-wait loop.
    /// `n` bytes that do nothing, as few instructions as may be.
    pub fn nops(&mut self, mut n: usize) {
        const ALL: [&[u8]; 9] = [
            &[0x90],
            &[0x66, 0x90],
            &[0x0F, 0x1F, 0x00],
            &[0x0F, 0x1F, 0x40, 0],
            &[0x0F, 0x1F, 0x44, 0, 0],
            &[0x66, 0x0F, 0x1F, 0x44, 0, 0],
            &[0x0F, 0x1F, 0x80, 0, 0, 0, 0],
            &[0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0],
            &[0x66, 0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0],
        ];
        while n > 0 {
            let one = ALL[n.min(ALL.len()) - 1];
            self.code.extend_from_slice(one);
            n -= one.len();
        }
    }

    pub fn pause(&mut self) {
        self.emit(0xF3);
        self.emit(0x90);
    }

    /// `cpuid`: EAX, EBX, ECX and EDX for the leaf in EAX and subleaf in ECX.
    pub fn cpuid(&mut self) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rbx);
        self.writes(Reg::Rcx);
        self.writes(Reg::Rdx);
        self.emit(0x0F);
        self.emit(0xA2);
    }

    /// `xgetbv`: EDX:EAX from the extended control register numbered in ECX.
    pub fn xgetbv(&mut self) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rdx);
        self.emit(0x0F);
        self.emit(0x01);
        self.emit(0xD0);
    }

    /// `rdtsc`: the time-stamp counter in EDX:EAX.
    pub fn rdtsc(&mut self) {
        self.writes(Reg::Rax);
        self.writes(Reg::Rdx);
        self.emit(0x0F);
        self.emit(0x31);
    }

    /// `prefetcht0 [base]`.
    pub fn prefetcht0(&mut self, base: Reg) {
        if base.is_ext() {
            self.emit(0x41);
        }
        self.emit(0x0F);
        self.emit(0x18);
        self.emit_mem_base(1, base);
    }

    /// Extend the low `bytes` bytes of RAX to 64 bits, by sign or by zeros.
    pub fn extend_rax(&mut self, bytes: usize, signed: bool) {
        self.writes(Reg::Rax);
        match (bytes, signed) {
            (1, false) => self.movzx_rax_al(),
            (1, true) => self.movsx_rax_al(),
            (2, false) => self.movzx_rax_ax(),
            (2, true) => self.movsx_rax_ax(),
            (4, false) => self.mov_eax_eax(),
            (4, true) => self.movsxd_rax_eax(),
            _ => {}
        }
    }

    #[allow(dead_code)]
    pub fn emit_u32_raw(&mut self, v: u32) {
        self.emit_u32(v);
    }
}

#[cfg(test)]
mod atomic_encoding_tests {
    use super::{Asm, Reg};

    fn bytes(f: impl Fn(&mut Asm)) -> Vec<u8> {
        let mut a = Asm::new();
        f(&mut a);
        a.code
    }

    #[test]
    fn atomic_instructions_encode_as_the_manual_gives() {
        // xchg [rcx], al / ax / eax / rax
        assert_eq!(bytes(|a| a.xchg_rcx(1, Reg::Rax)), [0x86, 0x01]);
        assert_eq!(bytes(|a| a.xchg_rcx(2, Reg::Rax)), [0x66, 0x87, 0x01]);
        assert_eq!(bytes(|a| a.xchg_rcx(4, Reg::Rax)), [0x87, 0x01]);
        assert_eq!(bytes(|a| a.xchg_rcx(8, Reg::Rax)), [0x48, 0x87, 0x01]);
        // lock xadd [rcx], al / rax
        assert_eq!(bytes(|a| a.lock_xadd_rcx(1, Reg::Rax)), [0xF0, 0x0F, 0xC0, 0x01]);
        assert_eq!(bytes(|a| a.lock_xadd_rcx(8, Reg::Rax)), [0xF0, 0x48, 0x0F, 0xC1, 0x01]);
        // lock cmpxchg [rcx], dx / rdx
        assert_eq!(bytes(|a| a.lock_cmpxchg_rcx(2, Reg::Rdx)), [0xF0, 0x66, 0x0F, 0xB1, 0x11]);
        assert_eq!(bytes(|a| a.lock_cmpxchg_rcx(8, Reg::Rdx)), [0xF0, 0x48, 0x0F, 0xB1, 0x11]);
        assert_eq!(bytes(|a| a.fence()), [0xF0, 0x83, 0x0C, 0x24, 0x00]);
        assert_eq!(bytes(|a| a.pause()), [0xF3, 0x90]);
    }
}
