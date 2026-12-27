//! What `strata lint` says of a `match`, or of tests that would be one, where there is a plainer
//! spelling. Found here, where it is known what a name means and what type a value has;
//! `src/lint/patterns.rs` reads the source and writes the fix, or says nothing where it cannot.

use super::*;
use crate::ast::MatchExprArm;
use crate::lint::{ArmFacts, Found, Head, Link, Tested, Word};

/// An arm as written, of a `match` that is a statement or one that is a value.
struct Arm<'a> {
    pattern: &'a Pattern,
    guard: Option<&'a Expr>,
    span: Span,
    /// The statements, for one that is no value.
    block: Option<&'a Block>,
}

/// The tests `a && b && c` is made of.
fn all_of<'a>(e: &'a Expr, out: &mut Vec<&'a Expr>) {
    match &e.kind {
        ExprKind::Binary { op: BinaryOp::And, left, right, .. } => {
            all_of(left, out);
            all_of(right, out);
        }
        _ => out.push(e),
    }
}

/// The tests `a || b || c` is made of.
fn any_of<'a>(e: &'a Expr, out: &mut Vec<&'a Expr>) {
    match &e.kind {
        ExprKind::Binary { op: BinaryOp::Or, left, right, .. } => {
            any_of(left, out);
            any_of(right, out);
        }
        _ => out.push(e),
    }
}

/// Whether two expressions are one place, or one number, whatever else is worked out between them:
/// names, fields and items by such, with no call.
fn same_plain(a: &Expr, b: &Expr) -> bool {
    use ExprKind as K;
    match (&a.kind, &b.kind) {
        (K::Ident(a), K::Ident(b)) => a == b,
        (K::Int(a), K::Int(b)) => a == b,
        (K::Field { base: a, name: m }, K::Field { base: b, name: n }) => m == n && same_plain(a, b),
        (K::Deref(a), K::Deref(b)) => same_plain(a, b),
        (K::Index { base: a, index: i }, K::Index { base: b, index: j }) => same_plain(a, b) && same_plain(i, j),
        (K::Binary { op: p, left: a, right: b, .. }, K::Binary { op: q, left: c, right: d, .. }) => {
            p == q && matches!(p, BinaryOp::Add | BinaryOp::Sub) && same_plain(a, c) && same_plain(b, d)
        }
        _ => false,
    }
}

/// `a.b.c` as its names.
fn path_of(e: &Expr) -> Option<Vec<&str>> {
    match &e.kind {
        ExprKind::Ident(n) => Some(vec![n]),
        ExprKind::Field { base, name } => {
            let mut path = path_of(base)?;
            path.push(name);
            Some(path)
        }
        _ => None,
    }
}

/// The names `p` binds where a pattern for the value might stand instead: each, where it is written,
/// and whether it is a record's field written by its name alone.
fn names_in<'a>(p: &'a Pattern, out: &mut Vec<(&'a str, Span, bool)>) {
    match p {
        Pattern::Named { path, args, span } if path.len() == 1 && args.is_empty() && !path[0].starts_with(|c: char| c.is_ascii_uppercase()) => {
            out.push((&path[0], *span, false));
        }
        Pattern::Named { args, .. } => args.iter().for_each(|p| names_in(p, out)),
        Pattern::Ok(Some(p), _) | Pattern::Err(p, _) => names_in(p, out),
        Pattern::Tuple(all, _) => all.iter().for_each(|p| names_in(p, out)),
        Pattern::Record { fields, .. } => {
            for f in fields {
                if f.short { out.push((&f.name, f.span, true)) } else { names_in(&f.pattern, out) }
            }
        }
        Pattern::List { front, back, .. } => front.iter().chain(back).for_each(|p| names_in(p, out)),
        _ => {}
    }
}

/// What a pattern matches at its head, for telling two of them apart.
fn heads(p: &TypedPattern, out: &mut Vec<Head>) {
    match p {
        TypedPattern::Some(p) | TypedPattern::Through(p) => heads(p, out),
        TypedPattern::Or(all) => all.iter().for_each(|p| heads(p, out)),
        TypedPattern::Null => out.push(Head::Null),
        TypedPattern::Variant { tag, .. } => out.push(Head::Tag(*tag)),
        TypedPattern::Int(v) => out.push(Head::Values(*v as i128, *v as i128)),
        TypedPattern::Bool(b) => out.push(Head::Values(*b as i128, *b as i128)),
        TypedPattern::Range { start, end, unsigned: false } => out.push(Head::Values(*start as i128, *end as i128)),
        _ => out.push(Head::Any),
    }
}

