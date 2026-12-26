//! `static` (REFERENCE.md §12; M328): what can be seen without running the program, in its own files
//! (not `std`'s or the shipped kits'), from the compiler's checked program.
//!
//! Findings: a value of a must-free type made in a function and dropped on some path without its
//! release (a type is must-free when it has a `free`, `destroy` or `uninit` method taking only
//! itself, or a `close` and none of those: what `std` and the kits name their releases); a record
//! holding a `sync.Mutex` copied out of a place by value; a `panic` or `unreachable` a
//! test declared `expects panic` shows the program's code reaches on the input it gives (an error
//! the caller could handle would serve better). Hints: a module-level `var` written in code a thread
//! entry reaches and read elsewhere, which is right where the thread is joined first; an `as` that may cut an integer short, a
//! local that hides another, pointer arithmetic through integers. And per file, the surface no
//! check reaches: integer-to-pointer casts, how many of them arithmetic, and foreign calls.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use strata::diag::readable;
use strata::driver::Product;
use strata::typed_ast::{TypedBlock, TypedExpr, TypedExprKind, TypedFn, TypedLoopKind, TypedPattern, TypedProgram, TypedStmt};
use strata::types::{FnId, StructId, Ty};

/// One thing `static` says: where and what.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Said {
    pub file: String,
    pub line: usize,
    pub text: String,
}

/// The surface of one file no check reaches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Surface {
    pub int_to_ptr: usize,
    pub arithmetic: usize,
    pub foreign_calls: usize,
}

pub struct Outcome {
    pub findings: Vec<Said>,
    pub hints: Vec<Said>,
    pub surface: Vec<(String, Surface)>,
}

fn short(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

struct Ctx<'a> {
    p: &'a TypedProgram,
    /// Must-free record types and the functions that release each.
    release: HashMap<StructId, HashSet<FnId>>,
    /// Methods of each record type, by the function's number: whose receiver it is.
    method_of: HashMap<FnId, StructId>,
    /// Record types holding a `sync.Mutex` by value.
    locks: HashSet<StructId>,
    /// What each function gives back.
    ret_of: HashMap<FnId, Ty>,
    findings: Vec<Said>,
    hints: Vec<Said>,
}

impl Ctx<'_> {
    fn struct_name(&self, sid: StructId) -> String {
        self.p.types.structs[sid].name.clone()
    }

    /// Whether `fid` gives back a must-free value, or an error union of one: what a builder's
    /// `build` does, handing its contents on.
    fn hands_on(&self, fid: &FnId) -> bool {
        let must = |t: &Ty| matches!(t, Ty::Struct(s) if self.release.contains_key(s));
        match self.ret_of.get(fid) {
            Some(Ty::ErrorUnion { ok, .. }) => must(ok),
            Some(t) => must(t),
            None => false,
        }
    }

    fn holds_lock(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Struct(s) if self.locks.contains(s))
    }
}

/// The generic types that the files of a program give a release method: `fn Vec.free[T](v:
/// *Vec[T])`, one that takes its receiver alone and gives nothing back. By name, as an
/// instance's name starts with it (`Vec[i64]`).
fn generic_release_types(files: &[String]) -> HashSet<String> {
    use strata::ast::ItemKind;
    let mut found = HashSet::new();
    for file in files {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        let Ok(tokens) = strata::lexer::Lexer::new(&src, 0, file).tokenize() else { continue };
        let Ok(module) = strata::parser::Parser::new(tokens, file).parse_module() else { continue };
        for item in &module.items {
            if let ItemKind::FnDef { name, type_params, params, ret: None, .. } = &item.kind
                && !type_params.is_empty()
                && params.len() == 1
                && let Some((ty, method)) = name.rsplit_once('.')
                && matches!(method, "free" | "destroy" | "uninit")
            {
                found.insert(ty.to_string());
            }
        }
    }
    found
}

