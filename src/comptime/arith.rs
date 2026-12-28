//! The arithmetic core: what an operation on numbers gives, shared by compile-time
//! evaluation and the optimizer's constant folding, so that both agree with each other and
//! with a running program.
//!
//! An integer is held as a running program holds it: in 64 bits, cut to its type's width and
//! extended by its sign, so an unsigned type narrower than 64 bits is zero-extended and a
//! `u64` keeps its top bit in the sign bit.

use crate::ast::BinaryOp;
use crate::ir::{IrTy, MathOp};
use crate::types::Ty;

/// A 64-bit operation as the machine does it: `+`, `-` and `*` wrap, a division or remainder
/// by zero has no value, a shift takes its amount modulo 64. `None` for an operation with no
/// value here. This is the optimizer's folding.
pub fn int_binop(op: BinaryOp, a: i64, b: i64, signed: bool) -> Option<i64> {
    match op {
        BinaryOp::Add => Some(a.wrapping_add(b)),
        BinaryOp::Sub => Some(a.wrapping_sub(b)),
        BinaryOp::Mul => Some(a.wrapping_mul(b)),
        BinaryOp::Div if b != 0 => {
            if signed {
                Some(a.wrapping_div(b))
            } else {
                Some(((a as u64) / (b as u64)) as i64)
            }
        }
        BinaryOp::Mod if b != 0 => {
            if signed {
                Some(a.wrapping_rem(b))
            } else {
                Some(((a as u64) % (b as u64)) as i64)
            }
        }
        BinaryOp::BitAnd => Some(a & b),
        BinaryOp::BitOr => Some(a | b),
        BinaryOp::BitXor => Some(a ^ b),
        BinaryOp::Shl => Some(a.wrapping_shl(b as u32)),
        BinaryOp::Shr => {
            if signed {
                Some(a.wrapping_shr(b as u32))
            } else {
                Some(((a as u64).wrapping_shr(b as u32)) as i64)
            }
        }
        BinaryOp::Rotl64 => Some((a as u64).rotate_left((b & 63) as u32) as i64),
        BinaryOp::Rotr64 => Some((a as u64).rotate_right((b & 63) as u32) as i64),
        BinaryOp::Rotl32 => Some((a as u32).rotate_left((b & 31) as u32) as i64),
        BinaryOp::Rotr32 => Some((a as u32).rotate_right((b & 31) as u32) as i64),
        BinaryOp::Eq => Some((a == b) as i64),
        BinaryOp::Ne => Some((a != b) as i64),
        BinaryOp::Lt => Some(if signed { a < b } else { (a as u64) < (b as u64) } as i64),
        BinaryOp::Le => Some(if signed { a <= b } else { (a as u64) <= (b as u64) } as i64),
        BinaryOp::Gt => Some(if signed { a > b } else { (a as u64) > (b as u64) } as i64),
        BinaryOp::Ge => Some(if signed { a >= b } else { (a as u64) >= (b as u64) } as i64),
        _ => None,
    }
}

/// Why an operation has no value at compile time: each is a check a `--debug` build makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArithError {
    /// The exact result does not fit the type.
    Overflow,
    /// Division or remainder by zero.
    DivByZero,
    /// A shift by an amount outside 0 to one less than the width.
    ShiftRange { amount: i64, width: u32 },
}

/// The width in bits of an integer type, and whether it is signed. `bool` and `char` are
/// unsigned bytes; a pointer is a `u64`.
pub fn int_shape(ty: &Ty) -> Option<(u32, bool)> {
    Some(match ty {
        Ty::I8 => (8, true),
        Ty::I16 => (16, true),
        Ty::I32 => (32, true),
        Ty::I64 => (64, true),
        Ty::U8 | Ty::Bool => (8, false),
        Ty::U16 => (16, false),
        Ty::U32 => (32, false),
        Ty::U64 | Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. } => (64, false),
        _ => return None,
    })
}

/// `v` held as a value of `bits` bits: cut to the width, then extended by the sign for a
/// signed type and by zeros for an unsigned one (a `u64` keeps all 64 bits).
pub fn hold(v: i64, bits: u32, signed: bool) -> i64 {
    match (bits, signed) {
        (8, true) => v as i8 as i64,
        (16, true) => v as i16 as i64,
        (32, true) => v as i32 as i64,
        (8, false) => v as u8 as i64,
        (16, false) => v as u16 as i64,
        (32, false) => v as u32 as i64,
        _ => v,
    }
}