/// Whether a name for the whole value, or `_`, is all `p` is.
fn takes_any(p: &TypedPattern) -> bool {
    match p {
        TypedPattern::Wildcard | TypedPattern::Bind(_) => true,
        TypedPattern::Some(p) | TypedPattern::Through(p) => takes_any(p),
        _ => false,
    }
}

/// `p` with each name in `values` a pattern for the value it is tested against.
fn with_values(p: &TypedPattern, values: &[(String, TypedPattern)]) -> TypedPattern {
    let one = |p: &TypedPattern| with_values(p, values);
    let parts = |all: &[TypedPart]| all.iter().map(|part| TypedPart { pattern: one(&part.pattern), ..part.clone() }).collect();
    match p {
        TypedPattern::Bind(b) => values.iter().find(|v| v.0 == b.name).map_or_else(|| p.clone(), |v| v.1.clone()),
        TypedPattern::Some(p) => TypedPattern::Some(Box::new(one(p))),
        TypedPattern::Through(p) => TypedPattern::Through(Box::new(one(p))),
        TypedPattern::Or(all) => TypedPattern::Or(all.iter().map(one).collect()),
        TypedPattern::Variant { tag, parts: all } => TypedPattern::Variant { tag: *tag, parts: parts(all) },
        TypedPattern::Parts(all) => TypedPattern::Parts(parts(all)),
        TypedPattern::List(l) => TypedPattern::List(Box::new(TypedList { front: l.front.iter().map(one).collect(), back: l.back.iter().map(one).collect(), ..(**l).clone() })),
        _ => p.clone(),
    }
}

impl<'a> Sema<'a> {
    /// The pattern of `e`, which `as_pattern` has a word for, against a value of type `ty`.
    fn constant_of(&mut self, mod_id: ModuleId, e: &Expr, ty: &Ty, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Option<TypedPattern> {
        let at = pattern::PatternAt { mod_id, span: e.span, ret_ty: &Ty::Void, type_subst: &HashMap::default() };
        self.constant_pattern(&at, e, ty, scopes).ok()
    }

    /// Whether hints are wanted of the `match` or `if` at `span`, checked now: not in a generic function, where a value's
    /// type is one thing in one use and another in the next.
    fn hinting(&self, mod_id: ModuleId, span: Span, type_subst: &HashMap<String, Ty>) -> Option<&'a crate::lint::GroupUses> {
        self.snode_lint.filter(|l| type_subst.is_empty() && l.reads(mod_id, span))
    }

