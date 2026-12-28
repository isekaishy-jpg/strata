//! The newer family of instructions (VEX): every float instruction, and the wide ones. Each has a
//! destination apart from its operands, and reads its last operand from a register or from memory
//! at any alignment. All float code is written in this family, for the moves it
//! saves, which every processor Strata's programs run on has.
//!
//! One table, `ALL`, says how each is encoded. The assembler writes from it and the disassembler
//! reads by it, so an instruction cannot be written that is not read back.

use super::x86_64::{Asm, Mem, Reg, Xmm};

/// What an instruction takes, in the order it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `dst, a, b`: `b` may be in memory.
    Three,
    /// `dst, a, b, imm8`.
    ThreeImm,
    /// `dst, a, b, c`: `c` is a register, named in the last byte.
    Four,
    /// `dst, src`: `src` may be in memory.
    Two,
    /// `dst, src, imm8`.
    TwoImm,
    /// `dst, src`: `dst` is 128 bits in the 256-bit form.
    TwoToHalf,
    /// `dst, src, imm8`, the opcode shared with others and told apart by this number: shifts.
    Shift(u8),
    /// `[mem], src`, or a register in place of the memory.
    Store,
    /// `[mem], mask, src`: memory alone.
    StoreWhere,
    /// `dst, src, imm8`: as `Store`, with a byte.
    StoreImm,
    /// `dst, a, r`: the last operand a general register or memory.
    FromGeneral,
    /// `dst, a, r, imm8`: as `FromGeneral`, with a byte.
    FromGeneralImm,
    /// `r, src, imm8`: one of a vector register's numbers in a general one, or in memory.
    MoveOutImm,
    /// `dst, r`: a general register's bits in a vector register.
    MoveIn,
    /// `r, src`: a vector register's bits in a general one.
    MoveOut,
    /// `r, src`: a general register made from a vector one, or from memory.
    ToGeneral,
    /// `r, r/m, count`: general registers alone.
    Count,
    /// `r, r/m, imm8`: general registers alone.
    Rotate,
    /// `high, low, r/m`: the 128 bits of RDX times the last, in two general registers.
    Product,
    /// `r, r, r/m`: general registers alone, the first written from the other two.
    General,
}

/// How one instruction is encoded.
#[derive(Debug, PartialEq, Eq)]
pub struct Vex {
    pub name: &'static str,
    /// The opcode map: 1 is `0F`, 2 `0F 38`, 3 `0F 3A`.
    pub map: u8,
    /// The prefix it stands for: 0 none, 1 `66`, 2 `F3`, 3 `F2`.
    pub pp: u8,
    /// The W bit where it tells instructions apart (or the width of a general register).
    pub w: Option<bool>,
    pub op: u8,
    pub shape: Shape,
    /// The register read by the 256-bit form that is 128 bits in both: the last operand of a
    /// `Two` or `ThreeImm`, the first of a `StoreImm`.
    pub half: bool,
}

/// The last operand of an instruction: a vector register, a general one, or memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operand {
    X(Xmm),
    G(Reg),
    M(Mem),
}

impl From<Xmm> for Operand {
    fn from(x: Xmm) -> Self {
        Operand::X(x)
    }
}

impl From<Reg> for Operand {
    fn from(r: Reg) -> Self {
        Operand::G(r)
    }
}

impl From<Mem> for Operand {
    fn from(m: Mem) -> Self {
        Operand::M(m)
    }
}

macro_rules! table {
    ($($id:ident $name:literal $map:literal $pp:literal $w:expr, $op:literal $shape:expr $(, $half:ident)?;)*) => {
        $(pub const $id: Vex = Vex { name: $name, map: $map, pp: $pp, w: $w, op: $op, shape: $shape, half: table!(@half $($half)?) };)*
        /// Every instruction of the family.
        pub const ALL: &[Vex] = &[$($id),*];
    };
    (@half half) => { true };
    (@half) => { false };
}

const ANY: Option<bool> = None;
const W0: Option<bool> = Some(false);
const W1: Option<bool> = Some(true);
use Shape::*;

