//! What a failed `assert` says of its condition, and what a test says of an error that reaches it.
//!
//! A condition is taken apart at `&&` and `||`, and each test in it keeps what it reads in
//! temporaries, so that every value is worked out once and is still there to show. In a program
//! `strata test` builds, `std.testreport` shows values of any type and the variables of the loops
//! around the `assert`; in any other, `std.assertion` shows numbers, `bool`, texts and plain choices.

use super::*;

/// A value a failure shows.
#[derive(Clone)]
struct Shown {
    /// Its text in the source; `None` for a literal, there only to be compared with the other side.
    name: Option<String>,
    /// Where it is kept: read again only once the condition has failed.
    value: TypedExpr,
    /// Compared with the one after it: long texts and arrays are shown from where the two differ.
    paired: bool,
}

/// An assert's condition, taken apart where a failure can say more.
#[derive(Clone)]
enum AssertPart {
    All(Vec<AssertPart>),
    Any(Vec<AssertPart>),
    Test(Box<AssertTest>),
}

/// One test of a condition: what keeps the values it reads, those worth showing, and the test.
#[derive(Clone)]
struct AssertTest {
    before: Vec<TypedStmt>,
    shown: Vec<Shown>,
    test: TypedExpr,
}

/// Where the check of an assert's condition goes once a part of it is known (`Sema::assert_flow`).
/// Each is reached at most once when the program runs, though a `Then` reached from both sides
/// of an earlier part is written out twice; `leaves` keeps that small.
#[derive(Clone)]
enum AssertNext {
    /// The condition holds.
    Pass,
    /// The condition fails: say so, with the values kept on the way.
    Fail,
    /// Check the part, then go on to the first place if it holds and the second if not.
    Then(Box<(AssertPart, AssertNext, AssertNext)>),
}

/// A condition as written: its text and the source offset that starts at, and whether the program
/// is a test's, whose failures say more.
#[derive(Clone, Copy)]
struct Written<'a> {
    text: Option<(&'a str, usize)>,
    in_tests: bool,
}

/// What an assert's failure says besides its values, and through what.
struct Told {
    head: String,
    message: Option<TypedExpr>,
    /// `std.assertion`'s functions.
    lines: HashMap<&'static str, FnId>,
    /// `std.testreport`'s `report`, in a test program.
    report: Option<FnId>,
    /// The variables of the loops around it, for `report`.
    loops: Vec<Shown>,
}

/// What `std.testreport` is told of a value, a digit before its name (`std/testreport.str`).
const COMPARED: u8 = 1;
const UNSHOWN: u8 = 2;
const OF_LOOP: u8 = 4;

/// The most bytes of a value copied to be shown; a larger one is shown where it is.
const COPIED: usize = 64;

impl AssertPart {
    fn test(before: Vec<TypedStmt>, shown: Vec<Shown>, test: TypedExpr) -> AssertPart {
        AssertPart::Test(Box::new(AssertTest { before, shown, test }))
    }

    /// A test with nothing to show.
    fn plain(test: TypedExpr) -> AssertPart {
        AssertPart::test(Vec::new(), Vec::new(), test)
    }

    /// How many tests it has.
    fn leaves(&self) -> usize {
        match self {
            AssertPart::All(parts) | AssertPart::Any(parts) => parts.iter().map(AssertPart::leaves).sum(),
            AssertPart::Test(_) => 1,
        }
    }

    /// Whether an `Any` is small enough to be checked a test at a time (`Sema::assert_flow`): nothing
    /// is written out twice in one that is tests alone, only its last failing.
    fn in_steps(&self) -> bool {
        let all_tests = matches!(self, AssertPart::Any(parts) if parts.iter().all(|p| matches!(p, AssertPart::Test(_))));
        self.leaves() <= if all_tests { 64 } else { 8 }
    }

    /// The part as the `bool` it checks.
    fn into_expr(self) -> TypedExpr {
        let join = |op: BinaryOp, parts: Vec<AssertPart>| {
            parts
                .into_iter()
                .map(AssertPart::into_expr)
                .reduce(|a, b| boolean(TypedExprKind::Binary { op, wrapping: false, line: 0, left: Box::new(a), right: Box::new(b) }))
                .expect("a chain has parts")
        };
        match self {
            AssertPart::All(parts) => join(BinaryOp::And, parts),
            AssertPart::Any(parts) => join(BinaryOp::Or, parts),
            AssertPart::Test(t) if t.before.is_empty() => t.test,
            AssertPart::Test(t) => boolean(TypedExprKind::Block { body: Box::new(TypedBlock::made(t.before)), value: Box::new(t.test) }),
        }
    }

    /// `!part`: its tests in the same order, each the other way round. A comparison is not turned
    /// into its opposite, which for a NaN is not the same.
    fn negated(self) -> AssertPart {
        let each = |parts: Vec<AssertPart>| parts.into_iter().map(AssertPart::negated).collect();
        match self {
            AssertPart::All(parts) => AssertPart::Any(each(parts)),
            AssertPart::Any(parts) => AssertPart::All(each(parts)),
            AssertPart::Test(mut t) => {
                t.test = not(t.test);
                AssertPart::Test(t)
            }
        }
    }
}