/// Run `static` on `file`: its program checked, its own files looked at.
pub fn check(file: &Path, tests: bool) -> Result<Outcome, String> {
    let product = if tests { Product::Tests } else { Product::Program };
    let program = strata::driver::check_program(&crate::request_for(file, product)?).map_err(|d| d.to_string())?;
    let libs = strata::locate::Libraries::find();
    let norm = |p: &str| p.replace('/', "\\").to_ascii_lowercase();
    let lib_dirs: Vec<String> = libs.iter().flat_map(|l| [&l.std, &l.kit]).filter_map(|d| std::fs::canonicalize(d).ok()).map(|d| {
        let d = norm(&d.display().to_string());
        d.strip_prefix("\\\\?\\").map(str::to_string).unwrap_or(d)
    }).collect();
    let own = |path: &str| {
        let p = norm(path);
        let p = p.strip_prefix("\\\\?\\").unwrap_or(&p).to_string();
        !path.is_empty() && !lib_dirs.iter().any(|d| p.strip_prefix(d.as_str()).is_some_and(|rest| rest.starts_with('\\')))
    };
    let mut ctx = Ctx {
        p: &program,
        release: HashMap::new(),
        method_of: HashMap::new(),
        locks: HashSet::new(),
        ret_of: program.functions.iter().map(|f| (f.id, f.ret.clone())).collect(),
        findings: Vec::new(),
        hints: Vec::new(),
    };
    // Must-free types: a release method taking only its receiver.
    let mut closes: HashMap<StructId, FnId> = HashMap::new();
    for f in &program.functions {
        let name = readable(&f.name);
        let Some((_, method)) = name.rsplit_once('.') else { continue };
        if let Some((_, Ty::Ptr(inner))) = f.params.first()
            && let Ty::Struct(sid) = inner.as_ref()
        {
            ctx.method_of.insert(f.id, *sid);
            if f.params.len() == 1 && f.ret == Ty::Void {
                match method {
                    "free" | "destroy" | "uninit" => {
                        ctx.release.entry(*sid).or_default().insert(f.id);
                    }
                    "close" => {
                        closes.insert(*sid, f.id);
                    }
                    _ => {}
                }
            }
        }
    }
    for (sid, fid) in closes {
        ctx.release.entry(sid).or_insert_with(|| HashSet::from([fid]));
    }
    // A generic type's methods are in the program only for the type arguments they were
    // called with: the program that frees no `Vec[i64]` holds no `Vec[i64].free`, and was told
    // nothing of the ones it made (BUG 360). The rule comes from the declaration: a generic
    // type some loaded file gives a release method is must-free in every instance.
    let generic = generic_release_types(&program.module_files);
    for (sid, st) in program.types.structs.iter().enumerate() {
        if let Some((base, _)) = st.name.split_once('[')
            && generic.contains(base)
        {
            ctx.release.entry(sid).or_default();
        }
    }
    // Records holding a mutex by value, to a fixed point.
    for (sid, s) in program.types.structs.iter().enumerate() {
        if s.name == "Mutex" && s.fields.iter().any(|f| f.name == "srw") {
            ctx.locks.insert(sid);
        }
    }
    loop {
        let before = ctx.locks.len();
        for (sid, s) in program.types.structs.iter().enumerate() {
            if s.fields.iter().any(|f| matches!(&f.ty, Ty::Struct(x) if ctx.locks.contains(x))) {
                ctx.locks.insert(sid);
            }
        }
        if ctx.locks.len() == before {
            break;
        }
    }
    let file_of = |f: &TypedFn| f.file.clone();
    let mut surface: HashMap<String, Surface> = HashMap::new();
    // A generic function's instances are one function of the file's.
    let mut counted: HashSet<(String, String)> = HashSet::new();
    for f in &program.functions {
        if !own(&f.file) {
            continue;
        }
        let sf = short(&file_of(f));
        dropped_values(&mut ctx, f, &sf);
        let mut scopes: Vec<HashSet<String>> = vec![f.params.iter().map(|(n, _)| n.clone()).collect()];
        let mut again = Surface::default();
        let first = counted.insert((f.file.clone(), readable(&f.name)));
        let sum = if first { surface.entry(sf.clone()).or_default() } else { &mut again };
        walk_block(&mut ctx, &f.body, &sf, 0, &mut scopes, sum);
    }
    shared_globals(&mut ctx, &own);
    expected_panics(&mut ctx, &own);
    let mut out = Outcome { findings: ctx.findings, hints: ctx.hints, surface: surface.into_iter().collect() };
    out.findings.sort();
    out.findings.dedup();
    out.hints.sort();
    out.hints.dedup();
    out.surface.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

// ---------------------------------------------------------------- expressions and statements

/// Every expression directly inside `e`.
fn children(e: &TypedExpr) -> Vec<&TypedExpr> {
    use TypedExprKind::*;
    match &e.kind {
        OptWrap(x) | OptHas(x) | OptValue(x) | Unary { expr: x, .. } | Field { base: x, .. } | BitField { base: x, .. } | SlicePtr(x) | SliceLen(x) | Deref(x) | AddrOf(x) | Cast { expr: x, .. } | Err(x) | Try(x) => vec![x],
        Ok(Some(x)) => vec![x],
        Binary { left, right, .. } | Index { base: left, index: right } => vec![left, right],
        Call { args, .. } | CallExtern { args, .. } | Intrinsic { args, .. } => args.iter().collect(),
        CallIndirect { callee, args } => std::iter::once(callee.as_ref()).chain(args.iter()).collect(),
        MakeInterface { data_ptr, .. } => vec![data_ptr],
        InterfaceCall { receiver, args, .. } => std::iter::once(receiver.as_ref()).chain(args.iter()).collect(),
        SliceExpr { base, start, end } => std::iter::once(base.as_ref()).chain(start.iter().map(|b| b.as_ref())).chain(end.iter().map(|b| b.as_ref())).collect(),
        StructLit { fields, .. } | UnionLit { payloads: fields, .. } => fields.iter().map(|(_, e)| e).collect(),
        ArrayLit(v) => v.iter().collect(),
        ArrayRepeat { val, .. } => vec![val],
        IfExpr { cond, then_expr, else_expr } => vec![cond, then_expr, else_expr],
        MatchExpr { scrutinee, arms } => std::iter::once(scrutinee.as_ref()).chain(arms.iter().flat_map(|a| pattern_exprs(&a.pattern).into_iter().chain(&a.guard).chain([&a.body]))).collect(),
        Bits { x, n, .. } => vec![x, n],
        Catch { expr, .. } => vec![expr],
        Block { value, .. } => vec![value],
        _ => Vec::new(),
    }
}

/// Every block directly inside `e` (a `catch` handler, an expression block).
fn expr_blocks(e: &TypedExpr) -> Vec<&TypedBlock> {
    match &e.kind {
        TypedExprKind::Catch { handler, .. } => vec![handler],
        TypedExprKind::Block { body, .. } => vec![body],
        _ => Vec::new(),
    }
}

/// What a pattern compares with, and works out to bind.
fn pattern_exprs(p: &TypedPattern) -> Vec<&TypedExpr> {
    let mut out = Vec::new();
    p.exprs(&mut |e| out.push(e));
    out
}

/// The expressions and blocks of statement `s`.
fn stmt_parts(s: &TypedStmt) -> (Vec<&TypedExpr>, Vec<&TypedBlock>) {
    match s {
        TypedStmt::Let { init, .. } => (vec![init], vec![]),
        TypedStmt::LetPattern { pattern, init, .. } => (std::iter::once(init).chain(pattern_exprs(pattern)).collect(), vec![]),
        TypedStmt::Assign { target, value, .. } => (vec![target, value], vec![]),
        TypedStmt::Expr(e) => (vec![e], vec![]),
        TypedStmt::If { cond, then_block, else_block } => (vec![cond], std::iter::once(then_block).chain(else_block.iter()).collect()),
        TypedStmt::Loop { kind, body, .. } => {
            let e = match &**kind {
                TypedLoopKind::Infinite => vec![],
                TypedLoopKind::While(c) => vec![c],
                TypedLoopKind::Range { start, end, .. } => vec![start, end],
                TypedLoopKind::Each { iterable, .. } => vec![iterable],
            };
            (e, vec![body])
        }
        TypedStmt::Match { scrutinee, arms } => {
            (std::iter::once(scrutinee).chain(arms.iter().flat_map(|a| pattern_exprs(&a.pattern).into_iter().chain(&a.guard))).collect(), arms.iter().map(|a| &a.body).collect())
        }
        TypedStmt::Defer(s) | TypedStmt::ErrDefer(s) => stmt_parts(s),
        TypedStmt::Return(Some(e)) => (vec![e], vec![]),
        TypedStmt::Block(b) => (vec![], vec![b]),
        TypedStmt::Assert { cond, .. } => (vec![cond], vec![]),
        TypedStmt::Panic { msg: Some(m), .. } => (vec![m], vec![]),
        _ => (vec![], vec![]),
    }
}

/// Whether `e` reads `x` anywhere, by any path.
fn any_expr(e: &TypedExpr, f: &mut dyn FnMut(&TypedExpr) -> bool) -> bool {
    if f(e) {
        return true;
    }
    children(e).into_iter().any(|c| any_expr(c, f)) || expr_blocks(e).into_iter().any(|b| any_stmt_in(b, f))
}

fn any_stmt_in(b: &TypedBlock, f: &mut dyn FnMut(&TypedExpr) -> bool) -> bool {
    b.stmts.iter().any(|s| any_stmt(s, f))
}

fn any_stmt(s: &TypedStmt, f: &mut dyn FnMut(&TypedExpr) -> bool) -> bool {
    let (es, bs) = stmt_parts(s);
    es.into_iter().any(|e| any_expr(e, f)) || bs.into_iter().any(|b| any_stmt_in(b, f))
}

fn line_of(b: &TypedBlock, i: usize) -> usize {
    b.positions.get(i).map_or(0, |s| s.line())
}

// ---------------------------------------------------------------- must-free values

/// Whether `e` is a place of the program's (a variable, a field, an element, a dereference):
/// reading one by value copies it.
fn is_place(e: &TypedExpr) -> bool {
    matches!(e.kind, TypedExprKind::Local(_) | TypedExprKind::Global(_) | TypedExprKind::Field { .. } | TypedExprKind::Index { .. } | TypedExprKind::Deref(_))
}

fn is_local(e: &TypedExpr, name: &str) -> bool {
    matches!(&e.kind, TypedExprKind::Local(n) if n == name)
}

/// A must-free local: its name, its type, and the locals that hold an address kept in it.
struct Made<'a> {
    name: &'a str,
    sid: StructId,
    kept: HashSet<&'a str>,
}