table! {
    // Arithmetic.
    VADDSD "vaddsd" 1 3 ANY, 0x58 Three;
    VSUBSD "vsubsd" 1 3 ANY, 0x5C Three;
    VMULSD "vmulsd" 1 3 ANY, 0x59 Three;
    VDIVSD "vdivsd" 1 3 ANY, 0x5E Three;
    VMINSD "vminsd" 1 3 ANY, 0x5D Three;
    VMAXSD "vmaxsd" 1 3 ANY, 0x5F Three;
    VSQRTSD "vsqrtsd" 1 3 ANY, 0x51 Three;
    VADDSS "vaddss" 1 2 ANY, 0x58 Three;
    VSUBSS "vsubss" 1 2 ANY, 0x5C Three;
    VMULSS "vmulss" 1 2 ANY, 0x59 Three;
    VDIVSS "vdivss" 1 2 ANY, 0x5E Three;
    VMINSS "vminss" 1 2 ANY, 0x5D Three;
    VMAXSS "vmaxss" 1 2 ANY, 0x5F Three;
    VSQRTSS "vsqrtss" 1 2 ANY, 0x51 Three;
    VADDPD "vaddpd" 1 1 ANY, 0x58 Three;
    VSUBPD "vsubpd" 1 1 ANY, 0x5C Three;
    VMULPD "vmulpd" 1 1 ANY, 0x59 Three;
    VDIVPD "vdivpd" 1 1 ANY, 0x5E Three;
    VMINPD "vminpd" 1 1 ANY, 0x5D Three;
    VMAXPD "vmaxpd" 1 1 ANY, 0x5F Three;
    VSQRTPD "vsqrtpd" 1 1 ANY, 0x51 Two;
    VADDPS "vaddps" 1 0 ANY, 0x58 Three;
    VSUBPS "vsubps" 1 0 ANY, 0x5C Three;
    VMULPS "vmulps" 1 0 ANY, 0x59 Three;
    VDIVPS "vdivps" 1 0 ANY, 0x5E Three;
    VMINPS "vminps" 1 0 ANY, 0x5D Three;
    VMAXPS "vmaxps" 1 0 ANY, 0x5F Three;
    VSQRTPS "vsqrtps" 1 0 ANY, 0x51 Two;
    // The fused multiply-add: `132` is dst * b + a, `213` a * dst + b, `231` a * b + dst.
    VFMADD132SD "vfmadd132sd" 2 1 W1, 0x99 Three;
    VFMADD213SD "vfmadd213sd" 2 1 W1, 0xA9 Three;
    VFMADD231SD "vfmadd231sd" 2 1 W1, 0xB9 Three;
    VFMADD132SS "vfmadd132ss" 2 1 W0, 0x99 Three;
    VFMADD213SS "vfmadd213ss" 2 1 W0, 0xA9 Three;
    VFMADD231SS "vfmadd231ss" 2 1 W0, 0xB9 Three;
    VFMADD132PD "vfmadd132pd" 2 1 W1, 0x98 Three;
    VFMADD213PD "vfmadd213pd" 2 1 W1, 0xA8 Three;
    VFMADD231PD "vfmadd231pd" 2 1 W1, 0xB8 Three;
    VFMADD132PS "vfmadd132ps" 2 1 W0, 0x98 Three;
    VFMADD213PS "vfmadd213ps" 2 1 W0, 0xA8 Three;
    VFMADD231PS "vfmadd231ps" 2 1 W0, 0xB8 Three;
    // Bits: the magnitude, the sign, and a mask's choice.
    VANDPD "vandpd" 1 1 ANY, 0x54 Three;
    VANDNPD "vandnpd" 1 1 ANY, 0x55 Three;
    VORPD "vorpd" 1 1 ANY, 0x56 Three;
    VXORPD "vxorpd" 1 1 ANY, 0x57 Three;
    VANDPS "vandps" 1 0 ANY, 0x54 Three;
    VANDNPS "vandnps" 1 0 ANY, 0x55 Three;
    VORPS "vorps" 1 0 ANY, 0x56 Three;
    VXORPS "vxorps" 1 0 ANY, 0x57 Three;
    VBLENDVPS "vblendvps" 3 1 W0, 0x4A Four;
    VBLENDVPD "vblendvpd" 3 1 W0, 0x4B Four;
    VPBLENDVB "vpblendvb" 3 1 W0, 0x4C Four;
    VBLENDPS "vblendps" 3 1 ANY, 0x0C ThreeImm;
    VBLENDPD "vblendpd" 3 1 ANY, 0x0D ThreeImm;
    // Rounding to a whole number: 8 to the nearest even, 9 down, 10 up, 11 toward zero.
    VROUNDSS "vroundss" 3 1 ANY, 0x0A ThreeImm;
    VROUNDSD "vroundsd" 3 1 ANY, 0x0B ThreeImm;
    VROUNDPS "vroundps" 3 1 ANY, 0x08 TwoImm;
    VROUNDPD "vroundpd" 3 1 ANY, 0x09 TwoImm;
    // Comparisons: on the flags, and as a mask.
    VUCOMISD "vucomisd" 1 1 ANY, 0x2E Two;
    VUCOMISS "vucomiss" 1 0 ANY, 0x2E Two;
    VCMPSD "vcmpsd" 1 3 ANY, 0xC2 ThreeImm;
    VCMPSS "vcmpss" 1 2 ANY, 0xC2 ThreeImm;
    VCMPPD "vcmppd" 1 1 ANY, 0xC2 ThreeImm;
    VCMPPS "vcmpps" 1 0 ANY, 0xC2 ThreeImm;
    VMOVMSKPD "vmovmskpd" 1 1 ANY, 0x50 ToGeneral;
    VMOVMSKPS "vmovmskps" 1 0 ANY, 0x50 ToGeneral;
    VPMOVMSKB "vpmovmskb" 1 1 ANY, 0xD7 ToGeneral;
    VPTEST "vptest" 2 1 ANY, 0x17 Two;
    // Conversions.
    VCVTSD2SS "vcvtsd2ss" 1 3 ANY, 0x5A Three;
    VCVTSS2SD "vcvtss2sd" 1 2 ANY, 0x5A Three;
    VCVTSI2SD "vcvtsi2sd" 1 3 W1, 0x2A FromGeneral;
    VCVTSI2SS "vcvtsi2ss" 1 2 W1, 0x2A FromGeneral;
    VCVTTSD2SI "vcvttsd2si" 1 3 W1, 0x2C ToGeneral;
    VCVTTSS2SI "vcvttss2si" 1 2 W1, 0x2C ToGeneral;
    VCVTDQ2PS "vcvtdq2ps" 1 0 ANY, 0x5B Two;
    VCVTTPS2DQ "vcvttps2dq" 1 2 ANY, 0x5B Two;
    VCVTDQ2PD "vcvtdq2pd" 1 2 ANY, 0xE6 Two, half;
    VCVTPS2PD "vcvtps2pd" 1 0 ANY, 0x5A Two, half;
    VCVTPD2PS "vcvtpd2ps" 1 1 ANY, 0x5A TwoToHalf;
    VCVTTPD2DQ "vcvttpd2dq" 1 1 ANY, 0xE6 TwoToHalf;
    // Moves. A whole register is copied by `vmovaps`: `vmovsd` between registers keeps part of
    // the one it writes, and so waits for it.
    VMOVAPS "vmovaps" 1 0 ANY, 0x28 Two;
    VMOVAPS_TO "vmovaps" 1 0 ANY, 0x29 Store;
    VMOVUPS "vmovups" 1 0 ANY, 0x10 Two;
    VMOVUPS_TO "vmovups" 1 0 ANY, 0x11 Store;
    VMOVUPD "vmovupd" 1 1 ANY, 0x10 Two;
    VMOVUPD_TO "vmovupd" 1 1 ANY, 0x11 Store;
    VMOVSD "vmovsd" 1 3 ANY, 0x10 Two;
    VMOVSD_TO "vmovsd" 1 3 ANY, 0x11 Store;
    VMOVSS "vmovss" 1 2 ANY, 0x10 Two;
    VMOVSS_TO "vmovss" 1 2 ANY, 0x11 Store;
    VMOVDDUP "vmovddup" 1 3 ANY, 0x12 Two;
    VMOVQ_IN "vmovq" 1 1 W1, 0x6E MoveIn;
    VMOVD_IN "vmovd" 1 1 W0, 0x6E MoveIn;
    VMOVQ_OUT "vmovq" 1 1 W1, 0x7E MoveOut;
    VMOVD_OUT "vmovd" 1 1 W0, 0x7E MoveOut;
    // The lanes alone that the second operand has the top bit set of.
    VPMASKMOVD "vpmaskmovd" 2 1 W0, 0x8C Three;
    VPMASKMOVQ "vpmaskmovq" 2 1 W1, 0x8C Three;
    VPMASKMOVD_TO "vpmaskmovd" 2 1 W0, 0x8E StoreWhere;
    VPMASKMOVQ_TO "vpmaskmovq" 2 1 W1, 0x8E StoreWhere;
    // Elements put where they are wanted.
    VINSERTPS "vinsertps" 3 1 ANY, 0x21 ThreeImm;
    VEXTRACTPS "vextractps" 3 1 ANY, 0x17 StoreImm;
    VINSERTF128 "vinsertf128" 3 1 W0, 0x18 ThreeImm, half;
    VEXTRACTF128 "vextractf128" 3 1 W0, 0x19 StoreImm, half;
    VEXTRACTI128 "vextracti128" 3 1 W0, 0x39 StoreImm, half;
    VBROADCASTSS "vbroadcastss" 2 1 W0, 0x18 Two, half;
    VBROADCASTSD "vbroadcastsd" 2 1 W0, 0x19 Two, half;
    VSHUFPS "vshufps" 1 0 ANY, 0xC6 ThreeImm;
    VSHUFPD "vshufpd" 1 1 ANY, 0xC6 ThreeImm;
    VPERMILPS "vpermilps" 3 1 W0, 0x04 TwoImm;
    VPERMILPD "vpermilpd" 3 1 W0, 0x05 TwoImm;
    VPERM2F128 "vperm2f128" 3 1 W0, 0x06 ThreeImm;
    VPERMPD "vpermpd" 3 1 W1, 0x01 TwoImm;
    VPERMPS "vpermps" 2 1 W0, 0x16 Three;
    VUNPCKLPS "vunpcklps" 1 0 ANY, 0x14 Three;
    VUNPCKHPS "vunpckhps" 1 0 ANY, 0x15 Three;
    VUNPCKLPD "vunpcklpd" 1 1 ANY, 0x14 Three;
    VUNPCKHPD "vunpckhpd" 1 1 ANY, 0x15 Three;
    VMOVHLPS "vmovhlps" 1 0 ANY, 0x12 Three;
    // Whole numbers, several at a time.
    VPADDB "vpaddb" 1 1 ANY, 0xFC Three;
    VPADDW "vpaddw" 1 1 ANY, 0xFD Three;
    VPADDD "vpaddd" 1 1 ANY, 0xFE Three;
    VPADDQ "vpaddq" 1 1 ANY, 0xD4 Three;
    VPSUBB "vpsubb" 1 1 ANY, 0xF8 Three;
    VPSUBW "vpsubw" 1 1 ANY, 0xF9 Three;
    VPSUBD "vpsubd" 1 1 ANY, 0xFA Three;
    VPSUBQ "vpsubq" 1 1 ANY, 0xFB Three;
    VPMULLW "vpmullw" 1 1 ANY, 0xD5 Three;
    VPMULLD "vpmulld" 2 1 ANY, 0x40 Three;
    VPMULUDQ "vpmuludq" 1 1 ANY, 0xF4 Three;
    VPMULDQ "vpmuldq" 2 1 ANY, 0x28 Three;
    VPAND "vpand" 1 1 ANY, 0xDB Three;
    VPANDN "vpandn" 1 1 ANY, 0xDF Three;
    VPOR "vpor" 1 1 ANY, 0xEB Three;
    VPXOR "vpxor" 1 1 ANY, 0xEF Three;
    VPCMPEQB "vpcmpeqb" 1 1 ANY, 0x74 Three;
    VPCMPEQW "vpcmpeqw" 1 1 ANY, 0x75 Three;
    VPCMPEQD "vpcmpeqd" 1 1 ANY, 0x76 Three;
    VPCMPEQQ "vpcmpeqq" 2 1 ANY, 0x29 Three;
    VPCMPGTB "vpcmpgtb" 1 1 ANY, 0x64 Three;
    VPCMPGTW "vpcmpgtw" 1 1 ANY, 0x65 Three;
    VPCMPGTD "vpcmpgtd" 1 1 ANY, 0x66 Three;
    VPCMPGTQ "vpcmpgtq" 2 1 ANY, 0x37 Three;
    VPMINSB "vpminsb" 2 1 ANY, 0x38 Three;
    VPMINSW "vpminsw" 1 1 ANY, 0xEA Three;
    VPMINSD "vpminsd" 2 1 ANY, 0x39 Three;
    VPMINUB "vpminub" 1 1 ANY, 0xDA Three;
    VPMINUW "vpminuw" 2 1 ANY, 0x3A Three;
    VPMINUD "vpminud" 2 1 ANY, 0x3B Three;
    VPMAXSB "vpmaxsb" 2 1 ANY, 0x3C Three;
    VPMAXSW "vpmaxsw" 1 1 ANY, 0xEE Three;
    VPMAXSD "vpmaxsd" 2 1 ANY, 0x3D Three;
    VPMAXUB "vpmaxub" 1 1 ANY, 0xDE Three;
    VPMAXUW "vpmaxuw" 2 1 ANY, 0x3E Three;
    VPMAXUD "vpmaxud" 2 1 ANY, 0x3F Three;
    VPSLLW "vpsllw" 1 1 ANY, 0x71 Shift(6);
    VPSRLW "vpsrlw" 1 1 ANY, 0x71 Shift(2);
    VPSRAW "vpsraw" 1 1 ANY, 0x71 Shift(4);
    VPSLLD "vpslld" 1 1 ANY, 0x72 Shift(6);
    VPSRLD "vpsrld" 1 1 ANY, 0x72 Shift(2);
    VPSRAD "vpsrad" 1 1 ANY, 0x72 Shift(4);
    VPSLLQ "vpsllq" 1 1 ANY, 0x73 Shift(6);
    VPSRLQ "vpsrlq" 1 1 ANY, 0x73 Shift(2);
    VPSRLDQ "vpsrldq" 1 1 ANY, 0x73 Shift(3);
    VPSHUFD "vpshufd" 1 1 ANY, 0x70 TwoImm;
    // General registers shifted by the amount in any other, taken modulo 64.
    SHLX "shlx" 2 1 W1, 0xF7 Count;
    SHRX "shrx" 2 3 W1, 0xF7 Count;
    SARX "sarx" 2 2 W1, 0xF7 Count;
    // A general register turned right by a constant into another, all of it or its low 32 bits, the rest then 0.
    RORX "rorx" 3 3 W1, 0xF0 Rotate;
    RORX32 "rorx" 3 3 W0, 0xF0 Rotate;
    // RDX times the last operand, every bit of it and no flag.
    MULX "mulx" 2 3 W1, 0xF6 Product;
    // The second operand turned over, and the third: `~a & b`.
    ANDN "andn" 2 0 W1, 0xF2 General;
    // The low bits of the second operand put where the third has bits set, and taken from there.
    PDEP "pdep" 2 3 W1, 0xF5 General;
    PEXT "pext" 2 2 W1, 0xF5 General;
    VPSHUFB "vpshufb" 2 1 ANY, 0x00 Three;
    VPERMQ "vpermq" 3 1 W1, 0x00 TwoImm;
    VBROADCASTI128 "vbroadcasti128" 2 1 W0, 0x5A Two, half;
    VPMULHW "vpmulhw" 1 1 ANY, 0xE5 Three;
    VPMULHUW "vpmulhuw" 1 1 ANY, 0xE4 Three;
    VPMULHRSW "vpmulhrsw" 2 1 ANY, 0x0B Three;
    VPADDSB "vpaddsb" 1 1 ANY, 0xEC Three;
    VPADDSW "vpaddsw" 1 1 ANY, 0xED Three;
    VPADDUSB "vpaddusb" 1 1 ANY, 0xDC Three;
    VPADDUSW "vpaddusw" 1 1 ANY, 0xDD Three;
    VPSUBSB "vpsubsb" 1 1 ANY, 0xE8 Three;
    VPSUBSW "vpsubsw" 1 1 ANY, 0xE9 Three;
    VPSUBUSB "vpsubusb" 1 1 ANY, 0xD8 Three;
    VPSUBUSW "vpsubusw" 1 1 ANY, 0xD9 Three;
    VPAVGB "vpavgb" 1 1 ANY, 0xE0 Three;
    VPAVGW "vpavgw" 1 1 ANY, 0xE3 Three;
    VPMADDWD "vpmaddwd" 1 1 ANY, 0xF5 Three;
    VAESENC "vaesenc" 2 1 ANY, 0xDC Three;
    VAESENCLAST "vaesenclast" 2 1 ANY, 0xDD Three;
    VAESDEC "vaesdec" 2 1 ANY, 0xDE Three;
    VAESDECLAST "vaesdeclast" 2 1 ANY, 0xDF Three;
    VAESIMC "vaesimc" 2 1 ANY, 0xDB Two;
    VPCLMULQDQ "vpclmulqdq" 3 1 ANY, 0x44 ThreeImm;
    VPSADBW "vpsadbw" 1 1 ANY, 0xF6 Three;
    VPBROADCASTB "vpbroadcastb" 2 1 W0, 0x78 Two, half;
    VPBROADCASTW "vpbroadcastw" 2 1 W0, 0x79 Two, half;
    VPBROADCASTD "vpbroadcastd" 2 1 W0, 0x58 Two, half;
    VPBROADCASTQ "vpbroadcastq" 2 1 W0, 0x59 Two, half;
    VPACKSSDW "vpackssdw" 1 1 ANY, 0x6B Three;
    VPACKSSWB "vpacksswb" 1 1 ANY, 0x63 Three;
    VPACKUSDW "vpackusdw" 2 1 ANY, 0x2B Three;
    VPACKUSWB "vpackuswb" 1 1 ANY, 0x67 Three;
    VPMOVSXBD "vpmovsxbd" 2 1 ANY, 0x21 Two, half;
    VPMOVZXBD "vpmovzxbd" 2 1 ANY, 0x31 Two, half;
    VPMOVSXWD "vpmovsxwd" 2 1 ANY, 0x23 Two, half;
    VPMOVZXWD "vpmovzxwd" 2 1 ANY, 0x33 Two, half;
    VPMOVSXBW "vpmovsxbw" 2 1 ANY, 0x20 Two, half;
    VPMOVZXBW "vpmovzxbw" 2 1 ANY, 0x30 Two, half;
    VPMOVSXBQ "vpmovsxbq" 2 1 ANY, 0x22 Two, half;
    VPMOVZXBQ "vpmovzxbq" 2 1 ANY, 0x32 Two, half;
    VPMOVSXWQ "vpmovsxwq" 2 1 ANY, 0x24 Two, half;
    VPMOVZXWQ "vpmovzxwq" 2 1 ANY, 0x34 Two, half;
    VPMOVSXDQ "vpmovsxdq" 2 1 ANY, 0x25 Two, half;
    VPMOVZXDQ "vpmovzxdq" 2 1 ANY, 0x35 Two, half;
    VPABSB "vpabsb" 2 1 ANY, 0x1C Two;
    VPABSW "vpabsw" 2 1 ANY, 0x1D Two;
    VPABSD "vpabsd" 2 1 ANY, 0x1E Two;
    // Shifted by the amount in the low half of a register, whatever the width.
    VPSLLW_BY "vpsllw" 1 1 ANY, 0xF1 Three, half;
    VPSLLD_BY "vpslld" 1 1 ANY, 0xF2 Three, half;
    VPSLLQ_BY "vpsllq" 1 1 ANY, 0xF3 Three, half;
    VPSRLW_BY "vpsrlw" 1 1 ANY, 0xD1 Three, half;
    VPSRLD_BY "vpsrld" 1 1 ANY, 0xD2 Three, half;
    VPSRLQ_BY "vpsrlq" 1 1 ANY, 0xD3 Three, half;
    VPSRAW_BY "vpsraw" 1 1 ANY, 0xE1 Three, half;
    VPSRAD_BY "vpsrad" 1 1 ANY, 0xE2 Three, half;
    // Each by an amount of its own.
    VPSLLVD "vpsllvd" 2 1 W0, 0x47 Three;
    VPSLLVQ "vpsllvq" 2 1 W1, 0x47 Three;
    VPSRLVD "vpsrlvd" 2 1 W0, 0x45 Three;
    VPSRLVQ "vpsrlvq" 2 1 W1, 0x45 Three;
    VPSRAVD "vpsravd" 2 1 W0, 0x46 Three;
    // Whole numbers put together, and taken apart.
    VPUNPCKLWD "vpunpcklwd" 1 1 ANY, 0x61 Three;
    VPUNPCKLDQ "vpunpckldq" 1 1 ANY, 0x62 Three;
    VPUNPCKLQDQ "vpunpcklqdq" 1 1 ANY, 0x6C Three;
    VINSERTI128 "vinserti128" 3 1 W0, 0x38 ThreeImm, half;
    VPBLENDD "vpblendd" 3 1 W0, 0x02 ThreeImm;
    VPINSRB "vpinsrb" 3 1 W0, 0x20 FromGeneralImm;
    VPINSRW "vpinsrw" 1 1 W0, 0xC4 FromGeneralImm;
    VPINSRD "vpinsrd" 3 1 W0, 0x22 FromGeneralImm;
    VPINSRQ "vpinsrq" 3 1 W1, 0x22 FromGeneralImm;
    VPEXTRB "vpextrb" 3 1 W0, 0x14 MoveOutImm;
    VPEXTRW "vpextrw" 3 1 W0, 0x15 MoveOutImm;
    VPEXTRD "vpextrd" 3 1 W0, 0x16 MoveOutImm;
    VPEXTRQ "vpextrq" 3 1 W1, 0x16 MoveOutImm;
}

