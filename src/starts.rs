//! What a record holds before anything is said: each field's default, or zeros. `std.reflect` starts a record
//! from it, and `std.json` with that, in a built program and at compile time alike.
//!
//! A default of literals and names is written straight away. Any other is run, by the compile-time interpreter,
//! which the one who asks has at hand. One that cannot be known when compiling, such as one that reads a `var`,
//! counts as none.

use crate::comptime::Evaluator;
use crate::comptime::eval::EvalError;
use crate::comptime::fixed::Init;
use crate::ir::{ProgramView, is_zero_value};
use crate::typed_ast::{TypedExpr, TypedExprKind as K};
use crate::types::{FnId, StructId, Ty};

/// The bytes a record starts as, then one for each field, 1 where it has a default; and the words among them that are
/// a text's or a function's address, which are zero here.
#[derive(Default)]
pub(crate) struct Start {
    pub bytes: Vec<u8>,
    pub strs: Vec<(usize, String)>,
    pub fns: Vec<(usize, FnId)>,
}

/// What the record `id` starts as; `None` where no field of it has a default. `run` works out a default that takes
/// running, and gives `None` of one it cannot.
pub(crate) fn of(prog: ProgramView, id: StructId, run: &mut dyn FnMut(&TypedExpr) -> Option<Init>) -> Option<Start> {
    let s = &prog.types.structs[id];
    let mut all = Start { bytes: vec![0; s.size + s.fields.len()], ..Start::default() };
    let mut any = false;
    for (k, f) in s.fields.iter().enumerate() {
        let Some(e) = prog.defaults.get(&(id, f.name.clone())) else { continue };
        let blank = || Start { bytes: vec![0; prog.types.size_of(&f.ty)], ..Start::default() };
        let mut own = blank();
        if !own.write(prog, e, 0) {
            own = blank();
            if !run(e).is_some_and(|init| own.put(&init, 0)) {
                continue;
            }
        }
        if let Some((off, w)) = f.bits {
            // Several lie in one word.
            let n = own.bytes.len();
            own.bytes.resize(8, 0);
            let v = u64::from_le_bytes(own.bytes.try_into().expect("8 bytes")) & (u64::MAX >> (64 - u32::from(w)));
            for (b, x) in (v << off).to_le_bytes().iter().take(n).enumerate() {
                all.bytes[f.offset + b] |= x;
            }
        } else {
            all.bytes[f.offset..f.offset + own.bytes.len()].copy_from_slice(&own.bytes);
            all.strs.extend(own.strs.into_iter().map(|(at, s)| (f.offset + at, s)));
            all.fns.extend(own.fns.into_iter().map(|(at, id)| (f.offset + at, id)));
        }
        all.bytes[s.size + k] = 1;
        any = true;
    }
    any.then_some(all)
}

impl Start {
    /// Write what `e` gives at `at`, if it is known without running anything; `false` otherwise.
    fn write(&mut self, prog: ProgramView, e: &TypedExpr, at: usize) -> bool {
        let types = prog.types;
        match &e.kind {
            K::Null => true,
            K::OptWrap(inner) => {
                if !e.ty.is_optional_pointer() {
                    self.bytes[at + types.opt_flag_offset(&e.ty)] = 1;
                }
                self.write(prog, inner, at)
            }
            K::Str(s) => {
                self.text(at, s);
                true
            }
            // A slice of nothing: `[]`.
            K::SliceExpr { end: Some(end), .. } if matches!(end.kind, K::Int(0)) => {
                let to = match e.ty.base() { Ty::Slice(t) => types.align_of(t) as i64, _ => 8 };
                self.bytes[at..at + 8].copy_from_slice(&to.to_le_bytes());
                true
            }
            K::FnRef(f) => {
                self.fns.push((at, *f));
                true
            }
            K::StructLit { fields, .. } => fields.iter().all(|(o, v)| self.write(prog, v, at + o)),
            K::ArrayLit(items) => items.iter().enumerate().all(|(i, v)| self.write(prog, v, at + i * types.size_of(&v.ty))),
            K::ArrayRepeat { val, len } => is_zero_value(val) || (0..*len).all(|i| self.write(prog, val, at + i * types.size_of(&val.ty))),
            K::UnionLit { tag, payloads, .. } => {
                let n = types.tag_size(&e.ty);
                self.bytes[at..at + n].copy_from_slice(&tag.to_le_bytes()[..n]);
                payloads.iter().all(|(o, v)| self.write(prog, v, at + o))
            }
            K::Global(gid) => {
                let g = &prog.globals[*gid];
                !g.mutable && g.pending.is_none() && self.put_sized(&g.init, at, types.size_of(&e.ty))
            }
            _ => {
                let unknown = |gid| Err(EvalError::NotConstantGlobal(gid));
                let ev = Evaluator { types, fixed: &unknown, calls: None };
                ev.eval(e).is_ok_and(|v| v.write_to(&e.ty, types, &mut self.bytes[at..]))
            }
        }
    }

    /// Write a whole value worked out already.
    fn put(&mut self, init: &Init, at: usize) -> bool {
        self.put_sized(init, at, self.bytes.len() - at)
    }

    /// Write a value of `n` bytes worked out already; `false` where there is none.
    fn put_sized(&mut self, init: &Init, at: usize, n: usize) -> bool {
        self.strs.extend(init.strs.iter().map(|(o, s)| (at + o, s.clone())));
        self.fns.extend(init.fns.iter().map(|(o, f)| (at + o, *f)));
        let to = &mut self.bytes[at..at + n];
        if let Some(b) = &init.bytes {
            to.copy_from_slice(&b[..n]);
        } else if let Some(v) = init.int {
            to.copy_from_slice(&v.to_le_bytes()[..n]);
        } else if let Some(v) = init.float {
            if n == 4 { to.copy_from_slice(&(v as f32).to_le_bytes()) } else { to.copy_from_slice(&v.to_le_bytes()) }
        } else if let Some(s) = &init.text {
            self.text(at, s);
        } else {
            return false;
        }
        true
    }

    /// A `str` at `at`: its length, and where its address goes.
    fn text(&mut self, at: usize, s: &str) {
        self.strs.push((at, s.to_string()));
        self.bytes[at + 8..at + 16].copy_from_slice(&(s.chars().count() as i64).to_le_bytes());
    }
}