/// Whether a value of type `ty` holds an address of something else. An interface does not count: what
/// `v.alloc` gives is what `v` was made with.
fn points(p: &TypedProgram, ty: &Ty) -> bool {
    match ty {
        Ty::Ptr(_) | Ty::Row(_) | Ty::Slice(_) => true,
        Ty::Optional(t) | Ty::Array { elem: t, .. } => points(p, t),
        Ty::Struct(sid) => p.types.structs[*sid].fields.iter().any(|f| points(p, &f.ty)),
        _ => false,
    }
}

impl Made<'_> {
    /// Whether `e` is this local or something in it.
    fn part(&self, e: &TypedExpr) -> bool {
        is_local(e, self.name) || matches!(&e.kind, TypedExprKind::Field { base, .. } if self.part(base))
    }

    /// Whether the value of `e` is, or holds, an address kept in this local.
    fn gives(&self, p: &TypedProgram, e: &TypedExpr) -> bool {
        use TypedExprKind::*;
        match &e.kind {
            Local(n) => self.kept.contains(n.as_str()),
            Field { base, .. } => points(p, &e.ty) && (self.part(base) || self.gives(p, base)),
            OptWrap(x) | OptValue(x) | SlicePtr(x) | Ok(Some(x)) | Cast { expr: x, .. } | SliceExpr { base: x, .. } | Block { value: x, .. } => self.gives(p, x),
            Binary { left, right, .. } | IfExpr { then_expr: left, else_expr: right, .. } => e.ty != Ty::Bool && (self.gives(p, left) || self.gives(p, right)),
            MatchExpr { arms, .. } => arms.iter().any(|a| self.gives(p, &a.body)),
            StructLit { fields, .. } | UnionLit { payloads: fields, .. } => fields.iter().any(|(_, x)| self.gives(p, x)),
            ArrayLit(v) => v.iter().any(|x| self.gives(p, x)),
            _ => false,
        }
    }
}