/// How `vroundsd` and its kin round: to the nearest with ties to even, down, up, toward zero,
/// each raising no flag.
pub mod round {
    pub const EVEN: u8 = 8;
    pub const DOWN: u8 = 9;
    pub const UP: u8 = 10;
    pub const ZERO: u8 = 11;
}

impl Asm {
    /// `name dst, src` (`Two`, `MoveIn`), 128 bits or fewer.
    pub fn v2(&mut self, v: &Vex, dst: Xmm, src: impl Into<Operand>) {
        debug_assert!(matches!(v.shape, Two | MoveIn), "{}", v.name);
        self.vex(v, false, dst as u8, 0, src.into(), None);
    }

    /// `name dst, a, b` (`Three`, `FromGeneral`), 128 bits or fewer.
    pub fn v3(&mut self, v: &Vex, dst: Xmm, a: Xmm, b: impl Into<Operand>) {
        debug_assert!(matches!(v.shape, Three | FromGeneral), "{}", v.name);
        self.vex(v, false, dst as u8, a as u8, b.into(), None);
    }

    /// `name [mem], src` (`Store`), 128 bits or fewer.
    pub fn vstore(&mut self, v: &Vex, to: Mem, src: Xmm) {
        debug_assert!(matches!(v.shape, Store), "{}", v.name);
        self.vex(v, false, src as u8, 0, to.into(), None);
    }

