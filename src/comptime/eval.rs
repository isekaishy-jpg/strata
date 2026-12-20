//! Evaluation of typed expressions where a constant is required.

use super::arith::{self, ArithError};
use super::value::Value;
use crate::ast::{BinaryOp, UnaryOp};
use crate::typed_ast::{TypedExpr, TypedExprKind, TypedPattern};
use crate::types::{GlobalId, Ty, TypeTable};
use std::collections::HashMap;

/// Why an expression has no value when compiling.
#[derive(Debug, Clone, PartialEq)]
pub enum EvalError {
    /// It does something compile time does not do; the text says what, to finish
    /// "... is not known when compiling: it uses ...".
    NotConstant(String),
    /// It reads module-level `var` or a `let` whose value is not known.
    NotConstantGlobal(GlobalId),
    /// A check a `--debug` build makes failed; the text says which.
    Fault(String),
    /// Running a function at compile time stopped: the calls in progress, outermost first, as
    /// "name (line n)", and why.
    InCall { chain: Vec<String>, reason: Box<EvalError> },
}

/// Runs an expression in the compile-time interpreter.
pub type Runner<'a> = &'a dyn Fn(&TypedExpr) -> Result<Value, EvalError>;

/// Works out constants. `constants` holds the value of every module-level `let` worked out so
/// far; a `var` has none, since it may change before it is read.
pub struct Evaluator<'a> {
    pub types: &'a TypeTable,
    pub constants: &'a HashMap<GlobalId, Value>,
    /// Runs an expression this evaluator does not work out itself, such as a call, in the
    /// compile-time interpreter (`interp.rs`); `None` where nothing may be run.
    pub calls: Option<Runner<'a>>,
}

/// The message for an operation whose exact result `exact` (`None` if past 128 bits) does
/// not fit type `ty`, written `name`, as the type checker words it.
fn overflow_message(written: &str, exact: Option<i128>, ty: &Ty, name: &str, wrapping: &str) -> String {
    let (bits, signed) = arith::int_shape(ty).unwrap_or((64, true));
    let (min, max) = if signed { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) } else { (0, (1i128 << bits) - 1) };
    let is = exact.map_or(String::new(), |x| format!(" is {x}, which"));
    format!("`{written}`{is} does not fit in `{name}` ({min} to {max}); write `{wrapping}` if it is meant to wrap")
}

fn not_constant<T>(what: &str) -> Result<T, EvalError> {
    Err(EvalError::NotConstant(what.to_string()))
}