    /// Whether it is to be noted that a list of type arguments, read now, says what is told without it: not
    /// in a generic function, and not where the reading may be dropped for another.
    pub(super) fn listing(&self, mod_id: ModuleId, type_subst: &HashMap<String, Ty>) -> Option<&'a crate::lint::GroupUses> {
        self.snode_lint.filter(|l| self.trying == 0 && self.asked_back == 0 && type_subst.is_empty() && l.is_of(mod_id))
    }

    /// Whether a value of `ty` can be tested against one it is written equal to: a number, a `bool`, a
    /// text or a choice, and no float.
    fn matched_by_value(ty: &Ty) -> bool {
        matches!(ty, Ty::Distinct(crate::types::STR, _)) || matches!(ty.base(), Ty::Union(_) | Ty::Bool) || ty.is_int()
    }

    /// `e`, compared with a value of type `ty`, as a pattern: a literal, a constant, or a variant that
    /// carries nothing. None for what is only known when the program runs.
    fn as_pattern(&self, mod_id: ModuleId, e: &Expr, ty: &Ty, scopes: &[HashMap<String, LocalVar>]) -> Option<Word> {
        let literal = |e: &Expr| matches!(e.kind, ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Char(_));
        match &e.kind {
            ExprKind::Str(_) | ExprKind::Bool(_) => return Some(Word::As(e.span)),
            ExprKind::Unary { op: UnaryOp::Neg, expr } if literal(expr) => return Some(Word::As(e.span)),
            _ if literal(e) => return Some(Word::As(e.span)),
            _ => {}
        }
        let path = path_of(e)?;
        if Self::lookup_var(scopes, path[0]).is_some() {
            return None;
        }
        let env = &self.mod_envs[mod_id];
        let constant = |s: Option<&Symbol>| matches!(s, Some(Symbol::Global(g, _)) if !self.globals[*g].mutable);
        let choice = |s: Option<&Symbol>| matches!((s, ty.base()), (Some(Symbol::Type(t)), Ty::Union(_)) if t.base() == ty.base());
        let carries_nothing = |name: &str| {
            let Ty::Union(uid) = ty.base() else { return false };
            self.types.unions[*uid].variants.iter().any(|v| v.name == name && v.payload_tys.is_empty())
        };
        let exported = |module: &str, name: &str| env.imports.get(module).and_then(|&m| self.mod_envs[m].up_exports.get(name));
        match path[..] {
            [name] if constant(env.symbols.get(name)) => {
                let clear = name.starts_with(|c: char| c.is_ascii_uppercase()) && !self.has_variant(ty, name);
                Some(if clear { Word::As(e.span) } else { Word::Text(format!("`{name}`")) })
            }
            [t, v] if choice(env.symbols.get(t)) && carries_nothing(v) => Some(Word::As(e.span)),
            [module, name] if constant(exported(module, name)) => Some(Word::As(e.span)),
            [module, t, v] if choice(exported(module, t)) && carries_nothing(v) => Some(Word::As(e.span)),
            _ => None,
        }
    }

    /// The hints for one `match`, whose arms have all been checked.
    pub(super) fn hint_match(&mut self, mod_id: ModuleId, span: Span, on: &Expr, ty: &Ty, arms: &[MatchArm], typed: Vec<&TypedPattern>, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) {
        let arms: Vec<Arm> = arms.iter().map(|a| Arm { pattern: &a.pattern, guard: a.guard.as_ref(), span: a.span, block: Some(&a.body) }).collect();
        self.hint_arms(mod_id, span, on, ty, &arms, &typed, scopes, type_subst);
    }

    /// The same for a `match` that is a value.
    pub(super) fn hint_match_value(&mut self, mod_id: ModuleId, span: Span, on: &Expr, ty: &Ty, arms: &[MatchExprArm], typed: Vec<&TypedPattern>, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) {
        let arms: Vec<Arm> = arms.iter().map(|a| Arm { pattern: &a.pattern, guard: a.guard.as_ref(), span: a.span, block: None }).collect();
        self.hint_arms(mod_id, span, on, ty, &arms, &typed, scopes, type_subst);
    }

    fn hint_arms(&mut self, mod_id: ModuleId, span: Span, on: &Expr, ty: &Ty, arms: &[Arm], typed: &[&TypedPattern], scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) {
        let Some(lint) = self.hinting(mod_id, span, type_subst) else { return };
        if let [one, rest] = arms
            && one.guard.is_none()
            && rest.guard.is_none()
            && matches!(rest.pattern, Pattern::Wildcard)
            && let Some(value) = self.compared_with(mod_id, one, ty)
        {
            lint.note(mod_id, Found::IsEq { span, on: on.span, loose: !matches!(on.kind, ExprKind::Ident(_) | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Deref(_) | ExprKind::Call { .. }), value, one: one.span, rest: rest.span });
        }
        let facts = arms.iter().zip(typed).map(|(arm, &pattern)| {
            let mut found = Vec::new();
            heads(pattern, &mut found);
            let mut binds: Vec<(String, String)> = pattern.bindings().iter().map(|b| (b.name.clone(), self.types.display_ty(&b.ty))).collect();
            binds.sort();
            ArmFacts { span: arm.span, guarded: arm.guard.is_some(), any: takes_any(pattern), heads: found, binds }
        });
        if arms.len() > 2 || !takes_any(typed.last().unwrap_or(&&TypedPattern::Wildcard)) {
            lint.note(mod_id, Found::Arms(facts.collect()));
        }
        for (i, arm) in arms.iter().enumerate() {
            let mut bound = Vec::new();
            names_in(arm.pattern, &mut bound);
            if bound.is_empty() {
                continue;
            }
            // The guard, or an `if` that is all the arm does where nothing else is done when it fails.
            let (test, inner) = match (arm.guard, arm.block.map(|b| &b.stmts[..])) {
                (Some(guard), _) => (guard, None),
                (None, Some([Stmt { kind: StmtKind::If { cond, then_block, else_branch: None }, .. }])) if Self::falls_to_nothing(arms, typed, i) => (&**cond, Some(then_block.span)),
                _ => continue,
            };
            let mut parts = Vec::new();
            all_of(test, &mut parts);
            let mut tests = Vec::new();
            let mut values = Vec::new();
            for (k, part) in parts.iter().enumerate() {
                let named = |e: &Expr| match &e.kind {
                    ExprKind::Ident(n) => bound.iter().find(|b| b.0 == n).copied(),
                    _ => None,
                };
                let flag = |at: (&str, Span, bool), e: &Expr, is: &str| {
                    (lint.type_at(e.span).as_ref().map(Ty::base) == Some(&Ty::Bool)).then(|| Tested { part: k, name: at.0.to_string(), at: at.1, short: at.2, value: Word::Text(is.to_string()) })
                };
                let found = match &part.kind {
                    ExprKind::Binary { op: BinaryOp::Eq, left, right, .. } => {
                        let sides = named(left).map(|n| (n, left, right)).or_else(|| named(right).map(|n| (n, right, left)));
                        sides.and_then(|(at, name, value)| {
                            let ty = lint.type_at(name.span).filter(Self::matched_by_value)?;
                            let of = value;
                            let value = self.as_pattern(mod_id, of, &ty, scopes)?;
                            values.push((at.0.to_string(), self.constant_of(mod_id, of, &ty, scopes)?));
                            Some(Tested { part: k, name: at.0.to_string(), at: at.1, short: at.2, value })
                        })
                    }
                    ExprKind::Unary { op: UnaryOp::Not, expr } => named(expr).and_then(|at| flag(at, expr, "false")),
                    _ => named(part).and_then(|at| flag(at, part, "true")),
                };
                match found {
                    Some(t) => tests.push(t),
                    // What comes before a test and is not plain is worked out before it.
                    None if !has_no_effect(part) => break,
                    None => {}
                }
            }
            for t in &tests {
                if let Word::Text(flag) = &t.value && (flag == "true" || flag == "false") {
                    values.push((t.name.clone(), TypedPattern::Bool(flag == "true")));
                }
            }
            // Written so, the arm may be one that an arm above has already taken the values of, or be that
            // to an arm below, which is an error.
            let changed = with_values(typed[i], &values);
            let guarded = |k: usize| if k == i { tests.len() < parts.len() } else { arms[k].guard.is_some() };
            let rows: Vec<_> = (0..arms.len()).map(|k| (if k == i { &changed } else { typed[k] }, guarded(k), arms[k].span)).collect();
            if !tests.is_empty() && self.check_cover(mod_id, ty, &rows, false, span).is_ok() {
                lint.note(mod_id, Found::Tested { arm: arm.span, test: test.span, parts: parts.len(), tests, inner });
            }
        }
    }

    /// Whether a value arm `i` matches and does nothing with would, not being matched by it, come to a
    /// last `_` that does nothing.
    fn falls_to_nothing(arms: &[Arm], typed: &[&TypedPattern], i: usize) -> bool {
        let tags = |p: &TypedPattern| {
            let mut out = Vec::new();
            heads(p, &mut out);
            out
        };
        let mine = tags(typed[i]);
        let Some(last) = arms.last() else { return false };
        i + 1 < arms.len()
            && matches!(last.pattern, Pattern::Wildcard)
            && last.guard.is_none()
            && last.block.is_some_and(|b| b.stmts.is_empty())
            && typed[i + 1..typed.len() - 1].iter().all(|p| tags(p).iter().all(|h| mine.iter().all(|m| m.apart(h))))
    }

    /// What `==` would compare with, for an arm that matches one value and binds nothing; none for a
    /// `bool`, which is tested by itself.
    fn compared_with(&self, mod_id: ModuleId, arm: &Arm, ty: &Ty) -> Option<Word> {
        if let (Pattern::Null, Ty::Optional(_)) = (arm.pattern, ty.base()) {
            return Some(Word::Text("null".to_string()));
        }
        if !Self::matched_by_value(ty) || *ty.base() == Ty::Bool {
            return None;
        }
        match arm.pattern {
            Pattern::Int(_, s) | Pattern::Text(_, s) => Some(Word::As(*s)),
            Pattern::Equal(name, _) if !self.has_variant(ty, name) => Some(Word::Text(name.clone())),
            Pattern::Named { path, args, span } if args.is_empty() => {
                let Ty::Union(uid) = ty.base() else { return Some(Word::As(*span)) };
                if path.len() > 1 {
                    return Some(Word::As(*span));
                }
                let name = &path[0];
                let Some(v) = self.types.unions[*uid].variants.iter().find(|v| v.name == *name) else { return Some(Word::As(*span)) };
                let choice = v.payload_tys.is_empty().then(|| self.type_name_here(mod_id, ty)).flatten()?;
                Some(Word::Text(format!("{choice}.{name}")))
            }
            _ => None,
        }
    }

    /// The name `ty` can be written by in module `mod_id`, if it has one there.
    fn type_name_here(&self, mod_id: ModuleId, ty: &Ty) -> Option<String> {
        let env = &self.mod_envs[mod_id];
        let is = |s: &Symbol| matches!(s, Symbol::Type(t) if t.base() == ty.base());
        let own = env.symbols.keys().filter(|n| env.symbols.get(n).is_some_and(is)).cloned();
        let other = env.imports.iter().flat_map(|(module, &m)| self.mod_envs[m].up_exports.iter().filter(|(_, s)| is(s)).map(move |(n, _)| format!("{module}.{n}")));
        own.chain(other).min_by_key(|n| (n.len(), n.clone()))
    }

    /// The hint for `if x == A { } else if x == B { } else { }`, a statement, each test of one thing
    /// with `==`.
    pub(super) fn hint_chain(&mut self, mod_id: ModuleId, span: Span, cond: &Expr, then: &Block, rest: Option<&ElseBranch>, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) {
        let mut links = vec![(cond, then.stmts.len() == 1)];
        let mut rest = rest;
        while let Some(ElseBranch::ElseIf(Stmt { kind: StmtKind::If { cond, then_block, else_branch }, .. })) = rest {
            links.push((cond, then_block.stmts.len() == 1));
            rest = else_branch.as_deref();
        }
        let last = match rest {
            Some(ElseBranch::Block(b)) => Some(b.stmts.len() == 1),
            _ => None,
        };
        self.hint_links(mod_id, span, &links, last, scopes, type_subst);
    }

    /// The same for one that is a value.
    pub(super) fn hint_chain_value(&mut self, mod_id: ModuleId, e: &Expr, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) {
        let one = |e: &Expr| !matches!(e.kind, ExprKind::Block { .. });
        let (mut links, mut rest) = (Vec::new(), e);
        while let ExprKind::IfExpr { cond, then_expr, else_expr } = &rest.kind {
            links.push((&**cond, one(then_expr)));
            rest = else_expr;
        }
        self.hint_links(mod_id, e.span, &links, Some(one(rest)), scopes, type_subst);
    }

    /// `links` are the conditions, and whether what each leads to is one statement or value; `last` is
    /// that of the final `else`.
    fn hint_links(&mut self, mod_id: ModuleId, span: Span, links: &[(&Expr, bool)], last: Option<bool>, scopes: &mut Vec<HashMap<String, LocalVar>>, type_subst: &HashMap<String, Ty>) {
        let Some(lint) = self.hinting(mod_id, span, type_subst) else { return };
        if links.len() < 3 {
            return;
        }
        let mut first = Vec::new();
        any_of(links[0].0, &mut first);
        let ExprKind::Binary { op: BinaryOp::Eq, left, right, .. } = &first[0].kind else { return };
        'on: for on in [left, right] {
            if !same_plain(on, on) {
                continue;
            }
            let Some(ty) = lint.type_at(on.span).filter(|t| Self::matched_by_value(t) && *t.base() != Ty::Bool) else { continue };
            let mut out = Vec::new();
            let mut arms = Vec::new();
            for &(cond, one) in links {
                let (mut tests, mut words, mut values) = (Vec::new(), Vec::new(), Vec::new());
                any_of(cond, &mut tests);
                for t in tests {
                    let ExprKind::Binary { op: BinaryOp::Eq, left, right, .. } = &t.kind else { continue 'on };
                    let other = if same_plain(left, on) {
                        right
                    } else if same_plain(right, on) {
                        left
                    } else {
                        continue 'on;
                    };
                    let Some(word) = self.as_pattern(mod_id, other, &ty, scopes) else { continue 'on };
                    let Some(value) = self.constant_of(mod_id, other, &ty, scopes) else { continue 'on };
                    words.push(word);
                    values.push(value);
                }
                arms.push(TypedPattern::Or(values));
                out.push(Link { words, one });
            }
            // One value asked for twice, however it is written, is an arm that can never match: an error.
            arms.push(TypedPattern::Wildcard);
            let rows: Vec<_> = arms.iter().map(|p| (p, false, span)).collect();
            if self.check_cover(mod_id, &ty, &rows, false, span).is_err() {
                return;
            }
            lint.note(mod_id, Found::Chain { span, on: on.span, links: out, last });
            return;
        }
    }
}