/// What a statement does with a must-free local.
#[derive(Default)]
struct Uses {
    freed: bool,
    escaped: bool,
}

fn uses_in_expr(ctx: &Ctx, e: &TypedExpr, m: &Made, u: &mut Uses) {
    let (name, sid) = (m.name, m.sid);
    match &e.kind {
        TypedExprKind::Call { fn_id, args } => {
            for (i, a) in args.iter().enumerate() {
                if let TypedExprKind::AddrOf(inner) = &a.kind
                    && is_local(inner, name)
                {
                    if i == 0 && ctx.release.get(&sid).is_some_and(|r| r.contains(fn_id)) {
                        u.freed = true;
                    } else if i == 0 && ctx.method_of.get(fn_id) == Some(&sid) && ctx.hands_on(fn_id) {
                        // Its contents handed on, as a builder's `build` does.
                        u.escaped = true;
                    } else if !(i == 0 && ctx.method_of.get(fn_id) == Some(&sid)) {
                        // Handed by address to something other than its own methods: it may be
                        // freed or kept there.
                        u.escaped = true;
                    }
                    continue;
                }
                // Something in it is freed by itself.
                if i == 0
                    && let TypedExprKind::AddrOf(inner) = &a.kind
                    && m.part(inner)
                    && ctx.release.values().any(|r| r.contains(fn_id))
                {
                    u.escaped = true;
                }
                u.escaped |= given(ctx, a, m);
                uses_in_expr(ctx, a, m, u);
            }
            return;
        }
        TypedExprKind::CallExtern { args, .. } | TypedExprKind::CallIndirect { args, .. } | TypedExprKind::InterfaceCall { args, .. } => {
            u.escaped |= args.iter().any(|a| given(ctx, a, m));
        }
        TypedExprKind::Field { base, .. } if is_local(base, name) => return,
        TypedExprKind::AddrOf(inner) if is_local(inner, name) => {
            u.escaped = true;
            return;
        }
        TypedExprKind::Local(n) if n == name => {
            // Read whole, by value: moved somewhere else.
            u.escaped = true;
            return;
        }
        _ => {}
    }
    for c in children(e) {
        uses_in_expr(ctx, c, m, u);
    }
    for b in expr_blocks(e) {
        for s in &b.stmts {
            uses_in_stmt(ctx, s, m, u);
        }
    }
}

/// Whether a call given `a` may free what the local `m` keeps: it has its address. A slice is only read.
fn given(ctx: &Ctx, a: &TypedExpr, m: &Made) -> bool {
    !matches!(a.ty, Ty::Slice(_)) && m.gives(ctx.p, a)
}

fn uses_in_stmt(ctx: &Ctx, s: &TypedStmt, m: &Made, u: &mut Uses) {
    // Given back or kept elsewhere by the address in it (BUG 783).
    if let TypedStmt::Return(Some(v)) | TypedStmt::Assign { value: v, .. } = s {
        u.escaped |= m.gives(ctx.p, v);
    }
    let (es, bs) = stmt_parts(s);
    for e in es {
        uses_in_expr(ctx, e, m, u);
    }
    for b in bs {
        for s in &b.stmts {
            uses_in_stmt(ctx, s, m, u);
        }
    }
}

/// Whether nothing comes after `s`: a loop that nothing ends, a stop, or the end of the program.
fn ends(ctx: &Ctx, s: &TypedStmt) -> bool {
    let all = |b: &TypedBlock| b.stmts.iter().any(|s| ends(ctx, s));
    match s {
        TypedStmt::Panic { .. } => true,
        TypedStmt::Loop { kind, body, .. } if matches!(**kind, TypedLoopKind::Infinite) => !broken(body, &mut Vec::new()),
        TypedStmt::Expr(e) => exits(ctx, e),
        TypedStmt::Block(b) => all(b),
        TypedStmt::If { then_block, else_block: Some(other), .. } => all(then_block) && all(other),
        TypedStmt::Match { arms, .. } => !arms.is_empty() && arms.iter().all(|a| all(&a.body)),
        _ => false,
    }
}

/// Whether `e` ends the program: `ExitProcess`, or a function that does nothing else, as `env.exit`.
fn exits(ctx: &Ctx, e: &TypedExpr) -> bool {
    match &e.kind {
        TypedExprKind::CallExtern { extern_id, .. } => ctx.p.externs.get(*extern_id).is_some_and(|x| x.name == "ExitProcess"),
        TypedExprKind::Call { fn_id, .. } => ctx.p.functions.iter().find(|f| f.id == *fn_id).is_some_and(|f| match &f.body.stmts[..] {
            [TypedStmt::Expr(only)] => matches!(only.kind, TypedExprKind::CallExtern { .. }) && exits(ctx, only),
            _ => false,
        }),
        _ => false,
    }
}

/// Whether a `break` in `b`, the body of a loop, ends that loop or one round it. `inner` are the loops
/// come through, by their labels.
fn broken<'a>(b: &'a TypedBlock, inner: &mut Vec<Option<&'a str>>) -> bool {
    b.stmts.iter().any(|s| {
        if let TypedStmt::Break(to) = s {
            return to.as_ref().map_or(inner.is_empty(), |l| !inner.contains(&Some(l)));
        }
        let (es, bs) = stmt_parts(s);
        let mut within = Vec::new();
        es.into_iter().for_each(|e| blocks_of(e, &mut within));
        if within.into_iter().any(|(b, _)| broken(b, inner)) {
            return true;
        }
        let label = if let TypedStmt::Loop { label, .. } = s { Some(label.as_deref()) } else { None };
        inner.extend(label);
        let found = bs.into_iter().any(|b| broken(b, inner));
        if label.is_some() {
            inner.pop();
        }
        found
    })
}

