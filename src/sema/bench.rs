//! A `bench "name" { }` and its one loop over `testing.rounds()`, which is what it times
//! (REFERENCE.md §11).
//!
//! `loop i in testing.rounds() { .. }` becomes a loop that asks `std.testing` how many rounds to work
//! next, starting the clock, works them as a counted loop, and stops the clock; the last answer is 0.
//! So that nothing timed is left out or worked out once for all, each round reads what it uses from
//! outside as something that may have changed since the last, and what each of its own statements works
//! out is taken as used. `Intrinsic::Same` says it of a number, which stays in its register, and
//! `Intrinsic::Keep` of anything in memory; it is given a copy of a small value, so that the value
//! itself can be in registers for the rest of the round.

use super::*;
use crate::builtins::Intrinsic;

/// The largest value, in bytes, that is copied to be kept; a larger one is in memory anyway.
const COPIED: usize = 32;

/// Where the checker is in a bench.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bench {
    /// Its statements before and after the loop.
    Outside { looped: bool },
    /// In the loop over the rounds, which is the loop of this number of those around a statement.
    Rounds { depth: usize },
}

fn made(kind: TypedExprKind, ty: Ty) -> TypedExpr {
    TypedExpr { ty, kind, at: NOWHERE }
}

fn local(name: &str, ty: &Ty) -> TypedExpr {
    made(TypedExprKind::Local(name.to_string()), ty.clone())
}

fn keep_place(name: &str, ty: &Ty) -> TypedStmt {
    let at = made(TypedExprKind::AddrOf(Box::new(local(name, ty))), Ty::Ptr(Box::new(ty.clone())));
    TypedStmt::Expr(made(TypedExprKind::Intrinsic { op: Intrinsic::Keep, args: vec![at] }, Ty::Void))
}

fn let_of(name: &str, init: TypedExpr) -> TypedStmt {
    TypedStmt::Let { name: name.to_string(), ty: init.ty.clone(), init, fixed: false }
}

/// The number `value`, which the optimizer cannot tell is the same.
fn same(value: TypedExpr) -> TypedExpr {
    let ty = value.ty.clone();
    made(TypedExprKind::Intrinsic { op: Intrinsic::Same, args: vec![value] }, ty)
}

