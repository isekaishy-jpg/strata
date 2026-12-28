//! A function whose every way through comes to a call of itself: it has no way out, so it runs until
//! its stack is used up, or for ever where the call became a jump. The dot finds such a one easily:
//! `fn area[T](a: *T) -> f64 { return a.area() }` calls itself for a `T` with no `area` of its own.

use super::*;
use crate::escape::{Seen, visit_block};

/// What is known after a piece of code, from the best to the worst for one who looks for a way out.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    /// Every way through it has come to the call.
    Calls,
    /// Some way goes on to what follows.
    On,
    /// Some way leaves the function first, or may: a failure passed on, a `break`, a function that is
    /// only known when the program runs, a loop without an end.
    Out,
}

impl Way {
    fn then(self, next: impl FnOnce() -> Way) -> Way {
        if self == Way::On { next() } else { self }
    }
}

fn each(id: FnId, all: &[TypedExpr]) -> Way {
    all.iter().fold(Way::On, |way, e| way.then(|| expr(id, e)))
}

fn block(id: FnId, b: &TypedBlock) -> Way {
    b.stmts.iter().fold(Way::On, |way, st| way.then(|| stmt(id, st)))
}

fn stmt(id: FnId, st: &TypedStmt) -> Way {
    match st {
        TypedStmt::Let { init: e, .. } | TypedStmt::LetPattern { init: e, .. } | TypedStmt::Expr(e) => expr(id, e),
        TypedStmt::Assign { target, value, .. } => expr(id, target).then(|| expr(id, value)),
        TypedStmt::If { cond, then_block, else_block } => {
            expr(id, cond).then(|| block(id, then_block).max(else_block.as_ref().map_or(Way::On, |b| block(id, b))))
        }
        TypedStmt::Loop { kind, body, .. } => match &**kind {
            TypedLoopKind::Infinite => block(id, body).then(|| Way::Out),
            TypedLoopKind::While(c) => expr(id, c).then(|| block(id, body).max(Way::On)),
            TypedLoopKind::Range { start, end, .. } => expr(id, start).then(|| expr(id, end)).then(|| block(id, body).max(Way::On)),
            TypedLoopKind::Each { iterable, .. } => expr(id, iterable).then(|| block(id, body).max(Way::On)),
        },
        // (One of whole numbers may have no arm for the value.)
        TypedStmt::Match { scrutinee, arms } => expr(id, scrutinee).then(|| arms.iter().fold(Way::On, |way, a| way.max(block(id, &a.body)))),
        TypedStmt::Block(b) => block(id, b),
        TypedStmt::Return(Some(e)) => expr(id, e).then(|| Way::Out),
        TypedStmt::Assert { .. } | TypedStmt::Panic { .. } | TypedStmt::Return(None) | TypedStmt::Break(_) | TypedStmt::Continue(_) => Way::Out,
        TypedStmt::Defer(_) | TypedStmt::ErrDefer(_) => Way::On,
    }
}

fn expr(id: FnId, e: &TypedExpr) -> Way {
    use TypedExprKind as K;
    match &e.kind {
        K::Call { fn_id, args } => each(id, args).then(|| if *fn_id == id { Way::Calls } else { Way::On }),
        // Any of these may end the program.
        K::CallExtern { .. } | K::CallIndirect { .. } | K::InterfaceCall { .. } => Way::Out,
        K::OptWrap(x) | K::OptHas(x) | K::OptValue(x) | K::Unary { expr: x, .. } | K::SlicePtr(x) | K::SliceLen(x) | K::Deref(x) | K::AddrOf(x)
        | K::Cast { expr: x, .. } | K::Err(x) | K::Ok(Some(x)) | K::ArrayRepeat { val: x, .. } | K::MakeInterface { data_ptr: x, .. }
        | K::Field { base: x, .. } | K::BitField { base: x, .. } => expr(id, x),
        K::Try(x) => expr(id, x).then(|| Way::Out),
        K::Binary { op, left, right, .. } => expr(id, left).then(|| {
            let right = expr(id, right);
            if matches!(op, BinaryOp::And | BinaryOp::Or) { right.max(Way::On) } else { right }
        }),
        K::Index { base: a, index: b } | K::Bits { x: a, n: b, .. } => expr(id, a).then(|| expr(id, b)),
        K::SliceExpr { base, start, end } => [Some(base), start.as_ref(), end.as_ref()].into_iter().flatten().fold(Way::On, |way, x| way.then(|| expr(id, x))),
        K::Intrinsic { args, .. } | K::ArrayLit(args) => each(id, args),
        K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => fields.iter().fold(Way::On, |way, (_, x)| way.then(|| expr(id, x))),
        K::Catch { expr: x, handler, .. } => expr(id, x).then(|| block(id, handler).max(Way::On)),
        K::IfExpr { cond, then_expr, else_expr } => expr(id, cond).then(|| expr(id, then_expr).max(expr(id, else_expr))),
        K::MatchExpr { scrutinee, arms } => expr(id, scrutinee).then(|| arms.iter().map(|a| expr(id, &a.body)).max().unwrap_or(Way::On)),
        K::Block { body, value } => block(id, body).then(|| expr(id, value)),
        K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Local(_) | K::Global(_) | K::FnRef(_)
        | K::ExternRef(_) | K::Ok(None) => Way::On,
    }
}

impl<'a> Sema<'a> {
    /// Note a call of a function whose body is not done, which may be the one it stands in.
    pub(super) fn note_open_call(&mut self, id: FnId, mod_id: ModuleId, span: Span) {
        if !self.guessing && !self.bodies_done.contains(&id) && !self.own_calls.iter().any(|c| c.0 == id) {
            self.own_calls.push((id, mod_id, span));
        }
    }

    /// Tell of each function in `self.own_calls` that never comes to an end.
    pub(super) fn refuse_endless(&mut self) {
        for (id, mod_id, span) in std::mem::take(&mut self.own_calls) {
            if self.broken_fns.contains(&id) || block(id, &self.functions[id].body) != Way::Calls || self.may_end_the_program(id) {
                continue;
            }
            let name = crate::diag::readable(&self.functions[id].name);
            let why = self.err(mod_id, span, format!("`{name}` never ends: every way through it comes to this call, which is of `{name}` itself"));
            self.tell(why);
        }
    }

    /// Whether something `id` calls, however far down, is not Strata's own code, or only known when the
    /// program runs, or has an `assert` or a `panic`: the program may end there.
    fn may_end_the_program(&self, id: FnId) -> bool {
        let mut seen = HashSet::from_iter([id]);
        let mut open = vec![id];
        while let Some(f) = open.pop() {
            let mut ends = false;
            visit_block(&self.functions[f].body, &mut |seen_here| {
                let e = match seen_here {
                    Seen::Expr(e) => e,
                    Seen::Assigned(_) => return,
                    Seen::Stops => return ends = true,
                };
                match &e.kind {
                    TypedExprKind::CallExtern { .. } | TypedExprKind::CallIndirect { .. } | TypedExprKind::InterfaceCall { .. } => ends = true,
                    TypedExprKind::Call { fn_id, .. } if seen.insert(*fn_id) => open.push(*fn_id),
                    _ => {}
                }
            });
            if ends {
                return true;
            }
        }
        false
    }
}