    /// `name r, src`: a general register from a vector one.
    pub fn vout(&mut self, v: &Vex, dst: Reg, src: Xmm) {
        match v.shape {
            // The vector register is in the place of the destination of other instructions.
            MoveOut => self.vex(v, false, src as u8, 0, dst.into(), None),
            ToGeneral => self.vex(v, false, dst as u8, 0, src.into(), None),
            _ => unreachable!("{} gives no general register", v.name),
        }
    }

    /// `name dst, value, count` (`Count`).
    pub fn vcount(&mut self, v: &Vex, dst: Reg, value: Reg, count: Reg) {
        debug_assert!(matches!(v.shape, Count), "{}", v.name);
        self.vex(v, false, dst as u8, count as u8, value.into(), None);
    }

    /// `rorx dst, src, n`: all 64 bits of `src` turned right (`wide`), or its low 32 and the rest 0.
    pub fn rorx(&mut self, dst: Reg, src: Reg, wide: bool, n: u8) {
        self.vex(if wide { &RORX } else { &RORX32 }, false, dst as u8, 0, src.into(), Some(n));
    }

    /// `andn dst, a, b`: `~a & b`.
    pub fn andn(&mut self, dst: Reg, a: Reg, b: impl Into<Operand>) {
        self.vex(&ANDN, false, dst as u8, a as u8, b.into(), None);
    }