impl Evaluator<'_> {
    /// The value of `e`. One this evaluator does not work out itself is run, when running is
    /// allowed; one that reads a `var` or fails a check is not, since running it would end
    /// the same way.
    pub fn eval(&self, e: &TypedExpr) -> Result<Value, EvalError> {
        match (self.eval_inner(e), self.calls) {
            (Err(EvalError::NotConstant(_)), Some(run)) => run(e),
            (result, _) => result,
        }
    }

    fn eval_inner(&self, e: &TypedExpr) -> Result<Value, EvalError> {
        use TypedExprKind as K;
        match &e.kind {
            // A constant's bit fields are rewritten into shifts before it is worked out; one
            // met while checking is a read like any field's.
            K::BitField { .. } => not_constant("a read through a pointer"),
            K::Int(v) if e.ty.is_float() => Ok(Value::Float(arith::round(*v as f64, e.ty == Ty::F32))),
            K::Int(v) => Ok(Value::Int(self.hold(*v, &e.ty))),
            K::Float(f) => Ok(Value::Float(arith::round(*f, e.ty == Ty::F32))),
            K::Bool(b) => Ok(Value::Int(*b as i64)),
            K::Char(c) => Ok(Value::Int(*c as i64)),
            K::Null if e.ty.is_optional_pointer() || matches!(e.ty, Ty::Ptr(_) | Ty::Row(_)) => Ok(Value::Int(0)),
            // A `?T` that is not a pointer is a record of the value and its flag: the
            // interpreter builds it.
            K::Null | K::OptWrap(_) | K::OptHas(_) | K::OptValue(_) => not_constant("an optional value"),
            K::Str(s) => Ok(Value::Str(s.clone())),
            // A description is the program's read-only data: its address exists only there.
            K::TypeInfo(_) => not_constant("a type's description (`type_info`)"),
            K::Global(gid) => self.constants.get(gid).cloned().ok_or(EvalError::NotConstantGlobal(*gid)),
            K::Local(_) => not_constant("a local variable"),
            K::Unary { op, expr } => self.unary(*op, expr, &e.ty),
            K::Binary { op, wrapping, left, right, .. } => self.binary(*op, *wrapping, left, right),
            K::Cast { expr, target_ty } => self.cast(expr, target_ty),
            K::Field { base, offset, is_ptr_auto_deref: false } => self.with_value(base, |v| match v {
                Value::Bytes(bytes) => Value::read_from(&e.ty, self.types, bytes.get(*offset..).unwrap_or(&[]))
                    .ok_or_else(|| EvalError::NotConstant("a field that holds an address".into())),
                _ => not_constant("a value with no fields"),
            }),
            K::Index { base, index } => self.index(base, index, &e.ty),
            K::SliceLen(base) => self.with_value(base, |v| match v {
                // A string's bytes are kept one to a character, as the lexer read them.
                Value::Str(s) => Ok(Value::Int(s.chars().count() as i64)),
                _ => not_constant("the length of a slice"),
            }),
            K::StructLit { fields, .. } => {
                let mut out = vec![0u8; self.types.size_of(&e.ty)];
                for (offset, value) in fields {
                    self.store(value, &mut out, *offset)?;
                }
                Ok(Value::Bytes(out))
            }
            K::ArrayLit(items) => {
                let mut out = vec![0u8; self.types.size_of(&e.ty)];
                let mut offset = 0;
                for item in items {
                    self.store(item, &mut out, offset)?;
                    offset += self.types.size_of(&item.ty);
                }
                Ok(Value::Bytes(out))
            }
            K::ArrayRepeat { val, len } => {
                let mut out = vec![0u8; self.types.size_of(&e.ty)];
                let v = self.eval_inner(val)?;
                let stride = self.types.size_of(&val.ty);
                if *len > 0 && !v.write_to(&val.ty, self.types, &mut out) {
                    return not_constant("a string inside an array");
                }
                // The first element is written; the rest are copies of what is written so far,
                // doubling each time, so a large array costs a few block copies.
                let total = stride * len;
                let mut done = stride.min(total);
                while done < total {
                    let n = done.min(total - done);
                    out.copy_within(0..n, done);
                    done += n;
                }
                Ok(Value::Bytes(out))
            }
            K::UnionLit { tag, payloads, .. } => {
                let mut out = vec![0u8; self.types.size_of(&e.ty)];
                let tag_size = self.types.tag_size(&e.ty);
                out[..tag_size].copy_from_slice(&tag.to_le_bytes()[..tag_size]);
                for (offset, value) in payloads {
                    self.store(value, &mut out, *offset)?;
                }
                Ok(Value::Bytes(out))
            }
            K::IfExpr { cond, then_expr, else_expr } => {
                if self.int(cond)? != 0 {
                    self.eval_inner(then_expr)
                } else {
                    self.eval_inner(else_expr)
                }
            }
            K::MatchExpr { scrutinee, arms } => {
                let v = self.eval_inner(scrutinee)?;
                for arm in arms {
                    if !self.matches(&arm.pattern, &v, &scrutinee.ty)? {
                        continue;
                    }
                    if matches!(arm.pattern, TypedPattern::Variant { .. }) && !arm.pattern.bound_names().is_empty() {
                        return not_constant("a match arm that binds a payload");
                    }
                    if let Some(g) = &arm.guard
                        && self.int(g)? == 0
                    {
                        continue;
                    }
                    return self.eval_inner(&arm.body);
                }
                Err(EvalError::Fault("no match arm covers the value".into()))
            }
            K::Block { body, value } if body.stmts.is_empty() => self.eval_inner(value),
            K::Block { .. } => not_constant("statements"),
            K::Call { .. } | K::CallExtern { .. } | K::CallIndirect { .. } | K::InterfaceCall { .. } => {
                not_constant("a function call, which compile time does not run yet")
            }
            K::Field { .. } | K::Deref(_) => not_constant("a read through a pointer"),
            K::AddrOf(_) | K::FnRef(_) | K::ExternRef(_) => not_constant("an address"),
            K::SlicePtr(_) | K::SliceExpr { .. } => not_constant("a slice"),
            K::MakeInterface { .. } => not_constant("an interface value"),
            K::Ok(_) | K::Err(_) | K::Try(_) | K::Catch { .. } => not_constant("an error union"),
            K::Bits { .. } => not_constant("a `std.bits` call"),
            K::Intrinsic { .. } => not_constant("an intrinsic with effects"),
        }
    }

    /// The value of `e`, which must be an integer, `bool` or the like.
    pub fn int(&self, e: &TypedExpr) -> Result<i64, EvalError> {
        match self.eval_inner(e)? {
            Value::Int(v) => Ok(v),
            _ => not_constant("a value that is not an integer"),
        }
    }

    /// The number integer expression `e` stands for, if it is known when compiling and
    /// working it out does not fail; `None` otherwise. For the checks the type checker makes
    /// on numbers it can see.
    pub fn try_int(&self, e: &TypedExpr) -> Option<i128> {
        let (bits, signed) = arith::int_shape(&e.ty)?;
        if !e.ty.is_int() {
            return None;
        }
        self.int(e).ok().map(|v| arith::exact(v, bits, signed))
    }

    fn hold(&self, v: i64, ty: &Ty) -> i64 {
        match arith::int_shape(ty) {
            Some((bits, signed)) => arith::hold(v, bits, signed),
            None => v,
        }
    }

    /// Call `f` with the value of `e`. A named constant is read where it is kept, not
    /// copied: a large table read an element at a time would otherwise be copied whole for
    /// each element (BUGS 179).
    fn with_value<R>(&self, e: &TypedExpr, f: impl FnOnce(&Value) -> Result<R, EvalError>) -> Result<R, EvalError> {
        if let TypedExprKind::Global(gid) = &e.kind {
            return match self.constants.get(gid) {
                Some(v) => f(v),
                None => Err(EvalError::NotConstantGlobal(*gid)),
            };
        }
        f(&self.eval_inner(e)?)
    }

    /// Work out `value` and store it in `out` at `offset`.
    fn store(&self, value: &TypedExpr, out: &mut [u8], offset: usize) -> Result<(), EvalError> {
        let v = self.eval_inner(value)?;
        if v.write_to(&value.ty, self.types, out.get_mut(offset..).unwrap_or(&mut [])) {
            Ok(())
        } else {
            not_constant("a string inside a record or array")
        }
    }

    fn unary(&self, op: UnaryOp, inner: &TypedExpr, ty: &Ty) -> Result<Value, EvalError> {
        let v = self.eval_inner(inner)?;
        match (op, v) {
            (UnaryOp::Neg, Value::Float(f)) => Ok(Value::Float(arith::round(-f, *ty == Ty::F32))),
            (UnaryOp::Neg, Value::Int(x)) => {
                let (bits, signed) = arith::int_shape(ty).unwrap_or((64, true));
                match arith::checked_int_binop(BinaryOp::Sub, 0, x, bits, signed, false) {
                    Ok(r) => Ok(Value::Int(r)),
                    Err(_) => {
                        let x = arith::exact(x, bits, signed);
                        Err(EvalError::Fault(overflow_message(&format!("-({x})"), Some(-x), ty, &self.types.display_ty(ty), "0 -% x")))
                    }
                }
            }
            (UnaryOp::BitNot, Value::Int(x)) => Ok(Value::Int(self.hold(!x, ty))),
            (UnaryOp::Not, Value::Int(x)) => Ok(Value::Int((x == 0) as i64)),
            _ => not_constant("an operation compile time does not work out"),
        }
    }

    fn binary(&self, op: BinaryOp, wrapping: bool, left: &TypedExpr, right: &TypedExpr) -> Result<Value, EvalError> {
        // `&&` and `||` read their right side only when it decides the result.
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let l = self.int(left)? != 0;
            if l == (op == BinaryOp::Or) {
                return Ok(Value::Int(l as i64));
            }
            return Ok(Value::Int((self.int(right)? != 0) as i64));
        }
        match (self.eval_inner(left)?, self.eval_inner(right)?) {
            (Value::Float(a), Value::Float(b)) => {
                let is_f32 = left.ty == Ty::F32;
                let v = arith::float_binop(op, a, b, is_f32)
                    .ok_or_else(|| EvalError::NotConstant("an operation floats do not have".into()))?;
                // A comparison gives a `bool`.
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge) {
                    Ok(Value::Int(v as i64))
                } else {
                    Ok(Value::Float(v))
                }
            }
            (Value::Int(a), Value::Int(b)) => {
                if left.ty.is_ptr() && matches!(op, BinaryOp::Add | BinaryOp::Sub) {
                    return not_constant("arithmetic on an address");
                }
                let (bits, signed) = arith::int_shape(&left.ty).unwrap_or((64, true));
                arith::checked_int_binop(op, a, b, bits, signed, wrapping).map(Value::Int).map_err(|e| {
                    let ty = self.types.display_ty(&left.ty);
                    EvalError::Fault(match e {
                        ArithError::Overflow => {
                            let (x, y) = (arith::exact(a, bits, signed), arith::exact(b, bits, signed));
                            let sym = crate::sema::binary_op_symbol(op);
                            let r = match op {
                                BinaryOp::Add => x.checked_add(y),
                                BinaryOp::Sub => x.checked_sub(y),
                                BinaryOp::Mul => x.checked_mul(y),
                                _ => x.checked_div(y),
                            };
                            overflow_message(&format!("{x} {sym} {y}"), r, &left.ty, &ty, &format!("{sym}%"))
                        }
                        ArithError::DivByZero => {
                            let what = if op == BinaryOp::Div { "division" } else { "remainder" };
                            format!("{what} by zero")
                        }
                        // The amount has a type of its own.
                        ArithError::ShiftRange { width, .. } => {
                            let (rb, rs) = arith::int_shape(&right.ty).unwrap_or((64, true));
                            format!(
                                "shift amount {} is out of range for `{ty}`, which takes 0 to {}",
                                arith::exact(b, rb, rs),
                                width - 1
                            )
                        }
                    })
                })
            }
            _ => not_constant("an operation compile time does not work out"),
        }
    }

    fn cast(&self, inner: &TypedExpr, to: &Ty) -> Result<Value, EvalError> {
        let v = self.eval_inner(inner)?;
        let from = &inner.ty;
        match v {
            // A choice cast to an integer gives its tag.
            Value::Bytes(b) if matches!(from, Ty::Union(_)) && to.is_int() => {
                let size = self.types.tag_size(from);
                let mut t = [0u8; 8];
                t[..size].copy_from_slice(&b[..size]);
                Ok(Value::Int(self.hold(i64::from_le_bytes(t), to)))
            }
            // An array of numbers: each as the number would be.
            Value::Bytes(b) if let (Ty::Array { elem: from, .. }, Ty::Array { elem: to, .. }) = (from.base(), to.base())
                && from != to =>
            {
                let mut out = Vec::new();
                for n in b.chunks(self.types.size_of(from)) {
                    let n = Value::read_from(from, self.types, n).ok_or_else(|| EvalError::NotConstant("an element that holds an address".into()))?;
                    let mut one = vec![0u8; self.types.size_of(to)];
                    if !self.cast_number(n, from, to).write_to(to, self.types, &mut one) {
                        return not_constant("an element that is no number");
                    }
                    out.extend(one);
                }
                Ok(Value::Bytes(out))
            }
            other => Ok(self.cast_number(other, from, to)),
        }
    }

    fn cast_number(&self, v: Value, from: &Ty, to: &Ty) -> Value {
        match v {
            Value::Int(x) if to.is_float() => {
                let (bits, signed) = arith::int_shape(from).unwrap_or((64, true));
                Value::Float(arith::int_to_float(x, bits, signed, *to == Ty::F32))
            }
            Value::Float(f) if to.is_int() => {
                let (bits, signed) = arith::int_shape(to).unwrap_or((64, true));
                Value::Int(arith::float_to_int(f, bits, signed))
            }
            Value::Float(f) if to.is_float() => Value::Float(arith::round(f, *to == Ty::F32)),
            Value::Int(x) => Value::Int(self.hold(x, to)),
            other => other,
        }
    }

    fn index(&self, base: &TypedExpr, index: &TypedExpr, elem_ty: &Ty) -> Result<Value, EvalError> {
        let i = self.int(index)?;
        let (bits, signed) = arith::int_shape(&index.ty).unwrap_or((64, true));
        let i = arith::exact(i, bits, signed);
        self.with_value(base, |v| match (&base.ty, v) {
            (Ty::Array { len, .. }, Value::Bytes(b)) => {
                if i < 0 || i >= *len as i128 {
                    return Err(EvalError::Fault(format!("index {i} is out of bounds for an array of {len} elements")));
                }
                let size = self.types.size_of(elem_ty);
                Value::read_from(elem_ty, self.types, &b[i as usize * size..])
                    .ok_or_else(|| EvalError::NotConstant("an element that holds an address".into()))
            }
            (_, Value::Str(s)) => match usize::try_from(i).ok().and_then(|i| s.chars().nth(i)) {
                Some(c) => Ok(Value::Int(c as u8 as i64)),
                None => Err(EvalError::Fault(format!("index {i} is out of bounds for a string of {} bytes", s.chars().count()))),
            },
            _ => not_constant("indexing a slice"),
        })
    }

    /// True if `pattern` matches value `v` of type `ty`.
    fn matches(&self, pattern: &TypedPattern, v: &Value, ty: &Ty) -> Result<bool, EvalError> {
        Ok(match (pattern, v) {
            (TypedPattern::Wildcard, _) => true,
            (TypedPattern::Int(n), Value::Int(x)) => *x == self.hold(*n, ty),
            (TypedPattern::Bool(b), Value::Int(x)) => (*x != 0) == *b,
            (TypedPattern::Range { start, end, unsigned }, Value::Int(x)) => {
                if *unsigned {
                    (*start as u64..=*end as u64).contains(&(*x as u64))
                } else {
                    (*start..=*end).contains(x)
                }
            }
            (TypedPattern::Variant { nested, .. }, Value::Bytes(_)) if nested.iter().any(|n| !n.3.is_wildcard()) => {
                return not_constant("a pattern inside a variant's values");
            }
            (TypedPattern::Variant { tag, .. }, Value::Bytes(b)) => {
                let size = self.types.tag_size(ty);
                let mut t = [0u8; 8];
                t[..size].copy_from_slice(&b[..size]);
                let mut v = i64::from_le_bytes(t);
                // A signed tag narrower than 8 bytes spreads its sign.
                if self.types.tag_signed(ty) && size < 8 {
                    let shift = 64 - 8 * size as u32;
                    v = (v << shift) >> shift;
                }
                v == *tag
            }
            (TypedPattern::Or(alts), _) => {
                for alt in alts {
                    if self.matches(alt, v, ty)? {
                        return Ok(true);
                    }
                }
                false
            }
            _ => return not_constant("a pattern compile time does not match"),
        })
    }
}