impl Sema<'_> {
    /// Whether a value of type `ty` is one there is something of to keep.
    fn holds_something(&self, ty: &Ty) -> bool {
        *ty != Ty::Void && self.types.size_of(ty) > 0
    }

    /// The variable `name` taken as used here, added to `out`.
    fn keep_local(&self, name: &str, ty: &Ty, out: &mut Vec<TypedStmt>) {
        if !self.holds_something(ty) {
            return;
        }
        if !ty.is_aggregate() {
            out.push(TypedStmt::Expr(same(local(name, ty))));
        } else if self.types.size_of(ty) > COPIED {
            out.push(keep_place(name, ty));
        } else {
            let copy = vec![let_of("$kept", local(name, ty)), keep_place("$kept", ty)];
            out.push(TypedStmt::Block(TypedBlock::made(copy)));
        }
    }

    /// The fields of a small record of numbers, `bool`s and pointers, each its place and type.
    fn fields_apart(&self, ty: &Ty) -> Option<Vec<(usize, Ty)>> {
        let Ty::Struct(id) = ty.base() else { return None };
        let def = &self.types.structs[*id];
        let apart = !def.overlay && def.fields.len() <= 4 && def.fields.iter().all(|f| f.bits.is_none() && !f.ty.is_aggregate());
        apart.then(|| def.fields.iter().map(|f| (f.offset, f.ty.clone())).collect())
    }

    /// The variable `name` perhaps changed here, added to `out`. One not `mutable` is another variable
    /// of that name from here on. `k` tells the names made for it from others.
    fn change_local(&self, k: usize, name: &str, ty: &Ty, mutable: bool, line: usize, out: &mut Vec<TypedStmt>) {
        if !self.holds_something(ty) {
            return;
        }
        let set = |target: TypedExpr, value: TypedExpr| TypedStmt::Assign { target: Box::new(target), op: AssignOp::Assign, value, line };
        let copy = format!("$read{k}");
        if !ty.is_aggregate() {
            let value = same(local(name, ty));
            out.push(if mutable { set(local(name, ty), value) } else { let_of(name, value) });
        } else if let Some(fields) = self.fields_apart(ty) {
            let on = if mutable { name } else { &copy };
            if !mutable {
                out.push(let_of(on, local(name, ty)));
            }
            for (offset, of) in fields {
                let field = made(TypedExprKind::Field { base: Box::new(local(on, ty)), offset, is_ptr_auto_deref: false }, of);
                out.push(set(field.clone(), same(field)));
            }
            if !mutable {
                out.push(let_of(name, local(on, ty)));
            }
        } else if self.types.size_of(ty) > COPIED {
            out.push(keep_place(name, ty));
        } else {
            out.push(let_of(&copy, local(name, ty)));
            out.push(keep_place(&copy, ty));
            out.push(if mutable { set(local(name, ty), local(&copy, ty)) } else { let_of(name, local(&copy, ty)) });
        }
    }

    /// The body of a loop over the rounds, with what it reads of `outer`, the variables from outside
    /// it, perhaps changed at the start of each round, and what its statements work out taken as used.
    /// One the round itself gives a new value has it from the round before, and is taken as used at
    /// the end of each: given besides is what makes it perhaps changed before the first.
    fn kept_round(&self, mut body: TypedBlock, outer: &[(String, Ty, bool)], assigned: &HashSet<String>, span: Span) -> (TypedBlock, Vec<TypedStmt>) {
        let mut named: HashSet<String> = HashSet::default();
        body.exprs_mut(&mut |e| {
            if let TypedExprKind::Local(name) = &e.kind {
                named.insert(name.clone());
            }
        });
        // The module's variables, and what else is in memory: given no address, it is all of that.
        let nowhere = made(TypedExprKind::Int(0), Ty::Ptr(Box::new(Ty::I64)));
        let memory = TypedStmt::Expr(made(TypedExprKind::Intrinsic { op: Intrinsic::Keep, args: vec![nowhere] }, Ty::Void));
        let (mut read, mut before, mut left) = (vec![memory], Vec::new(), Vec::new());
        for (k, (name, ty, mutable)) in outer.iter().enumerate().filter(|(_, v)| named.contains(&v.0)) {
            if assigned.contains(name) {
                self.change_local(k, name, ty, *mutable, span.line(), &mut before);
                self.keep_local(name, ty, &mut left);
            } else {
                self.change_local(k, name, ty, *mutable, span.line(), &mut read);
            }
        }
        let (mut stmts, mut positions, mut at_end) = (Vec::new(), Vec::new(), Vec::new());
        // Of a `var` of the round's, what it ends the round with is what was worked out.
        for (k, (st, at)) in body.stmts.into_iter().zip(body.positions).enumerate() {
            let value = format!("$value{k}");
            match st {
                TypedStmt::Expr(e) if self.holds_something(&e.ty) => {
                    let ty = e.ty.clone();
                    stmts.push(let_of(&value, e));
                    self.keep_local(&value, &ty, &mut stmts);
                }
                TypedStmt::LetPattern { pattern, init, fixed } => {
                    let ty = init.ty.clone();
                    stmts.push(let_of(&value, init));
                    self.keep_local(&value, &ty, &mut stmts);
                    stmts.push(TypedStmt::LetPattern { pattern, init: local(&value, &ty), fixed });
                }
                TypedStmt::Let { name, ty, init, fixed } => {
                    // Several may be named `_`.
                    let name = if name == "_" { value } else { name };
                    stmts.push(TypedStmt::Let { name: name.clone(), ty: ty.clone(), init, fixed });
                    self.keep_local(&name, &ty, if fixed { &mut stmts } else { &mut at_end });
                }
                other => stmts.push(other),
            }
            positions.resize(stmts.len(), at);
        }
        stmts.append(&mut at_end);
        positions.resize(stmts.len(), span);
        // A block of its own: it may give one of its variables the name of one from outside.
        let mut round = read;
        round.push(TypedStmt::Block(TypedBlock { stmts, positions }));
        round.append(&mut left);
        let positions = vec![span; round.len()];
        (TypedBlock { stmts: round, positions }, before)
    }

    /// `testing.rounds()`, called at `span`: only a loop over it, at a bench's own level, may.
    pub(super) fn check_rounds_call(&mut self, mod_id: ModuleId, span: Span) -> Result<TypedExpr, Diagnostic> {
        if !std::mem::take(&mut self.rounds_may_stand) {
            return Err(self.err(mod_id, span, "`testing.rounds()` is what a bench loops over: `bench \"name\" { loop i in testing.rounds() { .. } }`, the loop inside no other"));
        }
        Ok(made(TypedExprKind::Intrinsic { op: Intrinsic::Keep, args: Vec::new() }, Ty::Void))
    }

    /// Whether a checked expression is `testing.rounds()` itself.
    pub(super) fn is_rounds(e: &TypedExpr) -> bool {
        matches!(&e.kind, TypedExprKind::Intrinsic { op: Intrinsic::Keep, args } if args.is_empty())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_rounds_loop(
        &mut self,
        mod_id: ModuleId,
        stmt: &Stmt,
        label: &Option<String>,
        index_var: &Option<String>,
        var: &str,
        written: &Block,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedStmt, Diagnostic> {
        if index_var.is_some() {
            return Err(self.err(mod_id, stmt.span, "a loop over `testing.rounds()` has one variable, the number of the round"));
        }
        if self.bench == Some(Bench::Outside { looped: true }) {
            return Err(self.err(mod_id, stmt.span, "a bench holds one loop over `testing.rounds()`; time something else in a bench of its own"));
        }
        let hook = |name: &str| {
            let m = self.mod_envs.iter().find(|m| m.name == "std.testing")?;
            match m.symbols.get(name) {
                Some(Symbol::Fn(id)) => Some(*id),
                _ => None,
            }
        };
        let (Some(next_run), Some(end_run)) = (hook("next_run"), hook("end_run")) else {
            return Err(self.err(mod_id, stmt.span, "std.testing has no `next_run` and `end_run`"));
        };
        let mut outer: Vec<(String, Ty, bool)> = scopes.iter().flat_map(|s| s.iter().map(|(n, v)| (n.clone(), v.ty.clone(), v.mutable))).filter(|v| v.0 != var).collect();
        outer.sort_by(|a, b| a.0.cmp(&b.0));
        const TURNS: &str = "$turns";
        scopes.push(HashMap::default());
        self.declare_local(scopes, TURNS.to_string(), LocalVar::new(Ty::I64, false));
        let ex = |kind: ExprKind| Expr { kind, span: stmt.span };
        let counted = Stmt {
            kind: StmtKind::Loop {
                label: label.clone(),
                kind: Box::new(LoopKind::Range { var: var.to_string(), start: ex(ExprKind::Int(0)), end: ex(ExprKind::Ident(TURNS.to_string())), through: false }),
                body: written.clone(),
            },
            span: stmt.span,
        };
        self.bench = Some(Bench::Rounds { depth: self.loop_labels.len() });
        let checked = self.check_stmt(mod_id, &counted, scopes, ret_ty, type_subst, true);
        self.bench = Some(Bench::Outside { looped: true });
        scopes.pop();
        let TypedStmt::Loop { label, kind, body } = checked? else { unreachable!("a counted loop stays one") };
        let (mut assigned, mut addressed) = (HashSet::default(), HashSet::default());
        names_written(written, &mut assigned, &mut addressed);
        let (body, before) = self.kept_round(body, &outer, &assigned, stmt.span);
        let call = |fn_id: FnId, ty: Ty| made(TypedExprKind::Call { fn_id, args: Vec::new() }, ty);
        let done = made(
            TypedExprKind::Binary {
                op: BinaryOp::Eq,
                wrapping: false,
                line: 0,
                left: Box::new(local(TURNS, &Ty::I64)),
                right: Box::new(made(TypedExprKind::Int(0), Ty::I64)),
            },
            Ty::Bool,
        );
        let mut runs = vec![
            let_of(TURNS, call(next_run, Ty::I64)),
            TypedStmt::If { cond: Box::new(done), then_block: TypedBlock::made(vec![TypedStmt::Break(None)]), else_block: None },
            TypedStmt::Loop { label, kind, body },
            TypedStmt::Expr(call(end_run, Ty::Void)),
        ];
        runs.splice(2..2, before);
        let positions = vec![stmt.span; runs.len()];
        Ok(TypedStmt::Loop { label: None, kind: Box::new(TypedLoopKind::Infinite), body: TypedBlock { stmts: runs, positions } })
    }

    /// A round is worked to its end: nothing leaves the loop over the rounds, or goes on with the next
    /// before what the round works out is taken as used. `to` is the place of the loop a `break` or
    /// `continue` is of, none for a `return`.
    pub(super) fn check_round_is_whole(&self, mod_id: ModuleId, span: Span, what: &str, to: Option<usize>) -> Result<(), Diagnostic> {
        match self.bench {
            Some(Bench::Rounds { depth }) if to.is_none_or(|to| to <= depth) => {
                Err(self.err(mod_id, span, format!("'{what}' cannot leave a round of `testing.rounds()`: each is worked to its end")))
            }
            _ => Ok(()),
        }
    }
}