    /// `mulx high, low, by`: RDX times `by`.
    pub fn mulx(&mut self, high: Reg, low: Reg, by: impl Into<Operand>) {
        self.vex(&MULX, false, high as u8, low as u8, by.into(), None);
    }

    /// Any instruction of the family: `reg` and `first` by their numbers, in the places the
    /// shape gives them, `last` the operand that may be memory, and the byte that ends it. `wide`
    /// works 256 bits.
    pub fn vex(&mut self, v: &Vex, wide: bool, reg: u8, first: u8, last: Operand, imm: Option<u8>) {
        debug_assert_eq!(imm.is_some(), matches!(v.shape, ThreeImm | Four | TwoImm | Shift(_) | StoreImm | FromGeneralImm | MoveOutImm | Rotate), "{}", v.name);
        let (b, x) = match last {
            Operand::X(r) => (r as u8 >= 8, false),
            Operand::G(r) => (r.is_ext(), false),
            Operand::M(m) => (m.base.is_ext(), m.x()),
        };
        self.wrote |= match v.shape {
            // These set the flags.
            _ if [VUCOMISD.op, VPTEST.op].contains(&v.op) && v.shape == Two => 0,
            ToGeneral | Count | Rotate | General => 1 << reg,
            Product => 1 << reg | 1 << first,
            Shift(_) => 1 << (16 + first),
            MoveOut | MoveOutImm | Store | StoreWhere | StoreImm => match last {
                Operand::X(r) => 1 << (16 + r as u32),
                Operand::G(r) => 1 << r as u32,
                Operand::M(_) => 0,
            },
            Three | ThreeImm | Four | Two | TwoToHalf | TwoImm | FromGeneral | FromGeneralImm | MoveIn => 1 << (16 + reg),
        };
        let w = v.w == Some(true);
        // The register numbers' top bits, and the second operand whole, are written inverted.
        let first_bits = (!first & 0x0F) << 3 | (wide as u8) << 2 | v.pp;
        let r = ((reg < 8) as u8) << 7;
        if v.map == 1 && !w && !x && !b {
            self.emit(0xC5);
            self.emit(r | first_bits);
        } else {
            self.emit(0xC4);
            self.emit(r | ((!x) as u8) << 6 | ((!b) as u8) << 5 | v.map);
            self.emit((w as u8) << 7 | first_bits);
        }
        self.emit(v.op);
        match last {
            Operand::X(m) => self.modrm(3, reg & 7, m as u8 & 7),
            Operand::G(m) => self.modrm(3, reg & 7, m.low3()),
            Operand::M(m) => self.emit_mem(reg & 7, m),
        }
        if let Some(i) = imm {
            self.emit(i);
            // A constant is found from the end of the instruction, which is now a byte on.
            if matches!(last, Operand::M(Mem { constant: Some(_), .. })) {
                let disp = self.pos() - 5;
                self.code[disp..disp + 4].copy_from_slice(&(-1i32).to_le_bytes());
            }
        }
    }
}