/// The part `at` of `text`, with the parentheses at either end that it has the other of: the span of
/// `(a + b) * c` begins at `a`, and that of `a * (b + c)` ends at `c`.
fn with_parentheses(text: &str, at: std::ops::Range<usize>) -> Option<&str> {
    let (mut open, mut lacking) = (0, 0);
    let mut quote = None;
    let mut bytes = text.get(at.clone())?.bytes();
    while let Some(b) = bytes.next() {
        match (quote, b) {
            (Some(_), b'\\') => {
                bytes.next();
            }
            (Some(q), _) if b == q => quote = None,
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'(') => open += 1,
            (None, b')') if open == 0 => lacking += 1,
            (None, b')') => open -= 1,
            _ => {}
        }
    }
    let (mut before, mut after) = (&text[..at.start], &text[at.end..]);
    for _ in 0..lacking {
        before = before.trim_end().strip_suffix('(')?;
    }
    for _ in 0..open {
        after = after.trim_start().strip_prefix(')')?;
    }
    text.get(before.len()..text.len() - after.len())
}

impl Written<'_> {
    /// The text of `e` on one line, or `fallback` where the source is not known.
    fn text_of(&self, e: &Expr, fallback: &str) -> String {
        self.text
            .and_then(|(text, start)| with_parentheses(text, e.span.start().checked_sub(start)?..e.span.end().checked_sub(start)?))
            .map(one_line)
            .unwrap_or_else(|| fallback.to_string())
    }

    /// The name `e`, checked as `typed`, is shown by: none for a literal.
    fn name_of(&self, e: &Expr, typed: &TypedExpr, fallback: &str) -> Option<String> {
        (!is_literal(e, typed)).then(|| self.text_of(e, fallback))
    }
}

fn boolean(kind: TypedExprKind) -> TypedExpr {
    TypedExpr { ty: Ty::Bool, kind, at: NOWHERE }
}

fn not(e: TypedExpr) -> TypedExpr {
    boolean(TypedExprKind::Unary { op: UnaryOp::Not, expr: Box::new(e) })
}

fn text(s: &str) -> TypedExpr {
    TypedExpr { ty: Ty::str_ty(), kind: TypedExprKind::Str(byte_text(s)), at: NOWHERE }
}

fn call(fn_id: FnId, args: Vec<TypedExpr>) -> TypedStmt {
    TypedStmt::Expr(TypedExpr { ty: Ty::Void, kind: TypedExprKind::Call { fn_id, args }, at: NOWHERE })
}

/// Whether an operand is written as a literal, which a failure need not repeat: a number, a text, a
/// variant that carries nothing, an array or a tuple of these.
fn is_literal(e: &Expr, typed: &TypedExpr) -> bool {
    fn plain(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Char(_) | ExprKind::Str(_) | ExprKind::Null => true,
            ExprKind::Unary { op: UnaryOp::Neg, expr } => plain(expr),
            ExprKind::ArrayLit(items) | ExprKind::TupleLit(items) => items.iter().all(plain),
            ExprKind::ArrayRepeat { val, .. } => plain(val),
            _ => false,
        }
    }
    plain(e) || matches!(e.kind, ExprKind::Field { .. }) && matches!(&typed.kind, TypedExprKind::UnionLit { payloads, .. } if payloads.is_empty())
}

/// Two texts, or two arrays or slices: where they differ is worth finding when one is long.
fn has_places(ty: &Ty) -> bool {
    matches!(ty.base(), Ty::Slice(_) | Ty::Array { .. })
}

/// Whether `e` is `&left` or `&right` of a comparison, as `Sema::equality_call` hands it on.
fn is_side(e: &TypedExpr) -> bool {
    match &e.kind {
        TypedExprKind::Cast { expr, .. } => is_side(expr),
        TypedExprKind::AddrOf(_) => matches!(e.ty, Ty::Ptr(_)),
        _ => false,
    }
}