/// Whether statement `s` can leave the block it is in, and with it what the block owns: a `return`,
/// an error passed on by `try`, or a `break` or `continue` of a loop round the block; says what is
/// left. With `errors_free` an `errdefer` does what is owed where an error leaves, and those do not
/// count. `inner` are the loops of `s` come through, by their labels.
fn leaves<'a>(s: &'a TypedStmt, errors_free: bool, inner: &mut Vec<Option<&'a str>>) -> Option<&'static str> {
    match s {
        TypedStmt::Return(Some(v)) if errors_free && matches!(v.kind, TypedExprKind::Err(_)) => return None,
        TypedStmt::Return(_) => return Some("the function"),
        TypedStmt::Break(to) | TypedStmt::Continue(to) => {
            let stays = to.as_ref().map_or(!inner.is_empty(), |l| inner.contains(&Some(l)));
            let what = if matches!(s, TypedStmt::Break(_)) { "the loop" } else { "the loop's round" };
            return (!stays).then_some(what);
        }
        TypedStmt::Defer(_) | TypedStmt::ErrDefer(_) => return None,
        _ => {}
    }
    let (es, bs) = stmt_parts(s);
    for e in es {
        if let Some(what) = expr_leaves(e, errors_free, inner) {
            return Some(what);
        }
    }
    if let TypedStmt::Loop { label, .. } = s {
        inner.push(label.as_deref());
    }
    let found = bs.into_iter().flat_map(|b| &b.stmts).find_map(|s| leaves(s, errors_free, inner));
    if matches!(s, TypedStmt::Loop { .. }) {
        inner.pop();
    }
    found
}

/// [`leaves`], of an expression: a `try`, and the blocks in it, such as a `catch`'s.
fn expr_leaves<'a>(e: &'a TypedExpr, errors_free: bool, inner: &mut Vec<Option<&'a str>>) -> Option<&'static str> {
    if matches!(e.kind, TypedExprKind::Try(_)) && !errors_free {
        return Some("the function");
    }
    let within = children(e).into_iter().find_map(|c| expr_leaves(c, errors_free, inner));
    within.or_else(|| expr_blocks(e).into_iter().flat_map(|b| &b.stmts).find_map(|s| leaves(s, errors_free, inner)))
}

/// Every block in `e`, with the value it gives where that is written apart from its statements;
/// not those in such a block's own statements.
fn blocks_of<'a>(e: &'a TypedExpr, out: &mut Vec<(&'a TypedBlock, Option<&'a TypedExpr>)>) {
    match &e.kind {
        TypedExprKind::Block { body, value, .. } => out.push((body, Some(value))),
        _ => out.extend(expr_blocks(e).into_iter().map(|b| (b, None))),
    }
    for c in children(e) {
        blocks_of(c, out);
    }
}

/// `body` and every block inside it, those of expressions too, each with the value it gives.
fn every_block(body: &TypedBlock) -> Vec<(&TypedBlock, Option<&TypedExpr>)> {
    let mut all = vec![(body, None)];
    let mut at = 0;
    while let Some(&(b, _)) = all.get(at) {
        for s in &b.stmts {
            let (es, bs) = stmt_parts(s);
            all.extend(bs.into_iter().map(|b| (b, None)));
            for e in es {
                blocks_of(e, &mut all);
            }
        }
        at += 1;
    }
    all
}

/// What a `defer` or an `errdefer` puts off; any other statement is itself.
fn undeferred(mut s: &TypedStmt) -> &TypedStmt {
    while let TypedStmt::Defer(put_off) | TypedStmt::ErrDefer(put_off) = s {
        s = put_off;
    }
    s
}

/// Whether the call that makes a value is given an arena to make it in: `env.args(&arena)`,
/// `fs.list_dir(dir, &a)`. What is made there is given back when the arena is, by whoever
/// holds the arena, and owes no free of its own (BUG 359); an arena that is itself never
/// destroyed is found as any other value is. `arenas` are the names an arena goes by ([`arena_names`]).
fn made_in_an_arena(ctx: &Ctx, init: &TypedExpr, arenas: &HashSet<&str>) -> bool {
    let call = match &init.kind {
        TypedExprKind::Try(inner) | TypedExprKind::Catch { expr: inner, .. } => inner.as_ref(),
        _ => init,
    };
    let TypedExprKind::Call { args, .. } = &call.kind else { return false };
    args.iter().any(|arg| is_an_arena(ctx, arg, arenas))
}

/// Whether `e` is the address of an arena, or an arena taken for an allocator.
fn is_an_arena(ctx: &Ctx, e: &TypedExpr, arenas: &HashSet<&str>) -> bool {
    let mut at = e;
    while let TypedExprKind::MakeInterface { data_ptr: inner, .. } | TypedExprKind::Cast { expr: inner, .. } | TypedExprKind::OptWrap(inner) = &at.kind {
        at = inner.as_ref();
    }
    matches!(&at.kind, TypedExprKind::Local(name) if arenas.contains(name.as_str()))
        || matches!(&at.ty, Ty::Ptr(inner) if matches!(inner.as_ref(), Ty::Struct(sid) if matches!(ctx.p.types.structs[*sid].name.as_str(), "Arena" | "FixedArena")))
}