/// The instruction at `code[at..]`, which starts with `C4` or `C5`: its text, and where the next
/// one starts. `operand` reads the ModR/M byte at a place, with the top bits of its register, its
/// index and its base, and whether a register it names is general, and 64 bits wide: the number
/// in the register field, the operand's text, where it ends.
pub fn decode(
    code: &[u8],
    at: usize,
    operand: impl Fn(usize, [bool; 3], Option<bool>) -> (usize, String, usize),
) -> Option<(String, usize)> {
    let byte = |i: usize| code.get(at + i).copied();
    let (r, x, b, map, last, op_at) = match byte(0)? {
        0xC5 => (byte(1)? & 0x80 == 0, false, false, 1, byte(1)? & 0x7F, 2),
        0xC4 => {
            let b1 = byte(1)?;
            (b1 & 0x80 == 0, b1 & 0x40 == 0, b1 & 0x20 == 0, b1 & 0x1F, byte(2)?, 3)
        }
        _ => return None,
    };
    let w = byte(0)? == 0xC4 && last & 0x80 != 0;
    let (first, wide, pp, op) = ((!last >> 3 & 0x0F) as usize, last & 4 != 0, last & 3, byte(op_at)?);
    if (map, pp, op, wide) == (1, 0, 0x77, false) {
        return Some(("vzeroupper".to_string(), at + op_at + 1));
    }
    let extension = code.get(at + op_at + 1)? >> 3 & 7;
    let v = ALL.iter().find(|v| {
        (v.map, v.pp, v.op) == (map, pp, op) && v.w.is_none_or(|want| want == w) && !matches!(v.shape, Shift(n) if n != extension)
    })?;
    let general = matches!(v.shape, FromGeneral | FromGeneralImm | MoveIn | MoveOut | MoveOutImm | Count | Rotate | Product | General).then_some(w);
    let (reg, mut rm, mut next) = operand(at + op_at + 1, [r, x, b], general);
    let file = if wide { "ymm" } else { "xmm" };
    // A register the operand reader names is `xmm`: in a 256-bit form it is the whole of it.
    if wide && !v.half && rm.starts_with("xmm") {
        rm.replace_range(..3, "ymm");
    }
    let mut imm = || -> Option<u8> {
        next += 1;
        code.get(next - 1).copied()
    };
    let name = v.name;
    let text = match v.shape {
        Three | FromGeneral => format!("{name} {file}{reg}, {file}{first}, {rm}"),
        FromGeneralImm => format!("{name} xmm{reg}, xmm{first}, {rm}, {}", imm()?),
        MoveOutImm => format!("{name} {rm}, xmm{reg}, {}", imm()?),
        ThreeImm => format!("{name} {file}{reg}, {file}{first}, {rm}, {}", imm()?),
        Four => format!("{name} {file}{reg}, {file}{first}, {rm}, {file}{}", imm()? >> 4),
        Two => format!("{name} {file}{reg}, {rm}"),
        // (Memory says how much of it is read: what is written does not.)
        TwoToHalf if rm.starts_with('[') => format!("{name} xmm{reg}, {file}word ptr {rm}"),
        TwoToHalf => format!("{name} xmm{reg}, {rm}"),
        TwoImm => format!("{name} {file}{reg}, {rm}, {}", imm()?),
        Shift(_) => format!("{name} {file}{first}, {rm}, {}", imm()?),
        Store => format!("{name} {rm}, {file}{reg}"),
        StoreWhere => format!("{name} {rm}, {file}{first}, {file}{reg}"),
        StoreImm => format!("{name} {rm}, {file}{reg}, {}", imm()?),
        MoveIn => format!("{name} xmm{reg}, {rm}"),
        MoveOut => format!("{name} {rm}, xmm{reg}"),
        ToGeneral => format!("{name} {}, {rm}", general_name(reg, w)),
        Rotate => format!("{name} {}, {rm}, {}", general_name(reg, w), imm()?),
        Count => format!("{name} {}, {rm}, {}", general_name(reg, w), general_name(first, w)),
        Product | General => format!("{name} {}, {}, {rm}", general_name(reg, w), general_name(first, w)),
    };
    Some((text, next))
}

