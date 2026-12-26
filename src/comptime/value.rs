//! Constant values, and the bytes a constant is stored as.

use super::arith;
use crate::types::{Ty, TypeTable};

/// A value worked out when compiling.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// An integer, `bool`, `char`, tag or null pointer, held as a running program holds it
    /// (`arith::hold`).
    Int(i64),
    /// A float; an `f32` is held rounded to single precision.
    Float(f64),
    /// A string, stored as its bytes and a slice of them.
    Str(String),
    /// A record, array or tagged union, in its memory layout.
    Bytes(Vec<u8>),
}

impl Value {
    /// Write the value as one of type `ty` is laid out in memory, at the start of `dst`.
    /// `false` for a value that cannot be stored inside a record or array (a string, which
    /// would need an address).
    pub fn write_to(&self, ty: &Ty, types: &TypeTable, dst: &mut [u8]) -> bool {
        let size = types.size_of(ty);
        let Some(dst) = dst.get_mut(..size) else { return false };
        match self {
            Value::Int(v) => match v.to_le_bytes().get(..size) {
                Some(b) => dst.copy_from_slice(b),
                None => return false,
            },
            Value::Float(f) if *ty == Ty::F32 => dst.copy_from_slice(&(*f as f32).to_le_bytes()),
            Value::Float(f) => dst.copy_from_slice(&f.to_le_bytes()),
            Value::Bytes(b) if b.len() == size => dst.copy_from_slice(b),
            Value::Bytes(_) | Value::Str(_) => return false,
        }
        true
    }

    /// The value of type `ty` stored at the start of `src`. `None` for one a constant cannot
    /// read back, such as a slice, or an `f32` that is a signalling NaN.
    pub fn read_from(ty: &Ty, types: &TypeTable, src: &[u8]) -> Option<Value> {
        let size = types.size_of(ty);
        let src = src.get(..size)?;
        if ty.is_float() {
            return Some(Value::Float(if *ty == Ty::F32 {
                arith::held_f32(u32::from_le_bytes(src.try_into().ok()?))?
            } else {
                f64::from_le_bytes(src.try_into().ok()?)
            }));
        }
        if let Some((bits, signed)) = arith::int_shape(ty) {
            let mut b = [0u8; 8];
            b[..size].copy_from_slice(src);
            return Some(Value::Int(arith::hold(i64::from_le_bytes(b), bits, signed)));
        }
        match ty {
            Ty::Struct(_) | Ty::Union(_) | Ty::Array { .. } => Some(Value::Bytes(src.to_vec())),
            _ => None,
        }
    }
}
