//! What rails knows of a program before it runs: its checked program, with a check put in front of
//! each read the IR could not tell apart (REFERENCE.md §12, "Speed: two engines").
//!
//! In the IR a `bool` is any byte, a choice's tag any number, and a pointer any address: the facts
//! that make a value wrong live in the types, which lowering leaves behind. So rails works from the
//! checked program, where every expression has its type, and wraps each of these in a call to a
//! function of its own:
//!
//! - a `bool` read from memory: its byte must be 0 or 1;
//! - a choice read from memory: its tag must name one of its variants;
//! - with `--strict`, an integer made a pointer with `as`.
//!
//! A pointer may reach any address: x86-64 reads and writes at any address, and `std` relies on
//! it (`mem.copy_bytes` moves eight bytes at a time through a `*u64` wherever the bytes are).
//! Alignment is checked where the language asks for it: an integer made a pointer, which the
//! compiler's own `--debug` check covers, and an atomic access, which the engine checks.
//!
//! The calls are foreign calls to a library named [`LIBRARY`], which no program can name, so the
//! compiler lowers them like any other and the engine recognises them (`machine.rs`). Each carries
//! the number of a [`Site`], which says what is checked. Nothing in the compiler knows of them: if
//! the language gains a way to read memory, rails has to learn it here.
//!
//! `debug_build()` is `false` in the program, in its constants too (`BuildRequest::denies_debug`): a
//! `--debug` program's `std` checks its own heap with headers, fill patterns and a quarantine, which
//! would hide each block's real life from rails, which checks it exactly. The compiler's own checks (overflow, bounds, null) stay, as the program
//! is lowered with them.

use strata::ast::CallConv;
use strata::typed_ast::{ExternFnSig, NOWHERE, TypedBlock, TypedExpr, TypedExprKind as K, TypedLoopKind, TypedProgram, TypedStmt};
use strata::types::{ExternId, Ty, TypeTable};

/// The library the checks are calls into.
pub const LIBRARY: &str = "<strata-rails>";

/// What one check looks at.
#[derive(Debug, Clone)]
pub enum Site {
    /// A `bool`'s byte.
    Bool,
    /// A choice's tag: where it is in the value is offset 0, its size, whether it is signed, the
    /// tags its variants have, and the choice's name.
    Tag { bytes: usize, signed: bool, tags: Vec<i64>, name: String },
    /// An integer made a pointer (`--strict`).
    IntToPtr { to: String },
}

/// The checks put into a program, by number, and the foreign functions they call.
#[derive(Debug, Default)]
pub struct Sites {
    pub sites: Vec<Site>,
    pub check_bool: ExternId,
    pub check_tag: ExternId,
    pub int_to_ptr: ExternId,
    /// Of each foreign function's parameters, by its number, which are records given by value: their
    /// padding may go along unwritten.
    pub records: Vec<Vec<bool>>,
}

struct Rewriter<'a> {
    types: &'a TypeTable,
    sites: Sites,
    strict: bool,
    temps: usize,
}

/// Put rails' checks into `program`. `strict` checks each integer made a pointer too.
pub fn rewrite(program: &mut TypedProgram, strict: bool) -> Sites {
    let mut add = |name: &str, params: Vec<Ty>, ret: Ty| {
        let id = program.externs.len();
        program.externs.push(ExternFnSig {
            id,
            dll: LIBRARY.to_string(),
            name: name.to_string(),
            params,
            variadic: false,
            ret,
            conv: CallConv::C,
            data: false,
            own: None,
        });
        id
    };
    let ptr = Ty::Ptr(Box::new(Ty::U8));
    let sites = Sites {
        sites: Vec::new(),
        check_bool: add("check_bool", vec![Ty::Bool, Ty::I64], Ty::Bool),
        check_tag: add("check_tag", vec![ptr.clone(), Ty::I64], Ty::Void),
        int_to_ptr: add("int_to_ptr", vec![ptr.clone(), Ty::I64], ptr),
        records: Vec::new(),
    };
    let sites = Sites { records: program.externs.iter().map(|e| e.params.iter().map(Ty::is_aggregate).collect()).collect(), ..sites };
    let types = program.types.clone();
    let mut r = Rewriter { types: &types, sites, strict, temps: 0 };
    for f in &mut program.functions {
        // A function the compiler made to hand another to foreign code is as the compiler made it.
        if f.conv.is_foreign() && f.file.is_empty() {
            continue;
        }
        r.block(&mut f.body);
    }
    r.sites
}