fn general_name(reg: usize, wide: bool) -> &'static str {
    const NAMES: [[&str; 2]; 16] = [
        ["eax", "rax"], ["ecx", "rcx"], ["edx", "rdx"], ["ebx", "rbx"], ["esp", "rsp"], ["ebp", "rbp"], ["esi", "rsi"], ["edi", "rdi"],
        ["r8d", "r8"], ["r9d", "r9"], ["r10d", "r10"], ["r11d", "r11"], ["r12d", "r12"], ["r13d", "r13"], ["r14d", "r14"], ["r15d", "r15"],
    ];
    NAMES[reg & 15][wide as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::disasm::instruction_text;

    /// Every instruction in the forms that use each part of its encoding: low registers, high
    /// ones, and memory with and without an index; and 256 bits wide where it has that form.
    fn forms() -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let narrow_only = |v: &Vex| {
            v.name.ends_with("sd") && !v.name.starts_with("vbroadcast") || v.name.ends_with("ss") && !v.name.starts_with("vbroadcast")
                || matches!(v.shape, MoveIn | MoveOut | MoveOutImm | FromGeneral | FromGeneralImm | Count | Rotate | Product | General) || v.name.ends_with("2si") || ["vinsertps", "vextractps", "vmovhlps", "vpclmulqdq"].contains(&v.name) || v.name.starts_with("vaes")
        };
        let wide_only = |v: &Vex| ["vinsertf128", "vextractf128", "vextracti128", "vinserti128", "vbroadcastsd", "vperm2f128", "vpermpd", "vpermps", "vpermq", "vbroadcasti128"].contains(&v.name);
        let registers_only = |v: &Vex| matches!(v.shape, ToGeneral | Shift(_)) || v.name == "vmovhlps";
        let memory_only = |v: &Vex| matches!(v.shape, Store | StoreWhere | StoreImm) || ["vmovsd", "vmovss", "vpmaskmovd", "vpmaskmovq", "vbroadcasti128"].contains(&v.name);
        for v in ALL {
            for (wide, reg, first, third) in [(false, 1u8, 2u8, 3u8), (false, 9, 10, 11), (true, 4, 13, 14), (true, 12, 5, 6)] {
                if wide && narrow_only(v) || !wide && wide_only(v) {
                    continue;
                }
                let imm = match v.shape {
                    ThreeImm | TwoImm | StoreImm | FromGeneralImm | MoveOutImm | Rotate | Shift(_) => Some(1),
                    Four => Some(7 << 4),
                    _ => None,
                };
                let register = match v.shape {
                    FromGeneral | FromGeneralImm | MoveIn | MoveOut | MoveOutImm | Count | Rotate | Product | General => Operand::G(if third < 8 { Reg::Rbx } else { Reg::R11 }),
                    _ => Operand::X([Xmm::Xmm3, Xmm::Xmm6, Xmm::Xmm11, Xmm::Xmm14][[3, 6, 11, 14].iter().position(|&n| n == third).unwrap()]),
                };
                let memory = if third < 8 { Mem::at(Reg::Rbp, 0) } else { Mem::indexed(Reg::R12, Reg::R9, 3, -200) };
                let operands = [(!memory_only(v)).then_some(register), (!registers_only(v)).then_some(Operand::M(memory))];
                // An instruction with no second operand leaves its place empty.
                let first = if matches!(v.shape, Three | ThreeImm | Four | StoreWhere | FromGeneral | FromGeneralImm | Count | Product | General) { first } else { 0 };
                let (reg, first) = if let Shift(n) = v.shape { (n, reg) } else { (reg, first) };
                for last in operands.into_iter().flatten() {
                    let mut asm = Asm::new();
                    asm.vex(v, wide, reg, first, last, imm);
                    out.push((instruction_text(&asm.code), asm.code));
                }
            }
        }
        out
    }

    /// The text and bytes of every form, pinned by a digest. LLVM's assembler writes the same bytes
    /// for the same text: `python tools/check/vex.py` asks it again, after a change here, and
    /// says what to pin.
    #[test]
    fn every_instruction_is_written_as_llvm_writes_it_and_read_back() {
        let hex = |code: &[u8]| code.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
        let forms = forms();
        let listing: String = forms.iter().map(|(text, code)| format!("{text} | {}\n", hex(code))).collect();
        if let Some(to) = std::env::var_os("STRATA_VEX_FORMS") {
            std::fs::write(to, &listing).unwrap();
        }
        // Each is read back as itself: its own name, and the registers it was given.
        for v in ALL {
            assert!(forms.iter().any(|(text, _)| text.split(' ').next() == Some(v.name)), "{} is read as another", v.name);
        }
        let digest = listing.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
        assert_eq!((forms.len(), digest), (1546, 0xFE90_3F97_ECAF_E240), "the forms changed: run `python tools/check/vex.py`");
    }

    #[test]
    fn a_few_instructions_spelled_out() {
        let bytes = |f: &dyn Fn(&mut Asm)| {
            let mut a = Asm::new();
            f(&mut a);
            (instruction_text(&a.code), a.code)
        };
        let is = |f: &dyn Fn(&mut Asm), text: &str, code: &[u8]| assert_eq!(bytes(f), (text.to_string(), code.to_vec()));
        is(&|a| a.v3(&VADDSD, Xmm::Xmm4, Xmm::Xmm4, Xmm::Xmm5), "vaddsd xmm4, xmm4, xmm5", &[0xC5, 0xDB, 0x58, 0xE5]);
        is(&|a| a.v3(&VADDSD, Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm9), "vaddsd xmm0, xmm1, xmm9", &[0xC4, 0xC1, 0x73, 0x58, 0xC1]);
        is(&|a| a.v2(&VMOVQ_IN, Xmm::Xmm1, Reg::R11), "vmovq xmm1, r11", &[0xC4, 0xC1, 0xF9, 0x6E, 0xCB]);
        is(&|a| a.vout(&VCVTTSD2SI, Reg::Rax, Xmm::Xmm0), "vcvttsd2si rax, xmm0", &[0xC4, 0xE1, 0xFB, 0x2C, 0xC0]);
        is(&|a| a.vex(&VMOVUPS, true, 0, 0, Mem::at(Reg::Rdx, 0).into(), None), "vmovups ymm0, [rdx]", &[0xC5, 0xFC, 0x10, 0x02]);
        is(&|a| a.vzeroupper(), "vzeroupper", &[0xC5, 0xF8, 0x77]);
        // A copy from a high register to a low one is written from the other end, a byte shorter.
        is(&|a| a.copy_xmm(Xmm::Xmm0, Xmm::Xmm9), "vmovaps xmm0, xmm9", &[0xC5, 0x78, 0x29, 0xC8]);
        is(&|a| a.copy_xmm(Xmm::Xmm9, Xmm::Xmm0), "vmovaps xmm9, xmm0", &[0xC5, 0x78, 0x28, 0xC8]);
    }

    #[test]
    fn whole_number_instructions_spelled_out() {
        use crate::codegen::x86_64::Cond;
        let is = |f: &dyn Fn(&mut Asm), text: &str, code: &[u8]| {
            let mut a = Asm::new();
            f(&mut a);
            assert_eq!((instruction_text(&a.code), a.code), (text.to_string(), code.to_vec()));
        };
        is(&|a| a.lzcnt_rr(Reg::Rax, Reg::Rcx), "lzcnt rax, rcx", &[0xF3, 0x48, 0x0F, 0xBD, 0xC1]);
        is(&|a| a.tzcnt_rr(Reg::R9, Reg::R12), "tzcnt r9, r12", &[0xF3, 0x4D, 0x0F, 0xBC, 0xCC]);
        is(&|a| a.cmov_rr(Cond::L, Reg::Rax, Reg::R8), "cmovl rax, r8", &[0x49, 0x0F, 0x4C, 0xC0]);
        is(&|a| a.test_ri(Reg::Rcx, 1), "test cl, 1", &[0xF6, 0xC1, 0x01]);
        is(&|a| a.test_ri(Reg::Rsi, 8), "test sil, 8", &[0x40, 0xF6, 0xC6, 0x08]);
        use crate::codegen::x86_64::OpRm;
        is(&|a| a.op_rm(OpRm::Sub, Reg::R10, Mem::at(Reg::Rcx, 24)), "sub r10, [rcx + 24]", &[0x4C, 0x2B, 0x51, 0x18]);
        is(&|a| a.op_rm(OpRm::Imul, Reg::Rax, Mem::at(Reg::R9, 0)), "imul rax, [r9]", &[0x49, 0x0F, 0xAF, 0x01]);
        is(&|a| a.op_rm(OpRm::Cmp, Reg::R8, Mem::indexed(Reg::Rdx, Reg::R12, 3, 0)), "cmp r8, [rdx + r12*8]", &[0x4E, 0x3B, 0x04, 0xE2]);
        is(&|a| a.cmp_mr(Mem::at(Reg::R13, 0), Reg::Rbx), "cmp [r13], rbx", &[0x49, 0x39, 0x5D, 0x00]);
        is(&|a| a.cmp_mi(Mem::at(Reg::Rcx, 24), -7), "cmp qword ptr [rcx + 24], -7", &[0x48, 0x83, 0x79, 0x18, 0xF9]);
        is(&|a| a.cmp_byte_mi(Mem::indexed(Reg::R10, Reg::R9, 0, 2), 200), "cmp byte ptr [r10 + r9 + 2], 200", &[0x43, 0x80, 0x7C, 0x0A, 0x02, 0xC8]);
        is(&|a| a.cmov_rm(Cond::A, Reg::R9, Mem::frame(-8)), "cmova r9, [rbp - 8]", &[0x4C, 0x0F, 0x47, 0x4D, 0xF8]);
        is(&|a| a.set_low(Cond::L, Reg::Rsi), "setl sil", &[0x40, 0x0F, 0x9C, 0xC6]);
        is(&|a| a.low_byte_only(Reg::R9), "movzx r9d, r9b", &[0x45, 0x0F, 0xB6, 0xC9]);
        is(&|a| a.cmp_mi(Mem::at(Reg::Rcx, 24), 300), "cmp qword ptr [rcx + 24], 300", &[0x48, 0x81, 0x79, 0x18, 0x2C, 1, 0, 0]);
        is(&|a| a.test_ri(Reg::R10, 64), "test r10b, 64", &[0x41, 0xF6, 0xC2, 0x40]);
        is(&|a| a.test_ri(Reg::Rdx, 1024), "test edx, 1024", &[0xF7, 0xC2, 0x00, 0x04, 0x00, 0x00]);
    }

    #[test]
    fn a_constant_is_found_from_the_end_of_its_instruction() {
        // The linker adds to what the displacement holds: nothing, or the byte that comes after.
        let mut a = Asm::new();
        a.v3(&VMULSD, Xmm::Xmm9, Xmm::Xmm1, Mem::constant(3));
        a.vex(&VROUNDSD, false, 2, 2, Mem::constant(5).into(), Some(round::DOWN));
        assert_eq!(a.code[..8], [0xC5, 0x73, 0x59, 0x0D, 0, 0, 0, 0]);
        assert_eq!(a.code[8..], [0xC4, 0xE3, 0x69, 0x0B, 0x15, 0xFF, 0xFF, 0xFF, 0xFF, round::DOWN]);
        assert_eq!(a.take_constant_uses(), [(4, 3), (13, 5)]);
    }
}