/// The locals of a function that hold an address kept in its local `name`: `let p = v.at`.
fn kept_names<'a>(ctx: &Ctx, name: &'a str, sid: StructId, blocks: &[(&'a TypedBlock, Option<&TypedExpr>)]) -> Made<'a> {
    let mut made = Made { name, sid, kept: HashSet::new() };
    loop {
        let before = made.kept.len();
        for s in blocks.iter().flat_map(|(b, _)| &b.stmts) {
            if let TypedStmt::Let { name, init, .. } = s
                && made.gives(ctx.p, init)
            {
                made.kept.insert(name.as_str());
            }
        }
        if made.kept.len() == before {
            return made;
        }
    }
}

/// The locals of a function that are an arena under another name: `let a: mem.Allocator = &arena`.
fn arena_names<'a>(ctx: &Ctx, blocks: &[(&'a TypedBlock, Option<&TypedExpr>)]) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    loop {
        let before = names.len();
        for s in blocks.iter().flat_map(|(b, _)| &b.stmts) {
            if let TypedStmt::Let { name, init, .. } = s
                && is_an_arena(ctx, init, &names)
            {
                names.insert(name.as_str());
            }
        }
        if names.len() == before {
            return names;
        }
    }
}

/// Locals of must-free types made in `f` and dropped: never freed, or left by a `return` before
/// a free that is not deferred.
fn dropped_values(ctx: &mut Ctx, f: &TypedFn, file: &str) {
    // A test that expects the program to stop frees nothing after that.
    if ctx.p.tests.iter().any(|t| t.fn_id == f.id && t.expects.is_some()) {
        return;
    }
    let blocks = every_block(&f.body);
    let arenas = arena_names(ctx, &blocks);
    for &(b, value) in &blocks {
        for (i, s) in b.stmts.iter().enumerate() {
            let TypedStmt::Let { name, ty: Ty::Struct(sid), init, .. } = s else { continue };
            // `_` and `_name` are let go on purpose.
            if name.starts_with('_') {
                continue;
            }
            if !ctx.release.contains_key(sid) || !matches!(init.kind, TypedExprKind::Call { .. } | TypedExprKind::Try(_) | TypedExprKind::Catch { .. }) {
                continue;
            }
            // A constructor's own result is the caller's to free.
            if let TypedExprKind::Call { fn_id, .. } = &init.kind
                && ctx.release.get(sid).is_some_and(|r| r.contains(fn_id))
            {
                continue;
            }
            if made_in_an_arena(ctx, init, &arenas) {
                continue;
            }
            let made = kept_names(ctx, name, *sid, &blocks);
            let (mut deferred, mut freed, mut escaped) = (false, false, false);
            let mut left_at: Option<(usize, &str)> = None;
            let mut errors_free = false;
            for (j, later) in b.stmts.iter().enumerate().skip(i + 1) {
                let mut u = Uses::default();
                uses_in_stmt(ctx, later, &made, &mut u);
                if u.escaped {
                    escaped = true;
                    break;
                }
                if u.freed {
                    match later {
                        TypedStmt::Defer(_) => deferred = true,
                        TypedStmt::ErrDefer(_) => errors_free = true,
                        _ => freed = true,
                    }
                    if deferred || freed {
                        break;
                    }
                }
                if left_at.is_none() && let Some(what) = leaves(later, errors_free, &mut Vec::new()) {
                    left_at = Some((line_of(b, j), what));
                }
                // Where nothing comes after, nothing is dropped (BUG 783).
                if ends(ctx, later) {
                    freed = true;
                    break;
                }
            }
            if let Some(value) = value {
                let mut u = Uses::default();
                uses_in_expr(ctx, value, &made, &mut u);
                escaped |= u.escaped || made.gives(ctx.p, value);
            }
            if escaped || deferred {
                continue;
            }
            let ty = ctx.struct_name(*sid);
            let line = line_of(b, i);
            if !freed {
                ctx.findings.push(Said { file: file.to_string(), line, text: format!("makes `{name}`, a {ty}, and never frees it or hands it on") });
            } else if let Some((at, what)) = left_at {
                ctx.findings.push(Said { file: file.to_string(), line: at, text: format!("leaves {what} here with `{name}`, the {ty} made at line {line}, not yet freed; `defer` its free where it is made") });
            }
        }
    }
}

// ---------------------------------------------------------------- copies, hints and the surface

fn int_width(t: &Ty) -> Option<(u32, bool)> {
    Some(match t {
        Ty::I8 => (8, true),
        Ty::I16 => (16, true),
        Ty::I32 => (32, true),
        Ty::I64 => (64, true),
        Ty::U8 => (8, false),
        Ty::U16 => (16, false),
        Ty::U32 => (32, false),
        Ty::U64 => (64, false),
        _ => return None,
    })
}

fn is_constant(e: &TypedExpr) -> bool {
    matches!(e.kind, TypedExprKind::Int(_) | TypedExprKind::Char(_) | TypedExprKind::Bool(_))
}