impl Sema<'_> {
    /// The statements an assert becomes. `message` is what follows its condition.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_assert(
        &mut self,
        mod_id: ModuleId,
        span: Span,
        (cond, message, written): (&Expr, &[Expr], Option<(&str, usize)>),
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedStmt, Diagnostic> {
        let tc = self.check_expr(mod_id, cond, Some(&Ty::Bool), scopes, ret_ty, type_subst)?;
        if tc.ty != Ty::Bool {
            return Err(self.err(mod_id, cond.span, format!("assert(...) condition must be bool, found {}", self.types.display_ty(&tc.ty))));
        }
        let at = self.file_and_line(mod_id, span);
        let head = match written {
            Some((text, _)) => format!("{at}: assert({}) failed\n", one_line(text)),
            None => format!("{at}: assert failed\n"),
        };
        // The message is written only when the condition is false, so it is checked
        // before the condition narrows anything.
        let message = if message.is_empty() { None } else { Some(self.assert_message(mod_id, message, scopes, ret_ty, type_subst)?) };
        // A failed assert stops the program, so what follows runs only when the
        // condition held: `assert(p != null)` narrows `p` like `if p == null { panic }`.
        self.assume(mod_id, cond, true, scopes);
        let Some(lines) = self.assert_helper(mod_id) else {
            // A module of `std`: the plain message.
            if message.is_some() {
                return Err(self.err(mod_id, span, "an assert with a message needs `std.assertion`, which a module of `std` does not import".to_string()));
            }
            return Ok(TypedStmt::Assert { cond: tc, fail_msg: head, explain: Vec::new() });
        };
        let report = self.test_report(mod_id, "report");
        if report.is_some() {
            self.reflect_types(mod_id, span)?;
        }
        let loops = if report.is_some() { self.loops_around(scopes) } else { Vec::new() };
        let part = self.assert_part(cond, tc, Written { text: written, in_tests: report.is_some() });
        let stmts = self.explain_assert(part, &Told { head, message, lines, report, loops });
        Ok(TypedStmt::Block(TypedBlock::made(stmts)))
    }

    /// `file:line` as a stopped program names a place: the file's name only, since a program does
    /// not carry the folders of the machine that built it.
    pub(super) fn file_and_line(&self, mod_id: ModuleId, span: Span) -> String {
        let file = &self.mod_envs[mod_id].file_name;
        let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
        format!("{file}:{}", span.line())
    }

    /// The functions of `std.assertion` this module's asserts call, when it imports it (every
    /// module outside `std` does).
    fn assert_helper(&self, mod_id: ModuleId) -> Option<HashMap<&'static str, FnId>> {
        let m = *self.mod_envs[mod_id].imports.get(crate::module::ASSERT_ALIAS)?;
        let mut fns = HashMap::default();
        for name in ["begin", "int", "uint", "boolean", "float", "text", "word", "none", "end_message", "stop"] {
            match self.mod_envs[m].symbols.get(name) {
                Some(Symbol::Fn(id)) => fns.insert(name, *id),
                _ => return None,
            };
        }
        Some(fns)
    }

    /// A function of `std.testreport`, for a module of a test program that imports it.
    fn test_report(&self, mod_id: ModuleId, name: &str) -> Option<FnId> {
        let m = *self.mod_envs[mod_id].imports.get(crate::module::TEST_REPORT_ALIAS)?;
        match self.mod_envs[m].symbols.get(name) {
            Some(Symbol::Fn(id)) => Some(*id),
            _ => None,
        }
    }

    /// `std.testreport`'s `error` and `end_of_test`, when this is a test program whose tests have an
    /// `assert` or a `try`.
    pub(super) fn test_error(&self) -> Option<(FnId, FnId)> {
        let tests = self.program.entry_id;
        self.test_report(tests, "error").zip(self.test_report(tests, "end_of_test"))
    }

    /// An assert's message, `fmt.write(<standard error>, format, args...)`: the format checked
    /// as `std.fmt` checks every one.
    fn assert_message(
        &mut self,
        mod_id: ModuleId,
        message: &[Expr],
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        let span = message[0].span;
        let fmt = self.mod_envs[mod_id].imports.iter().find(|(_, m)| self.mod_envs[**m].name == "std.fmt").map(|(alias, _)| alias.clone());
        let Some(fmt) = fmt else {
            return Err(self.err(mod_id, span, "an assert's message is formatted by `std.fmt`: add `use std.fmt`".to_string()));
        };
        let field = |base: &str, name: &str| Expr {
            kind: ExprKind::Field { base: Box::new(Expr { kind: ExprKind::Ident(base.to_string()), span }), name: name.to_string() },
            span,
        };
        let out = Expr { kind: ExprKind::Call { callee: Box::new(field(crate::module::ASSERT_ALIAS, "out")), type_args: Vec::new(), args: Vec::new() }, span };
        let mut args = vec![out];
        args.extend(message.iter().cloned());
        let call = Expr { kind: ExprKind::Call { callee: Box::new(field(&fmt, "write")), type_args: Vec::new(), args }, span };
        let known = self.narrowed.len();
        let told = self.check_expr(mod_id, &call, None, scopes, ret_ty, type_subst);
        self.narrowed.truncate(known);
        told
    }

    /// `value` kept in a temporary by a statement added to `before`: what reads it again.
    fn keep(&mut self, value: TypedExpr, before: &mut Vec<TypedStmt>) -> TypedExpr {
        let temp = format!("$a{}", self.assert_temps);
        self.assert_temps += 1;
        let ty = value.ty.clone();
        before.push(TypedStmt::Let { name: temp.clone(), ty: ty.clone(), init: value, fixed: false });
        TypedExpr { ty, kind: TypedExprKind::Local(temp), at: NOWHERE }
    }

    /// Take an assert's condition apart, its written form beside its typed one.
    fn assert_part(&mut self, ast: &Expr, typed: TypedExpr, w: Written) -> AssertPart {
        match (&ast.kind, typed.kind) {
            (ExprKind::Unary { op: UnaryOp::Not, expr: inner }, TypedExprKind::Unary { op: UnaryOp::Not, expr }) if w.in_tests => {
                self.assert_part(inner, *expr, w).negated()
            }
            (ExprKind::Call { callee, args, .. }, kind) if w.in_tests => self.call_part(callee, args, kind, w),
            (ExprKind::Binary { op, left, right, .. }, kind) => self.binary_part((*op, left, right), kind, w),
            (_, kind) => AssertPart::plain(boolean(kind)),
        }
    }

    /// A condition with an operator between `left` and `right`, checked as `kind`.
    fn binary_part(&mut self, (op, left, right): (BinaryOp, &Expr, &Expr), kind: TypedExprKind, w: Written) -> AssertPart {
        // `x == null` and `x != null` are typed as whether `x` holds a value.
        if matches!(op, BinaryOp::Eq | BinaryOp::Ne) && (matches!(right.kind, ExprKind::Null) || matches!(left.kind, ExprKind::Null)) {
            let other = if matches!(right.kind, ExprKind::Null) { left } else { right };
            let absent = matches!(&kind, TypedExprKind::Unary { op: UnaryOp::Not, expr } if matches!(expr.kind, TypedExprKind::OptHas(_)));
            let value = match kind {
                TypedExprKind::OptHas(inner) => *inner,
                TypedExprKind::Unary { expr, .. } if absent => {
                    let TypedExprKind::OptHas(inner) = expr.kind else { unreachable!("as was seen") };
                    *inner
                }
                kind => return AssertPart::plain(boolean(kind)),
            };
            let mut before = Vec::new();
            let value = self.keep(value, &mut before);
            let has = boolean(TypedExprKind::OptHas(Box::new(value.clone())));
            let shown = Shown { name: Some(w.text_of(other, "value")), value, paired: false };
            return AssertPart::test(before, vec![shown], if absent { not(has) } else { has });
        }
        match kind {
            TypedExprKind::Binary { op: top @ (BinaryOp::And | BinaryOp::Or), left: tl, right: tr, .. } if top == op => {
                let mut parts = Vec::new();
                for (e, t) in [(left, *tl), (right, *tr)] {
                    match self.assert_part(e, t, w) {
                        AssertPart::All(inner) if top == BinaryOp::And => parts.extend(inner),
                        AssertPart::Any(inner) if top == BinaryOp::Or => parts.extend(inner),
                        part => parts.push(part),
                    }
                }
                if top == BinaryOp::And { AssertPart::All(parts) } else { AssertPart::Any(parts) }
            }
            TypedExprKind::Binary { op: top @ (BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge), wrapping, line, left: tl, right: tr }
                if top == op =>
            {
                let names = [w.name_of(left, &tl, "left"), w.name_of(right, &tr, "right")];
                let mut before = Vec::new();
                let sides = [self.keep(*tl, &mut before), self.keep(*tr, &mut before)];
                let shown = pair(names, sides.clone());
                let [l, r] = sides.map(Box::new);
                AssertPart::test(before, shown, boolean(TypedExprKind::Binary { op, wrapping, line, left: l, right: r }))
            }
            kind if matches!(op, BinaryOp::Eq | BinaryOp::Ne) => self.equality_part((left, right), boolean(kind), w),
            kind => AssertPart::plain(boolean(kind)),
        }
    }

    /// `==` or `!=` on texts, records, arrays and choices that carry something, as `Sema::same_bytes`
    /// and `Sema::equality_call` made it: a call on the two, or a test of each number or word in a
    /// block that first keeps the two, and in front of either a copy of the left one.
    fn equality_part(&mut self, (left, right): (&Expr, &Expr), typed: TypedExpr, w: Written) -> AssertPart {
        let (mut before, inner) = match typed.kind {
            TypedExprKind::Block { body, value } => (body.stmts, *value),
            kind => (Vec::new(), boolean(kind)),
        };
        let (negated, mut inner) = match inner.kind {
            TypedExprKind::Unary { op: UnaryOp::Not, expr } => (true, *expr),
            kind => (false, boolean(kind)),
        };
        let mut shown = Vec::new();
        // A choice beside a variant that carries nothing is a `match` for that variant.
        if before.is_empty()
            && let TypedExprKind::MatchExpr { scrutinee, arms } = &mut inner.kind
            && let Ty::Union(uid) = scrutinee.ty
            && let [TypedArm { pattern: TypedPattern::Variant { tag, .. }, .. }, _] = &arms[..]
        {
            let is_variant = |e: &Expr| matches!(&e.kind, ExprKind::Field { name, .. } if self.types.unions[uid].variants.iter().any(|v| v.tag == *tag && v.name == *name));
            let name = if is_variant(right) { w.text_of(left, "left") } else { w.text_of(right, "right") };
            let taken = std::mem::replace(&mut **scrutinee, boolean(TypedExprKind::Bool(false)));
            **scrutinee = self.keep(taken, &mut before);
            shown.push(Shown { name: Some(name), value: (**scrutinee).clone(), paired: false });
            return AssertPart::test(before, shown, if negated { not(inner) } else { inner });
        }
        let local = |s: &TypedStmt| match s {
            TypedStmt::Let { name, ty, .. } => Some(TypedExpr { ty: ty.clone(), kind: TypedExprKind::Local(name.clone()), at: NOWHERE }),
            _ => None,
        };
        let is_run = |ty: &Ty| ty.run_of().is_some() && ty.is_byte_run();
        // What `p`, the address of a side, points at.
        let there = |p: TypedExpr| match p.ty.clone() {
            Ty::Ptr(to) => TypedExpr { ty: *to, kind: TypedExprKind::Deref(Box::new(p)), at: NOWHERE },
            _ => p,
        };
        if let TypedExprKind::Call { args, .. } = &mut inner.kind
            && args.len() == 2
            && (args.iter().all(is_side) || args.iter().all(|a| is_run(&a.ty)))
        {
            let mut sides = Vec::new();
            let mut names = Vec::new();
            for (arg, (e, fallback)) in args.iter_mut().zip([(left, "left"), (right, "right")]) {
                // The address before it was made a `*u8`, or the text itself.
                let place = match &mut arg.kind {
                    TypedExprKind::Cast { expr, .. } => &mut **expr,
                    _ => arg,
                };
                let value = match &place.kind {
                    TypedExprKind::AddrOf(value) => value,
                    _ => &*place,
                };
                names.push(w.name_of(e, value, fallback));
                let taken = std::mem::replace(place, boolean(TypedExprKind::Bool(false)));
                *place = self.keep(taken, &mut before);
                sides.push(there(place.clone()));
            }
            if let (Ok(names), Ok(sides)) = (<[_; 2]>::try_from(names), <[_; 2]>::try_from(sides)) {
                shown = pair(names, sides);
            }
        } else if let [.., TypedStmt::Let { init: a, .. }, TypedStmt::Let { init: b, .. }] = &before[..]
            && let (TypedExprKind::AddrOf(l), TypedExprKind::AddrOf(r)) = (&a.kind, &b.kind)
        {
            let names = [w.name_of(left, l, "left"), w.name_of(right, r, "right")];
            if let [.., a, b] = &before[..]
                && let (Some(a), Some(b)) = (local(a), local(b))
            {
                shown = pair(names, [there(a), there(b)]);
            }
        } else if let [only] = &before[..]
            && let Some(kept) = local(only).filter(|kept| is_run(&kept.ty))
        {
            // Two literals are in the assert's own text.
            if let (ExprKind::Str(_), ExprKind::Str(_)) = (&left.kind, &right.kind) {
                return AssertPart::test(before, shown, if negated { not(inner) } else { inner });
            }
            // Beside a literal: the one that is not is kept.
            let (name, literal) = match (&left.kind, &right.kind) {
                (ExprKind::Str(s), _) => (w.text_of(right, "right"), Some(s)),
                (_, ExprKind::Str(s)) => (w.text_of(left, "left"), Some(s)),
                _ => (w.text_of(left, "left"), None),
            };
            let literal = literal.map(|s| TypedExpr { ty: kept.ty.clone(), kind: TypedExprKind::Str(s.clone()), at: NOWHERE });
            shown.push(Shown { name: Some(name), value: kept, paired: literal.is_some() });
            shown.extend(literal.map(|value| Shown { name: None, value, paired: false }));
        }
        AssertPart::test(before, shown, if negated { not(inner) } else { inner })
    }

    /// A call that gives a `bool`: its arguments, and before them what a method is called on.
    fn call_part(&mut self, callee: &Expr, written: &[Expr], mut kind: TypedExprKind, w: Written) -> AssertPart {
        let mut before = Vec::new();
        // What the call reads before its arguments is worked out before them here too.
        match &mut kind {
            TypedExprKind::Call { .. } => {}
            TypedExprKind::InterfaceCall { receiver: first, .. } | TypedExprKind::CallIndirect { callee: first, .. } => {
                let taken = std::mem::replace(&mut **first, boolean(TypedExprKind::Bool(false)));
                **first = self.keep(taken, &mut before);
            }
            _ => return AssertPart::plain(boolean(kind)),
        }
        let is_method = matches!(kind, TypedExprKind::Call { .. });
        let (TypedExprKind::Call { args, .. } | TypedExprKind::InterfaceCall { args, .. } | TypedExprKind::CallIndirect { args, .. }) = &mut kind else {
            unreachable!("one of the three, as was seen")
        };
        let receiver = match &callee.kind {
            ExprKind::Field { base, .. } if is_method && args.len() == written.len() + 1 => Some(&**base),
            _ if args.len() == written.len() => None,
            // Not one for one, as where the last are gathered in a slice: the call is left as it is.
            _ => return AssertPart::test(before, Vec::new(), boolean(kind)),
        };
        let mut shown = Vec::new();
        for (i, (e, arg)) in receiver.into_iter().chain(written).zip(args.iter_mut()).enumerate() {
            let Some(name) = w.name_of(e, arg, "argument") else { continue };
            let taken = std::mem::replace(arg, boolean(TypedExprKind::Bool(false)));
            // A method that takes a pointer is given the address of what it is called on, which is
            // what is shown; a pointer the program wrote is not.
            let called_on = i == 0 && receiver.is_some() && matches!(taken.kind, TypedExprKind::AddrOf(_)) && !matches!(e.kind, ExprKind::AddrOf(_));
            *arg = self.keep(taken, &mut before);
            let value = match &arg.ty {
                Ty::Ptr(to) if called_on => TypedExpr { ty: (**to).clone(), kind: TypedExprKind::Deref(Box::new(arg.clone())), at: NOWHERE },
                _ => arg.clone(),
            };
            shown.push(Shown { name: Some(name), value, paired: false });
        }
        AssertPart::test(before, shown, boolean(kind))
    }

    /// The statements an assert becomes: each test's operands in temporaries, so each is
    /// worked out once, then the check, which on failure says what was compared.
    fn explain_assert(&mut self, part: AssertPart, told: &Told) -> Vec<TypedStmt> {
        match part {
            // `a && b` fails at its first false part, which is the one to show.
            AssertPart::All(parts) => parts.into_iter().flat_map(|p| self.explain_assert(p, told)).collect(),
            any @ AssertPart::Any(_) if any.in_steps() => self.assert_flow(any, AssertNext::Pass, AssertNext::Fail, Vec::new(), told),
            any @ AssertPart::Any(_) => vec![self.assert_stmt(any.into_expr(), Vec::new(), told)],
            AssertPart::Test(t) => {
                let mut stmts = t.before;
                stmts.push(self.assert_stmt(t.test, t.shown, told));
                stmts
            }
        }
    }

    fn assert_stmt(&mut self, cond: TypedExpr, shown: Vec<Shown>, told: &Told) -> TypedStmt {
        TypedStmt::Assert { cond, fail_msg: told.head.clone(), explain: self.assert_failure(shown, told) }
    }

    /// A condition with `||` in it, checked one test at a time as `&&` and `||` would, each
    /// going on to `if_true` or `if_false`. A false part's values are kept to show, since with
    /// `||` every false part was needed for the failure; a true part's are dropped, since a true
    /// part of `&&` explains nothing. `shown` is what was kept on the way here.
    fn assert_flow(&mut self, part: AssertPart, if_true: AssertNext, if_false: AssertNext, shown: Vec<Shown>, told: &Told) -> Vec<TypedStmt> {
        match part {
            AssertPart::All(mut parts) | AssertPart::Any(mut parts) if parts.len() == 1 => {
                let only = parts.pop().expect("one part");
                self.assert_flow(only, if_true, if_false, shown, told)
            }
            AssertPart::All(mut parts) => {
                let first = parts.remove(0);
                let next = AssertNext::Then(Box::new((AssertPart::All(parts), if_true, if_false.clone())));
                self.assert_flow(first, next, if_false, shown, told)
            }
            AssertPart::Any(mut parts) => {
                let first = parts.remove(0);
                let next = AssertNext::Then(Box::new((AssertPart::Any(parts), if_true.clone(), if_false)));
                self.assert_flow(first, if_true, next, shown, told)
            }
            AssertPart::Test(t) => {
                let AssertTest { before: mut stmts, shown: new, test } = *t;
                let mut kept = shown.clone();
                kept.extend(new);
                let then_block = TypedBlock::made(self.assert_go(if_true, shown, told));
                let else_block = Some(TypedBlock::made(self.assert_go(if_false, kept, told)));
                stmts.push(TypedStmt::If { cond: Box::new(test), then_block, else_block });
                stmts
            }
        }
    }

    /// The statements for going on to `next`, with `shown` the values kept so far.
    fn assert_go(&mut self, next: AssertNext, shown: Vec<Shown>, told: &Told) -> Vec<TypedStmt> {
        match next {
            AssertNext::Pass => Vec::new(),
            AssertNext::Fail => vec![self.assert_stmt(boolean(TypedExprKind::Bool(false)), shown, told)],
            AssertNext::Then(then) => {
                let (part, if_true, if_false) = *then;
                self.assert_flow(part, if_true, if_false, shown, told)
            }
        }
    }

    /// What a failed assert does: says where it is, shows each value it compared, writes its
    /// message, and stops.
    fn assert_failure(&mut self, shown: Vec<Shown>, told: &Told) -> Vec<TypedStmt> {
        let mut stmts = match told.report {
            Some(report) if shown.iter().chain(&told.loops).any(|one| one.name.is_some() && self.can_show(&one.value.ty)) => {
                let values = shown.into_iter().chain(told.loops.iter().cloned()).collect();
                self.report(report, &told.head, values, told.loops.len())
            }
            Some(_) => vec![call(told.lines["begin"], vec![text(&told.head)])],
            None => self.value_lines(shown, told),
        };
        if let Some(message) = &told.message {
            stmts.push(TypedStmt::Expr(message.clone()));
            stmts.push(call(told.lines["end_message"], Vec::new()));
        }
        stmts.push(call(told.lines["stop"], Vec::new()));
        stmts
    }

    /// The first line and a line for each value, through `std.assertion`: the names padded so the
    /// values line up.
    fn value_lines(&mut self, shown: Vec<Shown>, told: &Told) -> Vec<TypedStmt> {
        // A choice is shown by its variant's name, which its own function gives.
        for one in &shown {
            let mut ty = one.value.ty.base();
            while let Ty::Optional(inner) = ty {
                ty = inner.base();
            }
            if let Ty::Union(uid) = ty
                && self.is_plain_choice(*uid)
            {
                let _ = self.choice_word(*uid, false, one.value.clone());
            }
        }
        let words: HashMap<UnionId, FnId> = self.choice_word_fns.iter().filter(|((_, text), _)| !text).map(|(&(uid, _), &f)| (uid, f)).collect();
        // A name shown already is not shown again (`x < 0 || x > 10`), unless it calls something,
        // whose second value may differ.
        let mut seen = HashSet::default();
        // Only values of a type that can be written are shown, and only they set the width.
        let shown: Vec<(String, TypedExpr)> = shown
            .into_iter()
            .filter_map(|one| one.name.map(|name| (name, one.value)))
            .filter(|(name, _)| name.contains('(') || seen.insert(name.clone()))
            .filter(|(_, value)| show_value(&told.lines, &words, "", value.clone()).is_some())
            .collect();
        let width = shown.iter().map(|(name, _)| name.chars().count()).max().unwrap_or(0) + 1;
        let mut stmts = vec![call(told.lines["begin"], vec![text(&told.head)])];
        for (name, value) in shown {
            let label = format!("{:<width$} ", format!("{name}:"));
            stmts.extend(show_value(&told.lines, &words, &label, value));
        }
        stmts
    }

    /// The call of `std.testreport`'s `report` or `error` that says `head` and shows `values`, the
    /// last `loops` of them the variables of the loops around it.
    fn report(&mut self, to: FnId, head: &str, values: Vec<Shown>, loops: usize) -> Vec<TypedStmt> {
        let named = values.len() - loops;
        let mut seen = HashSet::default();
        let mut told: Vec<(u8, String, TypedExpr)> = Vec::new();
        // Whether the one before is compared with this one.
        let mut second = false;
        for (i, one) in values.into_iter().enumerate() {
            let paired = one.paired;
            // Both sides of a comparison have one type, so both are left out or neither.
            if !self.can_show(&one.value.ty) {
                continue;
            }
            // A name shown already is not shown again, unless it calls something, whose second
            // value may differ.
            let name = one.name.filter(|name| (i < named && name.contains('(')) || seen.insert(name.clone()));
            let flags = if paired { COMPARED } else { 0 } | if name.is_none() { UNSHOWN } else { 0 } | if i >= named { OF_LOOP } else { 0 };
            if name.is_some() || paired || second {
                told.push((flags, name.unwrap_or_default(), one.value));
            }
            second = paired;
        }
        // An error that is a pointer has nothing to show; the list still has an item.
        if told.is_empty() {
            told.push((UNSHOWN, String::new(), TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(0), at: NOWHERE }));
        }
        let Some(any) = self.any_record(to) else { return Vec::new() };
        let mut stmts = Vec::new();
        let what: String = told.iter().map(|(flags, name, _)| format!("{flags}{name}\n")).collect();
        let list = told.into_iter().map(|(_, _, value)| self.any_of(any, value, &mut stmts)).collect::<Vec<_>>();
        let any_ty = Ty::Struct(any);
        let slice = Ty::Slice(Box::new(any_ty.clone()));
        let ty = Ty::Array { elem: Box::new(any_ty), len: list.len() };
        let list = self.keep(TypedExpr { ty, kind: TypedExprKind::ArrayLit(list), at: NOWHERE }, &mut stmts);
        let values = TypedExpr { ty: slice, kind: TypedExprKind::SliceExpr { base: Box::new(list), start: None, end: None }, at: NOWHERE };
        stmts.push(call(to, vec![text(head), text(&what), values]));
        stmts
    }

    /// `std.reflect`'s `Any`, as the function `to` takes a slice of them.
    fn any_record(&self, to: FnId) -> Option<StructId> {
        match self.fn_sigs[to].0.last() {
            Some(Ty::Slice(item)) => match **item {
                Ty::Struct(id) => Some(id),
                _ => None,
            },
            _ => None,
        }
    }

    /// `value` as a `reflect.Any`: its address and its type's description. A small one is copied
    /// first, here where the test has failed already, so that no address is taken of what the test
    /// itself uses, which would keep it out of the registers.
    fn any_of(&mut self, any: StructId, value: TypedExpr, stmts: &mut Vec<TypedStmt>) -> TypedExpr {
        let ty = value.ty.clone();
        let to = Ty::Ptr(Box::new(ty.clone()));
        let address = match value.kind {
            TypedExprKind::Deref(p) => *p,
            kind => {
                let value = TypedExpr { ty: ty.clone(), kind, at: NOWHERE };
                let is_kept = matches!(value.kind, TypedExprKind::Local(_));
                let there = if is_kept && self.types.size_of(&ty) > COPIED { value } else { self.keep(value, stmts) };
                TypedExpr { ty: to, kind: TypedExprKind::AddrOf(Box::new(there)), at: NOWHERE }
            }
        };
        let fields = self.types.structs[any]
            .fields
            .iter()
            .map(|f| {
                let kind = match f.name.as_str() {
                    "ptr" => TypedExprKind::Cast { expr: Box::new(address.clone()), target_ty: f.ty.clone() },
                    _ => TypedExprKind::TypeInfo(ty.clone()),
                };
                (f.offset, TypedExpr { ty: f.ty.clone(), kind, at: NOWHERE })
            })
            .collect();
        TypedExpr { ty: Ty::Struct(any), kind: TypedExprKind::StructLit { struct_id: any, fields }, at: NOWHERE }
    }

    /// Whether a value of the type says anything where it is shown: a pointer's address does not,
    /// and what it points at may be gone. (Of a `?*T`, that it is null is said.)
    fn can_show(&self, ty: &Ty) -> bool {
        match ty.base() {
            Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. } | Ty::Interface(_) | Ty::Void => false,
            // Values of any type gathered for a call, whose descriptions are not worth reading.
            Ty::Struct(id) => self.types.structs[*id].name != "Any" || self.reflect.is_none(),
            Ty::Slice(item) | Ty::Array { elem: item, .. } if matches!(item.base(), Ty::Struct(_)) => self.can_show(item),
            _ => true,
        }
    }

    /// The variables of the loops around this place that it can see, outermost first.
    fn loops_around(&self, scopes: &[HashMap<String, LocalVar>]) -> Vec<Shown> {
        self.loop_vars
            .iter()
            .filter_map(|(name, depth)| {
                // One that a name declared inside hides is not seen.
                let at = scopes.iter().rposition(|s| s.contains_key(name)).filter(|at| at == depth)?;
                let value = TypedExpr { ty: scopes[at][name].ty.clone(), kind: TypedExprKind::Local(name.clone()), at: NOWHERE };
                Some(Shown { name: Some(name.clone()), value, paired: false })
            })
            .collect()
    }

    /// Note a variable a loop declares in the innermost scope, for what fails inside it to show.
    pub(super) fn note_loop_var(&mut self, name: &str, scopes: &[HashMap<String, LocalVar>]) {
        self.loop_vars.push((name.to_string(), scopes.len() - 1));
    }

    /// `try e` in a test, `e` checked as `ti`, a `T ! E`: an error fails the test, saying where and
    /// what it was, and the test returns, running its deferred statements.
    pub(super) fn try_in_test(&mut self, mod_id: ModuleId, span: Span, ti: TypedExpr, scopes: &[HashMap<String, LocalVar>]) -> Result<TypedExpr, Diagnostic> {
        let Ty::ErrorUnion { ok, err } = ti.ty.clone() else { unreachable!("the caller has seen that it may fail") };
        let source = self.program.modules[mod_id].source.as_deref();
        let what = source.and_then(|s| s.get(span.start()..span.end())).map_or_else(|| "try".to_string(), one_line);
        let head = format!("{}: {what} failed\n", self.file_and_line(mod_id, span));
        let name = self.equality_temp();
        let handler = match self.test_report(mod_id, "error") {
            Some(error) => {
                self.reflect_types(mod_id, span)?;
                let mut values = vec![Shown { name: Some("the error".to_string()), value: TypedExpr { ty: (*err).clone(), kind: TypedExprKind::Local(name.clone()), at: NOWHERE }, paired: false }];
                let loops = self.loops_around(scopes);
                let count = loops.len();
                values.extend(loops);
                let mut stmts = self.report(error, &head, values, count);
                stmts.push(TypedStmt::Return(None));
                stmts
            }
            // Only checked, not run: `strata check`, `strata lint` and the editor.
            None => vec![TypedStmt::Panic { msg: None, text: head }],
        };
        Ok(TypedExpr {
            ty: *ok,
            kind: TypedExprKind::Catch { expr: Box::new(ti), err_binding: Some(Box::new((name, *err))), handler: Box::new(TypedBlock::made(handler)) },
            at: NOWHERE,
        })
    }

    /// Whether `e`, a statement, is written as a call of `std.testing`'s `skip`, which ends the test
    /// there as a `panic` does.
    pub(super) fn is_skip(&self, mod_id: ModuleId, e: &Expr) -> bool {
        self.skip_named(mod_id, e).is_some()
    }

    /// `std.testing`'s `skip`, if `e` is written as a call of it.
    pub(super) fn skip_named(&self, mod_id: ModuleId, e: &Expr) -> Option<FnId> {
        let ExprKind::Call { callee, .. } = &e.kind else { return None };
        let env = &self.mod_envs[mod_id];
        let found = match &callee.kind {
            ExprKind::Field { base, name } if name == "skip" => match &base.kind {
                ExprKind::Ident(alias) => self.mod_envs[*env.imports.get(alias)?].symbols.get("skip"),
                _ => None,
            },
            ExprKind::Ident(name) if name == "skip" => env.symbols.get("skip"),
            _ => None,
        };
        let Some(Symbol::Fn(id)) = found else { return None };
        let testing = self.mod_envs.iter().find(|m| m.name == "std.testing")?;
        matches!(testing.symbols.get("skip"), Some(Symbol::Fn(skip)) if skip == id).then_some(*id)
    }
}