/// The number a held value stands for.
pub fn exact(v: i64, bits: u32, signed: bool) -> i128 {
    if bits == 64 && !signed { v as u64 as i128 } else { v as i128 }
}

/// True if `v` is in the range of the integer type of `bits` bits.
pub fn fits(v: i128, bits: u32, signed: bool) -> bool {
    if signed {
        let half = 1i128 << (bits - 1);
        (-half..half).contains(&v)
    } else {
        (0..(1i128 << bits)).contains(&v)
    }
}

/// An integer operation as `--debug` runs it, on operands of the type `bits`/`signed`: an
/// exact result that does not fit is an error unless `wrapping` (`+%`, `-%`, `*%`), as are a
/// division by zero and a shift outside the width. Comparisons give 0 or 1.
pub fn checked_int_binop(op: BinaryOp, a: i64, b: i64, bits: u32, signed: bool, wrapping: bool) -> Result<i64, ArithError> {
    let (x, y) = (exact(a, bits, signed), exact(b, bits, signed));
    let checked = |r: i128| {
        if wrapping || fits(r, bits, signed) { Ok(hold(r as i64, bits, signed)) } else { Err(ArithError::Overflow) }
    };
    match op {
        BinaryOp::Add => checked(x + y),
        BinaryOp::Sub => checked(x - y),
        // Two u64s can multiply past even 128 bits.
        BinaryOp::Mul => match x.checked_mul(y) {
            Some(r) => checked(r),
            None if wrapping => Ok(hold(a.wrapping_mul(b), bits, signed)),
            None => Err(ArithError::Overflow),
        },
        BinaryOp::Div | BinaryOp::Mod if y == 0 => Err(ArithError::DivByZero),
        // Only the lowest value divided by -1 leaves the range.
        BinaryOp::Div => checked(x / y),
        BinaryOp::Mod => Ok(hold((x % y) as i64, bits, signed)),
        // `b` is read as the amount's own bits: a huge `u64` amount is out of range too.
        BinaryOp::Shl | BinaryOp::Shr if !(0..bits as i64).contains(&b) => {
            Err(ArithError::ShiftRange { amount: b, width: bits })
        }
        // Bits shifted past the top are gone, as at run time.
        BinaryOp::Shl => Ok(hold(a.wrapping_shl(b as u32), bits, signed)),
        BinaryOp::Shr => Ok(hold((x >> b) as i64, bits, signed)),
        _ => int_binop(op, a, b, signed).map(|v| hold(v, bits, signed)).ok_or(ArithError::Overflow),
    }
}

/// A floating-point operation, with an `f32` rounded to single precision at every step.
/// Comparisons give 0.0 or 1.0; `None` for an operation floats do not have.
pub fn float_binop(op: BinaryOp, a: f64, b: f64, is_f32: bool) -> Option<f64> {
    let v = match op {
        BinaryOp::Add => a + b,
        BinaryOp::Sub => a - b,
        BinaryOp::Mul => a * b,
        BinaryOp::Div => a / b,
        BinaryOp::Eq => return Some((a == b) as i64 as f64),
        BinaryOp::Ne => return Some((a != b) as i64 as f64),
        BinaryOp::Lt => return Some((a < b) as i64 as f64),
        BinaryOp::Le => return Some((a <= b) as i64 as f64),
        BinaryOp::Gt => return Some((a > b) as i64 as f64),
        BinaryOp::Ge => return Some((a >= b) as i64 as f64),
        _ => return None,
    };
    Some(round(v, is_f32))
}

/// `v` as held: an `f32` is rounded to single precision.
pub fn round(v: f64, is_f32: bool) -> f64 {
    if is_f32 { v as f32 as f64 } else { v }
}

/// An `f32` in memory as held, or `None` for a signalling NaN: made an `f64` it is a quiet one, and
/// the processor hands it on as it is.
pub fn held_f32(bits: u32) -> Option<f64> {
    let v = f32::from_bits(bits);
    (!v.is_nan() || bits & 1 << 22 != 0).then_some(v as f64)
}