fn walk_expr(ctx: &mut Ctx, e: &TypedExpr, file: &str, line: usize, scopes: &mut Vec<HashSet<String>>, sf: &mut Surface) {
    match &e.kind {
        TypedExprKind::Cast { expr, target_ty } => {
            if let (Some((from, _)), Some((to, _))) = (int_width(&expr.ty), int_width(target_ty))
                && to < from
                && !is_constant(expr)
            {
                ctx.hints.push(Said { file: file.to_string(), line, text: format!("`as` from {} to {} may cut the value short", ctx.p.types.display_ty(&expr.ty), ctx.p.types.display_ty(target_ty)) });
            }
            if matches!(target_ty, Ty::Ptr(_)) && int_width(&expr.ty).is_some() {
                sf.int_to_ptr += 1;
                let arith = matches!(&expr.kind, TypedExprKind::Binary { op: strata::ast::BinaryOp::Add | strata::ast::BinaryOp::Sub, .. });
                if arith {
                    sf.arithmetic += 1;
                    ctx.hints.push(Said { file: file.to_string(), line, text: "pointer arithmetic through an integer: a slice and an index say the same, and are checked".to_string() });
                }
            }
        }
        TypedExprKind::CallExtern { .. } => sf.foreign_calls += 1,
        TypedExprKind::Call { args, .. } => {
            for a in args {
                if ctx.holds_lock(&a.ty) && is_place(a) {
                    ctx.findings.push(Said { file: file.to_string(), line, text: format!("passes a {} by value, a copy of the lock it holds: pass its address", ctx.p.types.display_ty(&a.ty)) });
                }
            }
        }
        _ => {}
    }
    for c in children(e) {
        walk_expr(ctx, c, file, line, scopes, sf);
    }
    for b in expr_blocks(e) {
        walk_block(ctx, b, file, line, scopes, sf);
    }
}

/// Whether a `let` with this value is one the compiler made in a round of a bench, giving what the
/// round reads from outside another variable of the same name (`src/sema/bench.rs`).
fn of_a_round(init: &TypedExpr) -> bool {
    match &init.kind {
        TypedExprKind::Intrinsic { op, .. } => *op == strata::builtins::Intrinsic::Same,
        TypedExprKind::Local(name) => name.starts_with('$'),
        _ => false,
    }
}

/// Hint at `name`, declared here, where a scope round this one has one of the same name.
fn note_hidden(ctx: &mut Ctx, name: &str, file: &str, line: usize, scopes: &mut [HashSet<String>]) {
    let (here, round) = scopes.split_last_mut().expect("a declaration is in a scope");
    if !name.starts_with('_') && round.iter().any(|sc| sc.contains(name)) {
        ctx.hints.push(Said { file: file.to_string(), line, text: format!("`{name}` hides a variable of the same name outside this block") });
    }
    here.insert(name.to_string());
}

fn walk_block(ctx: &mut Ctx, b: &TypedBlock, file: &str, outer_line: usize, scopes: &mut Vec<HashSet<String>>, sf: &mut Surface) {
    scopes.push(HashSet::new());
    for (i, s) in b.stmts.iter().enumerate() {
        let line = b.positions.get(i).map_or(outer_line, |p| p.line());
        match s {
            TypedStmt::Let { name, ty, init, .. } => {
                if !of_a_round(init) {
                    note_hidden(ctx, name, file, line, scopes);
                }
                if ctx.holds_lock(ty) && is_place(init) {
                    ctx.findings.push(Said { file: file.to_string(), line, text: format!("copies a {} by value, and the lock it holds with it: take its address instead", ctx.p.types.display_ty(ty)) });
                }
                scopes.last_mut().unwrap().insert(name.clone());
            }
            TypedStmt::LetPattern { pattern, .. } => {
                for bound in pattern.bindings() {
                    note_hidden(ctx, &bound.name, file, line, scopes);
                }
            }
            TypedStmt::Assign { value, .. } if ctx.holds_lock(&value.ty) && is_place(value) => {
                ctx.findings.push(Said { file: file.to_string(), line, text: format!("copies a {} by value, and the lock it holds with it: take its address instead", ctx.p.types.display_ty(&value.ty)) });
            }
            TypedStmt::Loop { kind, .. } if let TypedLoopKind::Range { var, .. } | TypedLoopKind::Each { var, .. } = &**kind => {
                scopes.push(HashSet::from([var.clone()]));
                let (es, bs) = stmt_parts(s);
                for e in es {
                    walk_expr(ctx, e, file, line, scopes, sf);
                }
                for nb in bs {
                    walk_block(ctx, nb, file, line, scopes, sf);
                }
                scopes.pop();
                continue;
            }
            _ => {}
        }
        let (es, bs) = stmt_parts(s);
        for e in es {
            walk_expr(ctx, e, file, line, scopes, sf);
        }
        for nb in bs {
            walk_block(ctx, nb, file, line, scopes, sf);
        }
    }
    scopes.pop();
}

// ---------------------------------------------------------------- threads and module-level vars

/// The functions `e` calls or takes the address of.
fn callees(e: &TypedExpr, out: &mut Vec<FnId>) {
    match &e.kind {
        TypedExprKind::Call { fn_id, .. } | TypedExprKind::FnRef(fn_id) => out.push(*fn_id),
        TypedExprKind::MakeInterface { method_fn_ids, .. } => out.extend(method_fn_ids),
        _ => {}
    }
    for c in children(e) {
        callees(c, out);
    }
    for b in expr_blocks(e) {
        for s in &b.stmts {
            stmt_callees(s, out);
        }
    }
}

fn stmt_callees(s: &TypedStmt, out: &mut Vec<FnId>) {
    let (es, bs) = stmt_parts(s);
    for e in es {
        callees(e, out);
    }
    for b in bs {
        for s in &b.stmts {
            stmt_callees(s, out);
        }
    }
}

fn reach(p: &TypedProgram, from: &[FnId]) -> HashSet<FnId> {
    let index: HashMap<FnId, usize> = p.functions.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    let mut seen: HashSet<FnId> = HashSet::new();
    let mut todo: Vec<FnId> = from.to_vec();
    while let Some(f) = todo.pop() {
        if !seen.insert(f) {
            continue;
        }
        let Some(&i) = index.get(&f) else { continue };
        let mut out = Vec::new();
        for s in &p.functions[i].body.stmts {
            stmt_callees(s, &mut out);
        }
        todo.extend(out);
    }
    seen
}