/// The two sides of a comparison, to show beside one another.
fn pair(names: [Option<String>; 2], sides: [TypedExpr; 2]) -> Vec<Shown> {
    let paired = has_places(&sides[0].ty);
    let [a, b] = names;
    let [l, r] = sides;
    vec![Shown { name: a, value: l, paired }, Shown { name: b, value: r, paired: false }]
}

/// The call that shows one value, for the types `std.assertion` can write: numbers, `bool`, `str`,
/// a choice whose variants carry nothing (by its variant's name, which `words` gives), and a `?T` of
/// one; `None` for others, such as a pointer or a record.
fn show_value(h: &HashMap<&'static str, FnId>, words: &HashMap<UnionId, FnId>, label: &str, value: TypedExpr) -> Option<TypedStmt> {
    let line = |f: &str, args: Vec<TypedExpr>| call(h[f], args);
    let name = text(label);
    let cast = |e: TypedExpr, ty: Ty| if e.ty == ty { e } else { TypedExpr { ty: ty.clone(), kind: TypedExprKind::Cast { expr: Box::new(e), target_ty: ty }, at: NOWHERE } };
    let ty = value.ty.clone();
    Some(match ty {
        t if t.run_of().is_some() && t.is_byte_run() => line("text", vec![name, value]),
        Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 => line("int", vec![name, cast(value, Ty::I64)]),
        Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 => line("uint", vec![name, cast(value, Ty::U64)]),
        Ty::Bool => line("boolean", vec![name, value]),
        Ty::F32 | Ty::F64 => line("float", vec![name, cast(value, Ty::F64)]),
        Ty::Distinct(_, base) => return show_value(h, words, label, TypedExpr { ty: (*base).clone(), kind: value.kind, at: NOWHERE }),
        Ty::Union(uid) if words.contains_key(&uid) => {
            let variant = TypedExpr { ty: Ty::str_ty(), kind: TypedExprKind::Call { fn_id: words[&uid], args: vec![choice_tag(value)] }, at: NOWHERE };
            line("word", vec![name, variant])
        }
        // A pointer's address says little: only that it is null.
        Ty::Optional(inner) if matches!(*inner, Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. }) => {
            let has = boolean(TypedExprKind::OptHas(Box::new(value)));
            TypedStmt::If { cond: Box::new(has), then_block: TypedBlock::made(Vec::new()), else_block: Some(TypedBlock::made(vec![line("none", vec![name])])) }
        }
        Ty::Optional(inner) => {
            let has = boolean(TypedExprKind::OptHas(Box::new(value.clone())));
            let inner_value = TypedExpr { ty: (*inner).clone(), kind: TypedExprKind::OptValue(Box::new(value)), at: NOWHERE };
            let shown = show_value(h, words, label, inner_value)?;
            TypedStmt::If { cond: Box::new(has), then_block: TypedBlock::made(vec![shown]), else_block: Some(TypedBlock::made(vec![line("none", vec![name])])) }
        }
        _ => return None,
    })
}
