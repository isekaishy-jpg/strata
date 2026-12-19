//! Hand-written x86_64 machine code encoder for Windows x64.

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
}

impl Mem {
    pub fn at(base: Reg, disp: i32) -> Self {
        Mem { base, disp, index: None }
    }

    pub fn indexed(base: Reg, index: Reg, scale: u8, disp: i32) -> Self {
        Mem { base, disp, index: Some((index, scale)) }
    }

    fn x(&self) -> bool {
        self.index.is_some_and(|(r, _)| r.is_ext())
    }
}

impl From<Reg> for Mem {
    fn from(base: Reg) -> Self {
        Mem { base, disp: 0, index: None }
    }
}

#[derive(Default)]
pub struct Asm {
    pub code: Vec<u8>,
    /// The jumps of the function being emitted: where each one's 4-byte displacement is, and
    /// where it was patched to go. The emitter shortens the ones that reach afterwards.
    jumps: Vec<(usize, Option<usize>)>,
    /// Jump number by displacement position.
    jump_at: std::collections::HashMap<usize, usize>,
    /// The jump tables of the function being emitted, written after its code once the
    /// emitter has shortened its jumps and every position is final.
    pub switch_tables: Vec<SwitchTable>,
    /// Where each statement's code starts in the function being emitted, with its source
    /// position (`crate::ir::Instr::Pos`). Kept in step when the emitter shortens jumps.
    pub line_marks: Vec<StatementMark>,
}