fn shared_globals(ctx: &mut Ctx, own: &dyn Fn(&str) -> bool) {
    let p = ctx.p;
    // Thread entries: functions handed to `spawn`, `spawn_with_stack` or `CreateThread`.
    let mut entries = Vec::new();
    for f in &p.functions {
        any_stmt_in(&f.body, &mut |e| {
            let (spawns, args) = match &e.kind {
                TypedExprKind::Call { fn_id, args } => {
                    let n = p.functions.iter().find(|g| g.id == *fn_id).map(|g| readable(&g.name)).unwrap_or_default();
                    (n == "spawn" || n == "spawn_with_stack", args.as_slice())
                }
                TypedExprKind::CallExtern { extern_id, args } => (p.externs.get(*extern_id).is_some_and(|x| x.name == "CreateThread"), args.as_slice()),
                _ => (false, &[][..]),
            };
            if spawns {
                for a in args {
                    let mut out = Vec::new();
                    callees(a, &mut out);
                    entries.extend(out);
                }
            }
            false
        });
    }
    if entries.is_empty() {
        return;
    }
    let threaded = reach(p, &entries);
    let takes = ["Mutex.lock", "Mutex.try_lock", "RwLock.lock", "RwLock.try_lock", "Once.begin"];
    let lock_fns: HashSet<FnId> = p.functions.iter().filter(|f| takes.contains(&readable(&f.name).as_str())).map(|f| f.id).collect();
    // Writes in threaded code that takes no lock; reads anywhere else.
    let mut written: HashMap<usize, (String, usize, String)> = HashMap::new();
    let mut atomic: HashSet<usize> = HashSet::new();
    for f in &p.functions {
        any_stmt_in(&f.body, &mut |e| {
            if let TypedExprKind::Intrinsic { args, .. } = &e.kind {
                for a in args {
                    if let TypedExprKind::AddrOf(x) = &a.kind
                        && let TypedExprKind::Global(g) = x.kind
                    {
                        atomic.insert(g);
                    }
                }
            }
            false
        });
    }
    for f in &p.functions {
        if !threaded.contains(&f.id) || !own(&f.file) {
            continue;
        }
        let mut called = Vec::new();
        for s in &f.body.stmts {
            stmt_callees(s, &mut called);
        }
        if called.iter().any(|c| lock_fns.contains(c)) {
            continue;
        }
        for (b, _) in every_block(&f.body) {
            for (i, s) in b.stmts.iter().enumerate() {
                if let TypedStmt::Assign { target, .. } = undeferred(s) {
                    let mut t = target;
                    while let TypedExprKind::Field { base, .. } | TypedExprKind::Index { base, .. } = &t.kind {
                        t = base;
                    }
                    if let TypedExprKind::Global(g) = t.kind {
                        written.entry(g).or_insert((short(&f.file), line_of(b, i), readable(&f.name)));
                    }
                }
            }
        }
    }
    for (g, (file, line, by)) in written {
        let glob = &p.globals[g];
        if !glob.mutable || glob.thread_local || atomic.contains(&g) {
            continue;
        }
        let read_elsewhere = p.functions.iter().any(|f| {
            !threaded.contains(&f.id) && any_stmt_in(&f.body, &mut |e| matches!(e.kind, TypedExprKind::Global(x) if x == g))
        });
        if read_elsewhere {
            // No finding: whether the thread has ended by then is not seen here.
            ctx.hints.push(Said {
                file,
                line,
                text: format!("`{}`, a module-level var, is written here in {by}, which a thread runs, and read by other code: a race unless that waits for the thread to end, or an atomic or a lock puts one after the other", readable(&glob.name)),
            });
        }
    }
}

// ---------------------------------------------------------------- panics tests expect

fn expected_panics(ctx: &mut Ctx, own: &dyn Fn(&str) -> bool) {
    let p = ctx.p;
    let tests: Vec<(&String, &String, FnId)> = p.tests.iter().filter_map(|t| Some((&t.name, t.expects.as_ref()?, t.fn_id))).collect();
    let test_fns: HashSet<FnId> = p.tests.iter().map(|t| t.fn_id).collect();
    for (name, expects, fid) in tests {
        // It stops with the text the test expects, where what it says is written there: any other of the
        // `panic`s it could come to is not the one it reaches (BUG 782).
        let says = |s: &TypedStmt| match s {
            TypedStmt::Panic { msg: None, text } => text.contains(expects.as_str()),
            TypedStmt::Panic { msg: Some(TypedExpr { kind: TypedExprKind::Str(msg), .. }), text } => format!("{text}{msg}").contains(expects.as_str()),
            _ => false,
        };
        for g in reach(p, &[fid]) {
            if test_fns.contains(&g) {
                continue;
            }
            let Some(f) = p.functions.iter().find(|f| f.id == g) else { continue };
            if !own(&f.file) {
                continue;
            }
            for (b, _) in every_block(&f.body) {
                for (i, s) in b.stmts.iter().enumerate() {
                    if says(undeferred(s)) {
                        ctx.findings.push(Said {
                            file: short(&f.file),
                            line: line_of(b, i),
                            text: format!("stops in {} on input the test \"{name}\" gives it: an error the caller can handle would serve it better", readable(&f.name)),
                        });
                    }
                }
            }
        }
    }
}
