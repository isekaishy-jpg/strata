//! A branch the function's type parameters rule out: `if K == 4 { return m[3] }` for a `K` of 2.
//! It is not in the program, so its types and its indexes are left to the types that take it, and
//! only the names in it are looked up: a name spelled wrong is one whatever the types are. So are those
//! of a generic function of the program's own that nothing uses, whose body is checked for no type.

use super::*;

/// A walk over what is written, looking up every name that does not hang on a type.
struct Names<'s, 'a> {
    sema: &'s Sema<'a>,
    mod_id: ModuleId,
    type_subst: &'s HashMap<String, Ty>,
    scopes: &'s mut Vec<HashMap<String, LocalVar>>,
    /// A type parameter was read.
    param: bool,
}

type Walked = Result<(), Diagnostic>;

impl Names<'_, '_> {
    /// `name` is a local from here to the end of the innermost scope.
    fn bind(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), LocalVar::new(Ty::Void, true));
        }
    }

    fn inside(&mut self, walk: impl FnOnce(&mut Self) -> Walked) -> Walked {
        self.scopes.push(HashMap::default());
        let walked = walk(self);
        self.scopes.pop();
        walked
    }

    fn name(&mut self, name: &str, span: Span) -> Walked {
        if Sema::mark_var_used(self.scopes, name).is_some() {
            return Ok(());
        }
        if self.type_subst.contains_key(name) {
            self.param = true;
            return Ok(());
        }
        // (A type too: `f[i64]`, a generic function as a value, is read as an index.)
        if BUILT_IN.contains(&name) {
            return Ok(());
        }
        self.sema.lookup_local_symbol(self.mod_id, name, span).map(|_| ())
    }

    /// The module `alias` names here.
    fn module(&self, alias: &str) -> Option<ModuleId> {
        if Sema::lookup_var(self.scopes, alias).is_some() {
            return None;
        }
        self.sema.mod_envs[self.mod_id].imports.get(alias).copied()
    }

    fn ty(&mut self, te: &TypeExpr) -> Walked {
        match &te.kind {
            TypeExprKind::Named { module, name, args } => {
                match module {
                    // (`calls[v.which](x)`: what is in brackets before a call is read as a type.)
                    Some(alias) if Sema::mark_var_used(self.scopes, alias).is_some() => {}
                    Some(alias) => {
                        let Some(target) = self.module(alias) else {
                            return Err(self.sema.err(self.mod_id, te.span, format!("unknown module '{alias}'")));
                        };
                        self.sema.lookup_up_export(self.mod_id, target, name, te.span)?;
                    }
                    None if self.sema.mod_envs[self.mod_id].forward_types.contains_key(name) => {}
                    None => self.name(name, te.span)?,
                }
                args.iter().try_for_each(|a| self.ty(a))
            }
            TypeExprKind::Ptr(t) | TypeExprKind::Row(t) | TypeExprKind::Optional(t) | TypeExprKind::Slice(t) => self.ty(t),
            TypeExprKind::Array { len, elem } => {
                if let ArrayLen::Expr(e) = len {
                    self.expr(e)?;
                }
                self.ty(elem)
            }
            TypeExprKind::ErrorUnion { ok, err } => {
                self.ty(ok)?;
                self.ty(err)
            }
            TypeExprKind::Fn { params, ret, .. } => params.iter().chain(ret.as_deref()).try_for_each(|t| self.ty(t)),
            TypeExprKind::Tuple(all) => all.iter().try_for_each(|t| self.ty(t)),
            TypeExprKind::Value(e) => self.expr(e),
        }
    }

    fn pattern(&mut self, p: &Pattern) -> Walked {
        match p {
            Pattern::Named { path, args, span } => {
                match path.as_slice() {
                    [one] if args.is_empty() && !one.starts_with(|c: char| c.is_ascii_uppercase()) => self.bind(one),
                    // A variant, or a constant: which, the type matched says.
                    [_] => {}
                    [first, second, ..] => match self.module(first) {
                        Some(target) => {
                            self.sema.lookup_up_export(self.mod_id, target, second, *span)?;
                        }
                        None => self.name(first, *span)?,
                    },
                    [] => {}
                }
                args.iter().try_for_each(|a| self.pattern(a))
            }
            // A variable, a constant or a variant: which, the type matched says.
            Pattern::Equal(name, _) => {
                let _ = Sema::mark_var_used(self.scopes, name);
                Ok(())
            }
            Pattern::View(name, _) => {
                self.bind(name);
                Ok(())
            }
            Pattern::TextAnd { rest, .. } => {
                self.rest(rest);
                Ok(())
            }
            Pattern::Ok(Some(inner), _) | Pattern::Err(inner, _) => self.pattern(inner),
            Pattern::Tuple(all, _) | Pattern::Or(all) => all.iter().try_for_each(|a| self.pattern(a)),
            Pattern::Record { ty, fields, .. } => {
                self.ty(ty)?;
                fields.iter().try_for_each(|f| self.pattern(&f.pattern))
            }
            Pattern::List { front, rest, back, .. } => {
                if let Some(rest) = rest {
                    self.rest(rest);
                }
                front.iter().chain(back).try_for_each(|a| self.pattern(a))
            }
            Pattern::Wildcard | Pattern::Int(..) | Pattern::Range { .. } | Pattern::Bool(_) | Pattern::Null | Pattern::Text(..) | Pattern::Ok(None, _) => Ok(()),
        }
    }

    fn rest(&mut self, rest: &Rest) {
        if let RestKind::Slice(name) | RestKind::Row(name) = &rest.kind {
            self.bind(name);
        }
    }

    fn block(&mut self, b: &Block) -> Walked {
        self.inside(|w| b.stmts.iter().try_for_each(|st| w.stmt(st)))
    }

    fn other(&mut self, other: &ElseBranch) -> Walked {
        match other {
            ElseBranch::Block(b) => self.block(b),
            ElseBranch::ElseIf(st) => self.stmt(st),
        }
    }

    fn stmt(&mut self, st: &Stmt) -> Walked {
        match &st.kind {
            StmtKind::Let { name, ty, init, .. } => {
                if let Some(ty) = ty {
                    self.ty(ty)?;
                }
                self.expr(init)?;
                self.bind(name);
                Ok(())
            }
            StmtKind::LetPattern { pattern, init, .. } => {
                self.expr(init)?;
                self.pattern(pattern)
            }
            StmtKind::Assign { target, value, .. } => {
                // (`_ = f()` drops what `f` gave.)
                if !matches!(&target.kind, ExprKind::Ident(name) if name == "_") {
                    self.expr(target)?;
                }
                self.expr(value)
            }
            StmtKind::Expr(e) | StmtKind::Return(Some(e)) | StmtKind::Panic { msg: Some(e) } => self.expr(e),
            StmtKind::If { cond, then_block, else_branch } => {
                self.expr(cond)?;
                self.block(then_block)?;
                else_branch.as_deref().map_or(Ok(()), |other| self.other(other))
            }
            StmtKind::Loop { kind, body, .. } => self.inside(|w| {
                match &**kind {
                    LoopKind::Infinite => {}
                    LoopKind::While(cond) => w.expr(cond)?,
                    LoopKind::Range { var, start, end, .. } => {
                        w.expr(start)?;
                        w.expr(end)?;
                        w.bind(var);
                    }
                    LoopKind::Each { index_var, var, iterable, .. } => {
                        w.expr(iterable)?;
                        index_var.iter().for_each(|i| w.bind(i));
                        w.bind(var);
                    }
                }
                w.block(body)
            }),
            StmtKind::Match { scrutinee, arms } => {
                self.expr(scrutinee)?;
                arms.iter().try_for_each(|arm| {
                    self.inside(|w| {
                        w.pattern(&arm.pattern)?;
                        arm.guard.as_ref().map_or(Ok(()), |g| w.expr(g))?;
                        w.block(&arm.body)
                    })
                })
            }
            StmtKind::Defer(st) | StmtKind::ErrDefer(st) => self.stmt(st),
            StmtKind::Block(b) => self.block(b),
            StmtKind::Assert { cond, message, .. } => {
                self.expr(cond)?;
                message.iter().try_for_each(|m| self.expr(m))
            }
            StmtKind::Return(None) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Panic { msg: None } => Ok(()),
        }
    }

    fn expr(&mut self, e: &Expr) -> Walked {
        if crate::stack::nesting_too_deep() {
            return Err(self.sema.err(self.mod_id, e.span, crate::stack::TOO_DEEP));
        }
        match &e.kind {
            ExprKind::Ident(name) => self.name(name, e.span),
            // A module's item; what else follows a `.` hangs on the type before it.
            ExprKind::Field { base, name } => {
                if let ExprKind::Ident(alias) = &base.kind
                    && let Some(target) = self.module(alias)
                {
                    return self.sema.lookup_up_export(self.mod_id, target, name, e.span).map(|_| ());
                }
                self.expr(base)
            }
            ExprKind::Unary { expr: x, .. }
            | ExprKind::Deref(x)
            | ExprKind::AddrOf(x)
            | ExprKind::RowAt(x)
            | ExprKind::Fixed(x)
            | ExprKind::Try(x)
            | ExprKind::Err(x)
            | ExprKind::Ok(Some(x)) => self.expr(x),
            ExprKind::Binary { left: a, right: b, .. } | ExprKind::Index { base: a, index: b } | ExprKind::ArrayRepeat { val: a, count: b } => {
                self.expr(a)?;
                self.expr(b)
            }
            ExprKind::Call { callee, type_args, args } => {
                self.expr(callee)?;
                type_args.iter().try_for_each(|t| self.ty(t))?;
                args.iter().try_for_each(|a| self.expr(a))
            }
            ExprKind::Instantiate { base, type_args } => {
                self.expr(base)?;
                type_args.iter().try_for_each(|t| self.ty(t))
            }
            ExprKind::SliceExpr { base, start, end } => {
                self.expr(base)?;
                start.iter().chain(end).try_for_each(|x| self.expr(x))
            }
            ExprKind::Cast { expr: x, ty } => {
                self.expr(x)?;
                self.ty(ty)
            }
            ExprKind::Builtin { ty, args, .. } => {
                ty.as_deref().map_or(Ok(()), |t| self.ty(t))?;
                args.iter().try_for_each(|a| self.expr(a))
            }
            ExprKind::StructLit { ty, fields } => {
                self.ty(ty)?;
                fields.iter().try_for_each(|(_, x)| self.expr(x))
            }
            ExprKind::ArrayLit(all) | ExprKind::TupleLit(all) => all.iter().try_for_each(|x| self.expr(x)),
            ExprKind::Catch { expr: x, err_binding, handler } => {
                self.expr(x)?;
                self.inside(|w| {
                    err_binding.iter().for_each(|b| w.bind(b));
                    w.block(handler)
                })
            }
            ExprKind::IfExpr { cond, then_expr, else_expr } => {
                self.expr(cond)?;
                self.expr(then_expr)?;
                self.expr(else_expr)
            }
            ExprKind::MatchExpr { scrutinee, arms } => {
                self.expr(scrutinee)?;
                arms.iter().try_for_each(|arm| {
                    self.inside(|w| {
                        w.pattern(&arm.pattern)?;
                        arm.guard.as_ref().map_or(Ok(()), |g| w.expr(g))?;
                        w.expr(&arm.value)
                    })
                })
            }
            ExprKind::Block { stmts, value } => self.inside(|w| {
                stmts.iter().try_for_each(|st| w.stmt(st))?;
                w.expr(value)
            }),
            // A function of its own, which sees no variable of this one.
            ExprKind::FnLit { params, ret, body } => {
                let mut own = vec![HashMap::default()];
                let mut w = Names { scopes: &mut own, sema: self.sema, mod_id: self.mod_id, type_subst: self.type_subst, param: false };
                for p in params {
                    w.ty(&p.ty)?;
                    w.bind(&p.name);
                }
                ret.as_deref().map_or(Ok(()), |t| w.ty(t))?;
                w.block(body)
            }
            ExprKind::Int(_)
            | ExprKind::UInt(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Null
            | ExprKind::Left
            | ExprKind::Ok(None) => Ok(()),
        }
    }
}