/// A float converted to an integer of `bits` bits as `as` does at run time: toward zero, a
/// value outside the range becoming its nearest limit, NaN becoming 0.
pub fn float_to_int(v: f64, bits: u32, signed: bool) -> i64 {
    match (bits, signed) {
        (8, true) => v as i8 as i64,
        (16, true) => v as i16 as i64,
        (32, true) => v as i32 as i64,
        (64, true) => v as i64,
        (8, false) => v as u8 as i64,
        (16, false) => v as u16 as i64,
        (32, false) => v as u32 as i64,
        _ => v as u64 as i64,
    }
}

/// An integer of `bits` bits converted to a float as `as` does at run time.
pub fn int_to_float(v: i64, bits: u32, signed: bool, is_f32: bool) -> f64 {
    // Rounded once: through an `f64` a large number may be rounded to halfway and then the wrong way.
    let v = exact(v, bits, signed);
    if is_f32 { v as f32 as f64 } else { v as f64 }
}

/// What `op` gives of operands of type `ty`, floats as the bits of an `f64` (an `f32` as the `f64`
/// it is): the one place that says so, beside the instructions themselves. `None` for the bits of an
/// `f32` that is a NaN, which an `f64` does not hold.
pub fn math(op: MathOp, args: [u64; 3], ty: IrTy) -> Option<u64> {
    let single = ty == IrTy::F32;
    let [a, b, c] = args.map(f64::from_bits);
    let float = |v: f64| Some(round(v, single).to_bits());
    match op {
        MathOp::Sqrt if single => float((a as f32).sqrt() as f64),
        MathOp::Sqrt => float(a.sqrt()),
        MathOp::Abs => Some(a.abs().to_bits()),
        MathOp::CopySign => Some(a.copysign(b).to_bits()),
        MathOp::Min | MathOp::Max => {
            // `minsd` and `maxsd`: the second where the first is not the lesser or the greater, as
            // for a NaN or two zeros. An `f32` widened keeps its order, and its NaN its quiet bit.
            let lesser = |x: f64, y: f64| if x < y { x } else { y };
            let greater = |x: f64, y: f64| if x > y { x } else { y };
            let (s, t) = if op == MathOp::Min { (lesser(a, b), lesser(b, a)) } else { (greater(a, b), greater(b, a)) };
            if single && (s.is_nan() || t.is_nan()) {
                // The bits of an `f32` NaN joined, which an `f64` does not hold.
                return None;
            }
            let (s, t) = (s.to_bits(), t.to_bits());
            let sign = 1u64 << 63;
            Some(if op == MathOp::Min { s | t } else { (s & t) | ((s | t) & !sign) })
        }
        // Added to itself a NaN is quiet, as it comes out of any instruction that works on it.
        MathOp::Floor | MathOp::Ceil | MathOp::Trunc | MathOp::Even | MathOp::Fma if a.is_nan() => float(a + a),
        MathOp::Floor => float(a.floor()),
        MathOp::Ceil => float(a.ceil()),
        MathOp::Trunc => float(a.trunc()),
        MathOp::Even => float(a.round_ties_even()),
        MathOp::Fma if b.is_nan() => float(b + b),
        MathOp::Fma if c.is_nan() => float(c + c),
        // Nothing lost in the product, or no number at all.
        MathOp::Fma if !(a.is_finite() && b.is_finite()) => float(a * b + c),
        MathOp::Fma if single => float((a as f32).mul_add(b as f32, c as f32) as f64),
        MathOp::Fma => float(a.mul_add(b, c)),
        MathOp::Bits if single && a.is_nan() => None,
        MathOp::Bits if single => Some((a as f32).to_bits() as u64),
        MathOp::Bits => Some(args[0]),
        MathOp::FromBits if single => {
            let v = f32::from_bits(args[0] as u32);
            (!v.is_nan()).then(|| (v as f64).to_bits())
        }
        MathOp::FromBits => Some(args[0]),
        MathOp::Popcnt => Some(args[0].count_ones() as u64),
        MathOp::Ctz => Some(args[0].trailing_zeros() as u64),
        MathOp::Clz => Some(args[0].leading_zeros() as u64),
        MathOp::MulHigh => Some(((args[0] as u128 * args[1] as u128) >> 64) as u64),
        MathOp::MulHighSigned => Some(((args[0] as i64 as i128 * args[1] as i64 as i128) >> 64) as u64),
        // Only asked where the quotient is one word.
        MathOp::DivWide if args[0] >= args[2] => None,
        MathOp::DivWide => Some((((args[0] as u128) << 64 | args[1] as u128) / args[2] as u128) as u64),
        MathOp::Swap => Some(args[0].swap_bytes()),
        MathOp::Bools => Some((0..8).fold(0, |all, i| all | (args[0] >> i & 1) << (8 * i))),
        MathOp::Mask => Some((0..8).fold(0, |all, i| all | (args[0] >> (8 * i) & 1) << i)),
        MathOp::Join | MathOp::Spread(..) | MathOp::Widen | MathOp::Negate | MathOp::Item(_) | MathOp::Put(_) | MathOp::Half(_) => None,
        MathOp::Whole | MathOp::Pick(_) | MathOp::Sides(_) | MathOp::Word | MathOp::Holds(_) | MathOp::Extend | MathOp::Narrow | MathOp::Aes { .. } | MathOp::AesKey | MathOp::NoCarry(_) | MathOp::High | MathOp::HighRound | MathOp::Near(_) | MathOp::Average | MathOp::Pairs | MathOp::Apart | MathOp::Weave(_) | MathOp::Single | MathOp::Pack | MathOp::Past(_) | MathOp::Where(_) | MathOp::Keep(_) | MathOp::LowHalves(_) | MathOp::Flip | MathOp::Turned | MathOp::Up | MathOp::Down | MathOp::UpBy(_) | MathOp::DownBy(_) => None,
        MathOp::AndNot => Some(!args[0] & args[1]),
        MathOp::AddOver => Some((args[0] as i64).checked_add(args[1] as i64).is_none() as u64),
        MathOp::SubOver => Some((args[0] as i64).checked_sub(args[1] as i64).is_none() as u64),
        MathOp::MulOver => Some((args[0] as i64).checked_mul(args[1] as i64).is_none() as u64),
        MathOp::MulOverUnsigned => Some(args[0].checked_mul(args[1]).is_none() as u64),
        MathOp::Sum => Some(args[0].wrapping_add(args[1])),
        MathOp::Low => Some(args[0].wrapping_mul(args[1])),
        MathOp::Carry => Some(args[0].wrapping_add((args[1] < args[2]) as u64)),
        MathOp::Borrow => Some(args[0].wrapping_sub((args[1] < args[2]) as u64)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_is_by_the_type() {
        assert_eq!(checked_int_binop(BinaryOp::Add, 200, 55, 8, false, false), Ok(255));
        assert_eq!(checked_int_binop(BinaryOp::Add, 200, 56, 8, false, false), Err(ArithError::Overflow));
        assert_eq!(checked_int_binop(BinaryOp::Add, 200, 56, 8, false, true), Ok(0));
        assert_eq!(checked_int_binop(BinaryOp::Mul, -1, i64::MIN, 64, true, false), Err(ArithError::Overflow));
        assert_eq!(checked_int_binop(BinaryOp::Mul, -1, -1, 64, false, false), Err(ArithError::Overflow));
        assert_eq!(checked_int_binop(BinaryOp::Mul, -1, -1, 64, false, true), Ok(1));
        assert_eq!(checked_int_binop(BinaryOp::Div, i64::MIN, -1, 64, true, false), Err(ArithError::Overflow));
        // A u64 with its top bit set is a large number, not a negative one.
        assert_eq!(checked_int_binop(BinaryOp::Sub, -1, 1, 64, false, false), Ok(-2));
        assert_eq!(checked_int_binop(BinaryOp::Div, -2, 2, 64, false, false), Ok(i64::MAX));
        assert_eq!(checked_int_binop(BinaryOp::Shl, 1, 64, 64, true, false), Err(ArithError::ShiftRange { amount: 64, width: 64 }));
        assert_eq!(checked_int_binop(BinaryOp::Shl, 0x81, 1, 8, false, false), Ok(2));
        assert_eq!(checked_int_binop(BinaryOp::Shr, -16, 2, 32, true, false), Ok(-4));
        assert_eq!(checked_int_binop(BinaryOp::Mod, 7, 0, 32, true, false), Err(ArithError::DivByZero));
    }

    #[test]
    fn conversions_match_the_machine() {
        assert_eq!(float_to_int(f64::NAN, 32, true), 0);
        assert_eq!(float_to_int(1e20, 32, true), i32::MAX as i64);
        assert_eq!(float_to_int(-3.9, 64, true), -3);
        assert_eq!(int_to_float(-1, 64, false, false), u64::MAX as f64);
        assert_eq!(round(0.1, true), 0.1f32 as f64);
    }
}