fn int(v: i64) -> TypedExpr {
    TypedExpr { ty: Ty::I64, kind: K::Int(v), at: NOWHERE }
}

/// The type a pointer points at, for a `*T` or `?*T`.
fn pointee(ty: &Ty) -> Option<&Ty> {
    match ty.base() {
        Ty::Ptr(t) => Some(t),
        Ty::Optional(o) => match o.base() {
            Ty::Ptr(t) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

impl Rewriter<'_> {
    fn site(&mut self, site: Site) -> i64 {
        self.sites.sites.push(site);
        (self.sites.sites.len() - 1) as i64
    }

    fn call(&self, extern_id: ExternId, args: Vec<TypedExpr>, ty: Ty) -> TypedExpr {
        TypedExpr { ty, kind: K::CallExtern { extern_id, args }, at: NOWHERE }
    }

    fn block(&mut self, b: &mut TypedBlock) {
        for s in &mut b.stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &mut TypedStmt) {
        match s {
            TypedStmt::Let { init, .. } => self.value(init),
            TypedStmt::LetPattern { pattern, init, .. } => {
                self.matched(init, pattern.points_in());
                pattern.held_mut(&mut |e| self.value(e));
            }
            TypedStmt::Assign { target, value, .. } => {
                self.place(target);
                self.value(value);
            }
            TypedStmt::Expr(e) => self.value(e),
            TypedStmt::If { cond, then_block, else_block } => {
                self.value(cond);
                self.block(then_block);
                if let Some(b) = else_block {
                    self.block(b);
                }
            }
            TypedStmt::Loop { kind, body, .. } => {
                match &mut **kind {
                    TypedLoopKind::Infinite => {}
                    TypedLoopKind::While(c) => self.value(c),
                    TypedLoopKind::Range { start, end, .. } => {
                        self.value(start);
                        self.value(end);
                    }
                    // What is looped over is read through, as a place.
                    TypedLoopKind::Each { iterable, .. } => self.place(iterable),
                }
                self.block(body);
            }
            TypedStmt::Match { scrutinee, arms } => {
                self.matched(scrutinee, arms.iter().any(|a| a.pattern.points_in()));
                for arm in arms {
                    arm.pattern.held_mut(&mut |e| self.value(e));
                    if let Some(g) = &mut arm.guard {
                        self.value(g);
                    }
                    self.block(&mut arm.body);
                }
            }
            TypedStmt::Defer(s) | TypedStmt::ErrDefer(s) => self.stmt(s),
            TypedStmt::Return(Some(e)) => self.value(e),
            TypedStmt::Block(b) => self.block(b),
            TypedStmt::Assert { cond, explain, .. } => {
                self.value(cond);
                for s in explain {
                    self.stmt(s);
                }
            }
            TypedStmt::Panic { msg: Some(m), .. } => self.value(m),
            TypedStmt::Return(None) | TypedStmt::Panic { msg: None, .. } | TypedStmt::Break(_) | TypedStmt::Continue(_) => {}
        }
    }

    /// What a pattern is matched against, which is a place where the pattern points into it.
    fn matched(&mut self, e: &mut TypedExpr, points_in: bool) {
        if points_in { self.place(e) } else { self.value(e) }
    }

    /// An expression whose value is used.
    fn value(&mut self, e: &mut TypedExpr) {
        if e.is_empty_slice() {
            return;
        }
        self.inner(e);
        let reads = matches!(e.kind, K::Local(_) | K::Global(_) | K::Deref(_) | K::Field { .. } | K::Index { .. } | K::OptValue(_));
        if !reads {
            return;
        }
        match e.ty.base().clone() {
            Ty::Bool => {
                let site = self.site(Site::Bool);
                let read = std::mem::replace(e, int(0));
                *e = self.call(self.sites.check_bool, vec![read, int(site)], Ty::Bool);
            }
            Ty::Union(id) => {
                let u = &self.types.unions[id];
                let site = self.site(Site::Tag {
                    bytes: u.tag_bytes,
                    signed: u.tag_signed,
                    tags: u.variants.iter().map(|v| v.tag).collect(),
                    name: u.name.clone(),
                });
                // `{ let t = read; check_tag(&t, site); t }`
                let name = format!("rails\u{b7}{}", self.temps);
                self.temps += 1;
                let ty = e.ty.clone();
                let read = std::mem::replace(e, int(0));
                let local = TypedExpr { ty: ty.clone(), kind: K::Local(name.clone()), at: NOWHERE };
                let addr = TypedExpr { ty: Ty::Ptr(Box::new(ty.clone())), kind: K::AddrOf(Box::new(local.clone())), at: NOWHERE };
                let check = self.call(self.sites.check_tag, vec![addr, int(site)], Ty::Void);
                *e = TypedExpr {
                    ty,
                    kind: K::Block {
                        body: Box::new(TypedBlock::made(vec![TypedStmt::Let { name, ty: read.ty.clone(), init: read, fixed: false }, TypedStmt::Expr(check)])),
                        value: Box::new(local),
                    },
                    at: NOWHERE,
                };
            }
            _ => {}
        }
    }

    /// An expression that names memory rather than reading it: what is assigned to, what `&`
    /// takes, the record a field is taken from.
    fn place(&mut self, e: &mut TypedExpr) {
        self.inner(e);
    }

    /// A pointer about to be followed: a value, which the access it makes checks.
    fn followed(&mut self, p: &mut TypedExpr) {
        self.value(p);
    }

    /// The parts of `e`, each as its use: a value, a place, or a pointer followed.
    fn inner(&mut self, e: &mut TypedExpr) {
        match &mut e.kind {
            K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Local(_) | K::Global(_)
            | K::FnRef(_) | K::ExternRef(_) => {}
            K::Intrinsic { args, .. } | K::Call { args, .. } | K::CallExtern { args, .. } | K::ArrayLit(args) => {
                for a in args {
                    self.value(a);
                }
            }
            K::CallIndirect { callee, args } => {
                self.value(callee);
                for a in args {
                    self.value(a);
                }
            }
            K::OptWrap(x) | K::Err(x) | K::Try(x) => self.value(x),
            K::OptHas(x) | K::OptValue(x) | K::SlicePtr(x) | K::SliceLen(x) => self.place(x),
            K::AddrOf(x) => self.place(x),
            K::Deref(p) => self.followed(p),
            K::Unary { expr, .. } => self.value(expr),
            K::Binary { left, right, .. } => {
                self.value(left);
                self.value(right);
            }
            K::MakeInterface { data_ptr, .. } => self.value(data_ptr),
            K::InterfaceCall { receiver, args, .. } => {
                self.place(receiver);
                for a in args {
                    self.value(a);
                }
            }
            K::Field { base, is_ptr_auto_deref, .. } | K::BitField { base, is_ptr_auto_deref, .. } => {
                if *is_ptr_auto_deref {
                    self.followed(base);
                } else {
                    self.place(base);
                }
            }
            K::Index { base, index } => {
                if matches!(base.ty.base(), Ty::Ptr(_)) {
                    self.followed(base);
                } else {
                    self.place(base);
                }
                self.value(index);
            }
            K::SliceExpr { base, start, end } => {
                if matches!(base.ty.base(), Ty::Ptr(_)) {
                    self.followed(base);
                } else {
                    self.place(base);
                }
                for x in [start, end].into_iter().flatten() {
                    self.value(x);
                }
            }
            K::Cast { expr, target_ty } => {
                self.value(expr);
                if self.strict && expr.ty.is_int() && pointee(target_ty).is_some() {
                    let site = self.site(Site::IntToPtr { to: self.types.display_ty(target_ty) });
                    let ty = e.ty.clone();
                    let cast = std::mem::replace(e, int(0));
                    *e = self.call(self.sites.int_to_ptr, vec![cast, int(site)], ty);
                }
            }
            K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => {
                for (_, x) in fields {
                    self.value(x);
                }
            }
            K::ArrayRepeat { val, .. } => self.value(val),
            K::Ok(Some(x)) => self.value(x),
            K::Ok(None) => {}
            K::Catch { expr, handler, .. } => {
                self.value(expr);
                self.block(handler);
            }
            K::IfExpr { cond, then_expr, else_expr } => {
                self.value(cond);
                self.value(then_expr);
                self.value(else_expr);
            }
            K::MatchExpr { scrutinee, arms } => {
                self.matched(scrutinee, arms.iter().any(|a| a.pattern.points_in()));
                for arm in arms {
                    arm.pattern.held_mut(&mut |e| self.value(e));
                    if let Some(g) = &mut arm.guard {
                        self.value(g);
                    }
                    self.value(&mut arm.body);
                }
            }
            K::Bits { x, n, .. } => {
                self.value(x);
                self.value(n);
            }
            K::Block { body, value } => {
                self.block(body);
                self.value(value);
            }
        }
    }
}