/// The types with a name of their own in the language.
const BUILT_IN: [&str; 13] = ["void", "bool", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f32", "f64", "str"];

impl<'a> Sema<'a> {
    fn names<'s>(&'s self, mod_id: ModuleId, scopes: &'s mut Vec<HashMap<String, LocalVar>>, type_subst: &'s HashMap<String, Ty>) -> Names<'s, 'a> {
        Names { sema: self, mod_id, type_subst, scopes, param: false }
    }

    /// What `cond`, checked as `typed`, always is for the types this function is made for, where a
    /// type parameter in it says so.
    pub(super) fn settled(
        &self,
        mod_id: ModuleId,
        cond: &Expr,
        typed: &TypedExpr,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        type_subst: &HashMap<String, Ty>,
    ) -> Option<bool> {
        if type_subst.is_empty() {
            return None;
        }
        let is = self.const_bool(typed)?;
        let mut names = self.names(mod_id, scopes, type_subst);
        names.expr(cond).ok()?;
        names.param.then_some(is)
    }

    /// Tell of each generic function that nothing uses, of the program's own modules, the first name in it
    /// that is not there.
    pub(super) fn look_up_unused(&mut self) {
        let used: HashSet<(ModuleId, &str)> = self.mono_fns.keys().map(|(m, name, _)| (*m, name.as_str())).collect();
        let own = |m: ModuleId| self.program.modules[m].own;
        let mut unused: Vec<(ModuleId, String)> = self.fn_templates.keys().filter(|(m, name)| own(*m) && !used.contains(&(*m, name.as_str()))).cloned().collect();
        unused.sort();
        for (mod_id, name) in unused {
            let tmpl = &self.fn_templates[&(mod_id, name)];
            let type_subst: HashMap<String, Ty> = tmpl.type_params.iter().map(|t| (t.name.clone(), Ty::Void)).collect();
            let body = tmpl.body.clone();
            let mut scopes = vec![tmpl.params.iter().map(|p| (p.name.clone(), LocalVar::new(Ty::Void, false))).collect()];
            let limit = std::mem::replace(&mut self.mod_envs[mod_id].symbols.limit, tmpl.visible);
            let walked = self.untaken_block(mod_id, &body, &mut scopes, &type_subst);
            self.mod_envs[mod_id].symbols.limit = limit;
            if let Err(why) = walked {
                self.tell(why);
            }
        }
    }

    /// Look up the names in an expression that is never worked out.
    pub(super) fn untaken_expr(&self, mod_id: ModuleId, e: &Expr, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) -> Walked {
        self.names(mod_id, scopes, type_subst).expr(e)
    }

    /// Look up the names in a block that is never run.
    pub(super) fn untaken_block(&self, mod_id: ModuleId, b: &Block, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) -> Walked {
        self.names(mod_id, scopes, type_subst).block(b)
    }

    /// Look up the names in the other side of an `if` that always goes the one way.
    pub(super) fn untaken_else(&self, mod_id: ModuleId, other: &ElseBranch, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) -> Walked {
        self.names(mod_id, scopes, type_subst).other(other)
    }
}