/// Where a statement's code starts: code position, file, line, column, and for inlined code the
/// file and line of the call it was inlined at.
pub type StatementMark = (usize, u32, u32, u32, Option<(u32, u32)>);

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
        self.jumps.clear();
        self.jump_at.clear();
        self.switch_tables.clear();
        self.line_marks.clear();
    }

    /// The jumps recorded since `begin_function`: displacement position and target.
    pub fn jump_list(&self) -> Vec<(usize, usize)> {
        self.jumps.iter().filter_map(|&(at, t)| t.map(|t| (at, t))).collect()
    }

    fn record_jump(&mut self, disp_offset: usize) {
        self.jump_at.insert(disp_offset, self.jumps.len());
        self.jumps.push((disp_offset, None));
    }

    pub fn pos(&self) -> usize {
        self.code.len()
    }

    fn emit(&mut self, b: u8) {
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

    fn modrm(&mut self, md: u8, reg: u8, rm: u8) {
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
    pub fn jmp_r(&mut self, r: Reg) {
        self.rex(true, false, false, r.is_ext());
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
        if dst == src {
            return;
        }
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x89);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn mov_ri64(&mut self, dst: Reg, imm: i64) {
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
        self.rex(true, dst.is_ext(), false, false);
        self.emit(0x8B);
        self.modrm(0, dst.low3(), 5);
        let off = self.pos();
        self.emit_i32(0);
        off
    }

    fn emit_rbp_disp(&mut self, reg_field: u8, disp: i32) {
        if (-128..=127).contains(&disp) {
            self.modrm(1, reg_field, Reg::Rbp.low3());
            self.emit(disp as i8 as u8);
        } else {
            self.modrm(2, reg_field, Reg::Rbp.low3());
            self.emit_i32(disp);
        }
    }

    /// `lea dst, [rbp + disp]`
    pub fn lea_rbp_disp(&mut self, dst: Reg, disp: i32) {
        self.rex(true, dst.is_ext(), false, false);
        self.emit(0x8D);
        self.emit_rbp_disp(dst.low3(), disp);
    }

    /// `lea dst, [base + disp]` — compact 3-operand add-immediate (4B for disp8, 7B for disp32).
    pub fn lea_reg_disp(&mut self, dst: Reg, base: Reg, disp: i32) {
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
    pub fn load_rbp(&mut self, dst: Reg, disp: i32) {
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
    fn emit_mem(&mut self, reg_field: u8, m: Mem) {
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

    /// `movups xmm, [mem]`: 16 bytes, any alignment.
    pub fn movups_load(&mut self, dst: Xmm, m: Mem) {
        self.rex_opt(false, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0x10);
        self.emit_mem(dst.low3(), m);
    }

    /// `movups [mem], xmm`
    pub fn movups_store(&mut self, m: Mem, src: Xmm) {
        self.rex_opt(false, src.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0x11);
        self.emit_mem(src.low3(), m);
    }

    /// `xorps xmm, xmm`: zero a vector register.
    pub fn xorps_self(&mut self, x: Xmm) {
        self.rex_opt(false, x.is_ext(), false, x.is_ext());
        self.emit(0x0F);
        self.emit(0x57);
        self.modrm(3, x.low3(), x.low3());
    }

    /// Load `bytes` (8, 4, 2 or 1) from `[mem]` into a general register, zero-extended.
    pub fn load_at(&mut self, bytes: usize, dst: Reg, m: Mem) {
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
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x8B);
        self.emit_mem(dst.low3(), m);
    }

    /// `mov dst, dword ptr [base]` (zero-extends to 64-bit)
    pub fn load32_u(&mut self, dst: Reg, mem: impl Into<Mem>) {
        let m = mem.into();
        self.rex_opt(false, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x8B);
        self.emit_mem(dst.low3(), m);
    }

    /// `movsxd dst, dword ptr [base]`
    pub fn load32_s(&mut self, dst: Reg, mem: impl Into<Mem>) {
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x63);
        self.emit_mem(dst.low3(), m);
    }

    /// `movzx dst, word ptr [base]`
    pub fn load16_u(&mut self, dst: Reg, mem: impl Into<Mem>) {
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0xB7);
        self.emit_mem(dst.low3(), m);
    }

    /// `movsx dst, word ptr [base]`
    pub fn load16_s(&mut self, dst: Reg, mem: impl Into<Mem>) {
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0xBF);
        self.emit_mem(dst.low3(), m);
    }

    /// `movzx dst, byte ptr [base]`
    pub fn load8_u(&mut self, dst: Reg, mem: impl Into<Mem>) {
        let m = mem.into();
        self.rex(true, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0xB6);
        self.emit_mem(dst.low3(), m);
    }

    /// `movsx dst, byte ptr [base]`
    pub fn load8_s(&mut self, dst: Reg, mem: impl Into<Mem>) {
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
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x01);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn sub_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x29);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn imul_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xAF);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `imul dst, src, imm` (3-operand immediate multiply: 4-byte imm8 or 7-byte imm32)
    pub fn imul_rri(&mut self, dst: Reg, src: Reg, imm: i32) {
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
        self.rex(true, false, false, false);
        self.emit(0x99);
    }

    pub fn idiv_r(&mut self, divisor: Reg) {
        self.rex(true, false, false, divisor.is_ext());
        self.emit(0xF7);
        self.modrm(3, 7, divisor.low3());
    }

    /// `mul src`: RDX:RAX = RAX * src, unsigned.
    pub fn mul_r(&mut self, src: Reg) {
        self.rex(true, false, false, src.is_ext());
        self.emit(0xF7);
        self.modrm(3, 4, src.low3());
    }

    /// `imul src` (one operand): RDX:RAX = RAX * src, signed.
    pub fn imul_wide_r(&mut self, src: Reg) {
        self.rex(true, false, false, src.is_ext());
        self.emit(0xF7);
        self.modrm(3, 5, src.low3());
    }

    pub fn div_r(&mut self, divisor: Reg) {
        self.rex(true, false, false, divisor.is_ext());
        self.emit(0xF7);
        self.modrm(3, 6, divisor.low3());
    }

    /// `div r32`: EAX = EDX:EAX / the divisor's low half, EDX what is left; both are then
    /// zero in their high halves.
    pub fn div_r32(&mut self, divisor: Reg) {
        self.rex_opt(false, false, false, divisor.is_ext());
        self.emit(0xF7);
        self.modrm(3, 6, divisor.low3());
    }

    pub fn and_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x21);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn or_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x09);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn xor_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x31);
        self.modrm(3, src.low3(), dst.low3());
    }

    pub fn neg_r(&mut self, dst: Reg) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xF7);
        self.modrm(3, 3, dst.low3());
    }

    pub fn not_r(&mut self, dst: Reg) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xF7);
        self.modrm(3, 2, dst.low3());
    }

    pub fn shl_cl(&mut self, dst: Reg) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xD3);
        self.modrm(3, 4, dst.low3());
    }

    pub fn sar_cl(&mut self, dst: Reg) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xD3);
        self.modrm(3, 7, dst.low3());
    }

    pub fn shr_cl(&mut self, dst: Reg) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xD3);
        self.modrm(3, 5, dst.low3());
    }

    /// `rol`/`ror` by CL, of all 64 bits (`wide`) or of the low 32 (the rest are cleared).
    pub fn rot_cl(&mut self, dst: Reg, left: bool, wide: bool) {
        self.rex_opt(wide, false, false, dst.is_ext());
        self.emit(0xD3);
        self.modrm(3, if left { 0 } else { 1 }, dst.low3());
    }

    /// `rol`/`ror` by a constant, of all 64 bits (`wide`) or of the low 32.
    pub fn rot_imm8(&mut self, dst: Reg, left: bool, wide: bool, n: u8) {
        self.rex_opt(wide, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, if left { 0 } else { 1 }, dst.low3());
        self.emit(n & if wide { 63 } else { 31 });
    }

    pub fn shl_imm8(&mut self, dst: Reg, shift: u8) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, 4, dst.low3());
        self.emit(shift & 63);
    }

    pub fn sar_imm8(&mut self, dst: Reg, shift: u8) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, 7, dst.low3());
        self.emit(shift & 63);
    }

    pub fn shr_imm8(&mut self, dst: Reg, shift: u8) {
        self.rex(true, false, false, dst.is_ext());
        self.emit(0xC1);
        self.modrm(3, 5, dst.low3());
        self.emit(shift & 63);
    }

    /// `mov r32, 0`, which zero-extends. Unlike `xor r, r` it leaves the flags alone.
    pub fn mov_zero_keep_flags(&mut self, dst: Reg) {
        self.rex_opt(false, false, false, dst.is_ext());
        self.emit(0xB8 + dst.low3());
        self.emit_u32(0);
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
        self.rex(true, b.is_ext(), false, a.is_ext());
        self.emit(0x85);
        self.modrm(3, b.low3(), a.low3());
    }

    pub fn setcc_al(&mut self, cc: Cond) {
        self.emit(0x0F);
        self.emit(0x90 + (cc as u8));
        self.modrm(3, 0, 0);
    }

    /// Extend the low 1, 2 or 4 bytes of `src` into the whole of `dst`.
    pub fn ext_rr(&mut self, dst: Reg, src: Reg, bytes: u8, signed: bool) {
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
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xB6);
        self.modrm(3, 0, 0);
    }

    pub fn movsx_rax_al(&mut self) {
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xBE);
        self.modrm(3, 0, 0);
    }

    pub fn movzx_rax_ax(&mut self) {
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xB7);
        self.modrm(3, 0, 0);
    }

    pub fn movsx_rax_ax(&mut self) {
        self.rex(true, false, false, false);
        self.emit(0x0F);
        self.emit(0xBF);
        self.modrm(3, 0, 0);
    }

    pub fn mov_eax_eax(&mut self) {
        // Zero-extends eax into rax
        self.emit(0x89);
        self.modrm(3, 0, 0);
    }

    pub fn movsxd_rax_eax(&mut self) {
        self.rex(true, false, false, false);
        self.emit(0x63);
        self.modrm(3, 0, 0);
    }

    // ---- SSE2 Floating Point (f64) ----

    /// `movq xmm, r64`
    pub fn movq_xmm_r(&mut self, dst: Xmm, src: Reg) {
        self.emit(0x66);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x6E);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `movq r64, xmm`
    pub fn movq_r_xmm(&mut self, dst: Reg, src: Xmm) {
        self.emit(0x66);
        self.rex(true, src.is_ext(), false, dst.is_ext());
        self.emit(0x0F);
        self.emit(0x7E);
        self.modrm(3, src.low3(), dst.low3());
    }

    /// Copy one XMM register to another (emitted as `movaps xmm, xmm`).
    pub fn movsd_rr(&mut self, dst: Xmm, src: Xmm) {
        if dst == src {
            return;
        }
        // `movaps`: a whole-register copy. `movsd xmm, xmm` keeps the destination's upper
        // half, so it has to wait for whatever last wrote that register.
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x28);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `movsd xmm, [rbp + disp]`
    pub fn load_sd_rbp(&mut self, dst: Xmm, disp: i32) {
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), false, false);
        self.emit(0x0F);
        self.emit(0x10);
        self.emit_rbp_disp(dst.low3(), disp);
    }

    /// `movsd [rbp + disp], xmm`
    pub fn store_sd_rbp(&mut self, disp: i32, src: Xmm) {
        self.emit(0xF2);
        self.rex_opt(false, src.is_ext(), false, false);
        self.emit(0x0F);
        self.emit(0x11);
        self.emit_rbp_disp(src.low3(), disp);
    }

    /// `movsd xmm, [base]`
    pub fn load_sd_mem(&mut self, dst: Xmm, mem: impl Into<Mem>) {
        let m = mem.into();
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0x10);
        self.emit_mem(dst.low3(), m);
    }

    /// `movsd [base], xmm`
    pub fn store_sd_mem(&mut self, mem: impl Into<Mem>, src: Xmm) {
        let m = mem.into();
        self.emit(0xF2);
        self.rex_opt(false, src.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0x11);
        self.emit_mem(src.low3(), m);
    }

    /// `movupd xmm, [rbp + disp]` (128-bit callee-saved XMM restore)
    pub fn load_upd_rbp(&mut self, dst: Xmm, disp: i32) {
        self.emit(0x66);
        self.rex_opt(false, dst.is_ext(), false, false);
        self.emit(0x0F);
        self.emit(0x10);
        self.emit_rbp_disp(dst.low3(), disp);
    }

    /// `movupd [rbp + disp], xmm` (128-bit callee-saved XMM save)
    pub fn store_upd_rbp(&mut self, disp: i32, src: Xmm) {
        self.emit(0x66);
        self.rex_opt(false, src.is_ext(), false, false);
        self.emit(0x0F);
        self.emit(0x11);
        self.emit_rbp_disp(src.low3(), disp);
    }

    pub fn addsd(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x58);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn subsd(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x5C);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn mulsd(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x59);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn divsd(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x5E);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn sqrtsd(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x51);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn ucomisd(&mut self, lhs: Xmm, rhs: Xmm) {
        self.emit(0x66);
        self.rex_opt(false, lhs.is_ext(), false, rhs.is_ext());
        self.emit(0x0F);
        self.emit(0x2E);
        self.modrm(3, lhs.low3(), rhs.low3());
    }

    pub fn cvtsi2sd(&mut self, dst: Xmm, src: Reg) {
        self.emit(0xF2);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x2A);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn cvttsd2si(&mut self, dst: Reg, src: Xmm) {
        self.emit(0xF2);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x2C);
        self.modrm(3, dst.low3(), src.low3());
    }

    // ---- SSE2 Floating Point (f32) ----

    /// `movd xmm, r32`
    pub fn movd_xmm_r(&mut self, dst: Xmm, src: Reg) {
        self.emit(0x66);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x6E);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `movd r32, xmm`
    pub fn movd_r_xmm(&mut self, dst: Reg, src: Xmm) {
        self.emit(0x66);
        self.rex_opt(false, src.is_ext(), false, dst.is_ext());
        self.emit(0x0F);
        self.emit(0x7E);
        self.modrm(3, src.low3(), dst.low3());
    }

    /// `movss xmm, xmm`
    pub fn movss_rr(&mut self, dst: Xmm, src: Xmm) {
        if dst == src {
            return;
        }
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x10);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `movss xmm, [rbp + disp]`
    pub fn load_ss_rbp(&mut self, dst: Xmm, disp: i32) {
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, false);
        self.emit(0x0F);
        self.emit(0x10);
        self.emit_rbp_disp(dst.low3(), disp);
    }

    /// `movss [rbp + disp], xmm`
    pub fn store_ss_rbp(&mut self, disp: i32, src: Xmm) {
        self.emit(0xF3);
        self.rex_opt(false, src.is_ext(), false, false);
        self.emit(0x0F);
        self.emit(0x11);
        self.emit_rbp_disp(src.low3(), disp);
    }

    /// `movss xmm, [base]`
    pub fn load_ss_mem(&mut self, dst: Xmm, mem: impl Into<Mem>) {
        let m = mem.into();
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0x10);
        self.emit_mem(dst.low3(), m);
    }

    /// `movss [base], xmm`
    pub fn store_ss_mem(&mut self, mem: impl Into<Mem>, src: Xmm) {
        let m = mem.into();
        self.emit(0xF3);
        self.rex_opt(false, src.is_ext(), m.x(), m.base.is_ext());
        self.emit(0x0F);
        self.emit(0x11);
        self.emit_mem(src.low3(), m);
    }

    pub fn sqrtss(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x51);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn addss(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x58);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn subss(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x5C);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn mulss(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x59);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn divss(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x5E);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn ucomiss(&mut self, lhs: Xmm, rhs: Xmm) {
        self.rex_opt(false, lhs.is_ext(), false, rhs.is_ext());
        self.emit(0x0F);
        self.emit(0x2E);
        self.modrm(3, lhs.low3(), rhs.low3());
    }

    pub fn cvtsi2ss(&mut self, dst: Xmm, src: Reg) {
        self.emit(0xF3);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x2A);
        self.modrm(3, dst.low3(), src.low3());
    }

    pub fn cvttss2si(&mut self, dst: Reg, src: Xmm) {
        self.emit(0xF3);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x2C);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `cvtss2sd xmm, xmm` (f32 -> f64)
    pub fn cvtss2sd(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF3);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x5A);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `cvtsd2ss xmm, xmm` (f64 -> f32)
    pub fn cvtsd2ss(&mut self, dst: Xmm, src: Xmm) {
        self.emit(0xF2);
        self.rex_opt(false, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0x5A);
        self.modrm(3, dst.low3(), src.low3());
    }

    // ---- 256-bit AVX / AVX2 Packed SIMD (VEX 3-byte prefix) ----

    /// `vmovupd ymm, [base]` (256-bit unaligned load)
    pub fn vmovupd_load256(&mut self, dst: Xmm, base: Reg) {
        self.emit(0xC4);
        let b1 = ((!dst.is_ext() as u8) << 7) | (1 << 6) | ((!base.is_ext() as u8) << 5) | 0x01;
        self.emit(b1);
        self.emit(0x7D); // W=0, vvvv=1111, L=1 (256-bit), pp=01 (66)
        self.emit(0x10);
        self.emit_mem_base(dst.low3(), base);
    }

    /// `vmovupd [base], ymm` (256-bit unaligned store)
    pub fn vmovupd_store256(&mut self, base: Reg, src: Xmm) {
        self.emit(0xC4);
        let b1 = ((!src.is_ext() as u8) << 7) | (1 << 6) | ((!base.is_ext() as u8) << 5) | 0x01;
        self.emit(b1);
        self.emit(0x7D); // W=0, vvvv=1111, L=1 (256-bit), pp=01 (66)
        self.emit(0x11);
        self.emit_mem_base(src.low3(), base);
    }

    /// 256-bit VEX packed binary op: `v<op> dst, lhs, rhs` (pp=0 for ps, pp=1 for pd/i32)
    pub fn avx256_packed_rrr(&mut self, pp: u8, op: u8, dst: Xmm, lhs: Xmm, rhs: Xmm) {
        self.emit(0xC4);
        let b1 = ((!dst.is_ext() as u8) << 7) | (1 << 6) | ((!rhs.is_ext() as u8) << 5) | 0x01;
        self.emit(b1);
        let vvvv = (!(lhs.low3() | ((lhs.is_ext() as u8) << 3))) & 0x0F;
        let b2 = (vvvv << 3) | (1 << 2) | (pp & 0x03);
        self.emit(b2);
        self.emit(op);
        self.modrm(3, dst.low3(), rhs.low3());
    }

    /// `vzeroupper` (avoids AVX->SSE transition penalties)
    pub fn vzeroupper(&mut self) {
        self.emit(0xC5);
        self.emit(0xF8);
        self.emit(0x77);
    }

    /// `popcnt r64, r64` (SSE4.2 hardware population count)
    pub fn popcnt_rr(&mut self, dst: Reg, src: Reg) {
        self.emit(0xF3);
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xB8);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `bsf r64, r64` (Bit Scan Forward — trailing zero index for non-zero src)
    pub fn bsf_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xBC);
        self.modrm(3, dst.low3(), src.low3());
    }

    /// `bsr r64, r64` (Bit Scan Reverse — highest set bit index for non-zero src)
    pub fn bsr_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, dst.is_ext(), false, src.is_ext());
        self.emit(0x0F);
        self.emit(0xBD);
        self.modrm(3, dst.low3(), src.low3());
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
        self.rcx_mem_op(false, bytes, &[0x86], &[0x87], reg);
    }

    /// `lock xadd [rcx], reg` of `bytes` bytes.
    pub fn lock_xadd_rcx(&mut self, bytes: usize, reg: Reg) {
        self.rcx_mem_op(true, bytes, &[0x0F, 0xC0], &[0x0F, 0xC1], reg);
    }

    /// `lock cmpxchg [rcx], reg` of `bytes` bytes: compares with the same width of RAX.
    pub fn lock_cmpxchg_rcx(&mut self, bytes: usize, reg: Reg) {
        self.rcx_mem_op(true, bytes, &[0x0F, 0xB0], &[0x0F, 0xB1], reg);
    }

    /// `mfence`: every earlier load and store is done before any later one.
    pub fn mfence(&mut self) {
        self.emit(0x0F);
        self.emit(0xAE);
        self.emit(0xF0);
    }

    /// `pause`: a hint that this is a spin-wait loop.
    pub fn pause(&mut self) {
        self.emit(0xF3);
        self.emit(0x90);
    }

    /// `cpuid`: EAX, EBX, ECX and EDX for the leaf in EAX and subleaf in ECX.
    pub fn cpuid(&mut self) {
        self.emit(0x0F);
        self.emit(0xA2);
    }

    /// `xgetbv`: EDX:EAX from the extended control register numbered in ECX.
    pub fn xgetbv(&mut self) {
        self.emit(0x0F);
        self.emit(0x01);
        self.emit(0xD0);
    }

    /// `rdtsc`: the time-stamp counter in EDX:EAX.
    pub fn rdtsc(&mut self) {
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

    // ---- 128-bit SSE2 SIMD Vector Instructions ----

    /// `movupd xmm, [base]` (128-bit unaligned load)
    pub fn movupd_load(&mut self, dst: Xmm, base: Reg) {
        self.emit(0x66);
        self.rex_opt(false, false, false, base.is_ext());
        self.emit(0x0F);
        self.emit(0x10);
        self.emit_mem_base(dst.low3(), base);
    }

    /// `movupd [base], xmm` (128-bit unaligned store)
    pub fn movupd_store(&mut self, base: Reg, src: Xmm) {
        self.emit(0x66);
        self.rex_opt(false, false, false, base.is_ext());
        self.emit(0x0F);
        self.emit(0x11);
        self.emit_mem_base(src.low3(), base);
    }

    /// Packed SSE2 128-bit op (`66 0F <op2> modrm`): addpd=0x58, subpd=0x5C, mulpd=0x59, divpd=0x5E, paddd=0xFE, psubd=0xFA
    pub fn sse2_packed_rr(&mut self, op2: u8, dst: Xmm, src: Xmm) {
        self.emit(0x66);
        self.emit(0x0F);
        self.emit(op2);
        self.modrm(3, dst.low3(), src.low3());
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
        assert_eq!(bytes(|a| a.mfence()), [0x0F, 0xAE, 0xF0]);
        assert_eq!(bytes(|a| a.pause()), [0xF3, 0x90]);
    }
}
