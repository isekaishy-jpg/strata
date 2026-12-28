//! The escape check: no pointer, view or collection
//! leaves the function that owns what it points into.
//!
//! Each value is given the set of things it may point into (its *origins*): a local's own
//! storage, memory a local owns (a fresh allocation reached through it, such as a local
//! collection's buffer or a local arena's pages), a parameter or what is reached through
//! one, or a fresh allocation owned by nobody yet. Origins follow `let`s, assignments,
//! records, arrays, interface values and calls; each function has a summary of which of its
//! parameters its result may point into, worked out for the whole program until nothing
//! changes. A value that points into a local, or into memory a local owns, may not be
//! returned, stored in a global or stored where a caller can see it through a parameter.
//! Nor may the address of a local be kept in one of a block further out, which goes on when
//! the inner block, or a loop's turn, has ended. A value with no name whose address is taken
//! (`&P { x: 1 }`, `[a, b][..]`, `make()[..]`) is a local of the block it is written in.
//!
//! What it does not follow: stores a callee makes through its parameters, memory reached
//! through a fresh allocation, and calls through function values, which are taken to return
//! a fresh allocation or what their arguments point at.

use std::sync::{Mutex, OnceLock};

use crate::quick::{BTreeSet, HashMap};

use crate::diag::{Diagnostic, Span};
use crate::typed_ast::*;
use crate::types::{FnId, InterfaceId, Ty, TypeTable};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Origin {
    /// The storage of the function's local number `n` (parameters are locals too).
    Local(usize),
    /// Memory local `n` owns: an allocation reached through it.
    Owned(usize),
    /// The value of parameter `i`, or what it points at. A field of a record given by value has a number of its own
    /// (`field_of`), so that a function giving one field is not taken to give what the others point at.
    Param(usize),
    /// What is reached through parameter `i`.
    ParamDeep(usize),
    /// A new allocation that no local owns.
    Fresh,
}

type Set = BTreeSet<Origin>;

/// The number of field `k` of parameter `i`: `i` in the low bits, and `k`, counted from 1, above them.
fn field_of(i: usize, k: usize) -> usize {
    i | (k + 1) << 16
}

/// The parameter a number is, or is a field of.
fn param_of(number: usize) -> usize {
    number & 0xFFFF
}

/// What the arguments of a call may point into, with the type of each.
struct Args(Vec<(Ty, Parts)>);

impl Args {
    /// Of the parameter, or field of one, with this number.
    fn get(&self, number: usize, types: &TypeTable) -> Option<Set> {
        let (ty, parts) = self.0.get(param_of(number))?;
        match (ty.base(), number >> 16) {
            (Ty::Struct(id), k) if k > 0 => {
                let f = &types.structs[*id].fields[k - 1];
                let end = f.offset + types.size_of(&f.ty);
                Some(parts.iter().filter(|(off, len, _)| *off < end && f.offset < off.saturating_add(*len)).flat_map(|x| x.2.iter().copied()).collect())
            }
            _ => Some(together(parts)),
        }
    }
}

/// What a value may point into, by its bytes, `(offset, length, origins)`: a record's fields kept apart, and
/// `(0, WHOLE)` for the whole of it.
type Parts = Vec<(usize, usize, Set)>;

fn together(parts: &Parts) -> Set {
    parts.iter().flat_map(|x| x.2.iter().copied()).collect()
}

/// The name of a local that stands for a value with none: nothing in a program is written so.
const NAMELESS: &str = "value#";

/// The byte range of a whole local.
const WHOLE: usize = usize::MAX;

/// Which parameters a function's result may point into, and whether it may be a fresh
/// allocation.
#[derive(Debug, Clone, Default, PartialEq)]
struct Summary {
    /// Of a function that may give an error, what it gives when all is well.
    result: Parts,
    /// And the error.
    error: Set,
    /// The parameters through which it may store a fresh allocation: a local whose address
    /// is passed there comes to own memory, as one that was given it in its `let` does.
    fills: BTreeSet<usize>,
    /// (from, to): what it is given as parameter `from` it may leave in what `to` reaches.
    keeps: BTreeSet<(usize, usize)>,
}

/// Check the whole program.
pub fn check(program: &TypedProgram) -> Result<(), Diagnostic> {
    let by_id: HashMap<FnId, usize> = program.functions.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    // Every implementation of each interface method, from the places interface values are made, and who calls whom,
    // directly or through an interface.
    enum Met {
        Made(InterfaceId, usize, FnId),
        Called(FnId),
        CalledThrough(InterfaceId, usize),
    }
    let met = crate::share::each(program.functions.iter().collect(), size, |f| {
        let mut met = Vec::new();
        walk_block(&f.body, &mut |e| match &e.kind {
            TypedExprKind::MakeInterface { iface_id, method_fn_ids, .. } => met.extend(method_fn_ids.iter().enumerate().map(|(k, id)| Met::Made(*iface_id, k, *id))),
            TypedExprKind::Call { fn_id, .. } => met.push(Met::Called(*fn_id)),
            TypedExprKind::InterfaceCall { iface_id, method_idx, .. } => met.push(Met::CalledThrough(*iface_id, *method_idx)),
            _ => {}
        });
        met
    });
    let mut impls: HashMap<(InterfaceId, usize), BTreeSet<FnId>> = HashMap::default();
    for m in met.iter().flatten() {
        if let Met::Made(iface, k, id) = *m {
            impls.entry((iface, k)).or_default().insert(id);
        }
    }
    let calls = met.into_iter().map(|met| {
        let mut to: Vec<usize> = Vec::new();
        for m in met {
            match m {
                Met::Called(id) => to.extend(by_id.get(&id)),
                Met::CalledThrough(iface, k) => to.extend(impls.get(&(iface, k)).into_iter().flatten().filter_map(|id| by_id.get(id))),
                Met::Made(..) => {}
            }
        }
        to.sort_unstable();
        to.dedup();
        to
    });
    let calls: Vec<Vec<usize>> = calls.collect();
    let givers = givers(program);
    // A function is looked at once what it calls is known; those that call each other, again until none learns more.
    // Summaries only grow, and each is a set of a function's parameters: that ends. Origins only grow too, so an
    // escape found on the way is one in the end.
    let ring = crate::inline::rings(&calls);
    let (parts, needs) = crate::share::parts(&ring, 0..calls.len(), &calls);
    let weights: Vec<usize> = parts.iter().map(|part| part.iter().map(|&i| size(&&program.functions[i])).sum()).collect();
    let done: Vec<OnceLock<Summary>> = calls.iter().map(|_| OnceLock::new()).collect();
    let errors: Mutex<Vec<(usize, Diagnostic)>> = Mutex::new(Vec::new());
    crate::share::as_ready(&needs, &weights, |p| {
        let part = &parts[p];
        let mut known = Summaries { done: &done, ring: HashMap::default(), none: Summary::default() };
        let again = part.len() > 1 || calls[part[0]].contains(&part[0]);
        let mut more = true;
        while std::mem::take(&mut more) {
            for &i in part {
                let mut fa = FnAnalysis::new(program, &program.functions[i], &known, &by_id, &impls, &givers);
                fa.run();
                if let Some(d) = fa.error {
                    errors.lock().expect("held only to add to").push((i, d));
                    // Nothing is told of those that call these.
                    part.iter().for_each(|&i| done[i].set(Summary::default()).expect("each function is done once"));
                    return;
                }
                let outside = |s: &Set| -> Set { s.iter().copied().filter(|o| !matches!(o, Origin::Local(_) | Origin::Owned(_))).collect() };
                let s = Summary {
                    result: fa.result.iter().map(|(off, len, s)| (*off, *len, outside(s))).filter(|x| !x.2.is_empty()).collect(),
                    error: outside(&fa.result_error),
                    fills: fa.fills,
                    keeps: fa.keeps,
                };
                if s != *known.of(i) {
                    more = again;
                    known.ring.insert(i, s);
                }
            }
        }
        for &i in part {
            done[i].set(known.ring.remove(&i).unwrap_or_default()).expect("each function is done once");
        }
    });
    // The first in the program, however many threads there were.
    let errors = errors.into_inner().expect("held only to add to");
    errors.into_iter().min_by_key(|e| e.0).map_or(Ok(()), |e| Err(e.1))
}

/// About how much there is to look at in a function, in instructions.
pub(crate) fn size(f: &&TypedFn) -> usize {
    fn of(b: &TypedBlock) -> usize {
        let inner = |s: &TypedStmt| match s {
            TypedStmt::If { then_block, else_block, .. } => of(then_block) + else_block.as_ref().map_or(0, of),
            TypedStmt::Loop { body, .. } => of(body),
            TypedStmt::Block(b) => of(b),
            TypedStmt::Match { arms, .. } => arms.iter().map(|a| of(&a.body)).sum(),
            _ => 0,
        };
        b.stmts.iter().map(|s| 8 + inner(s)).sum()
    }
    of(&f.body)
}

/// What is known of the functions by now.
struct Summaries<'a> {
    done: &'a [OnceLock<Summary>],
    /// Those that call each other, and are not done.
    ring: HashMap<usize, Summary>,
    none: Summary,
}

impl Summaries<'_> {
    fn of(&self, i: usize) -> &Summary {
        self.done[i].get().or_else(|| self.ring.get(&i)).unwrap_or(&self.none)
    }
}

/// The records that give out memory, an arena: what is left in one's memory is reached through what was given
/// out, and not through the record.
fn givers(program: &TypedProgram) -> BTreeSet<usize> {
    let mut all = BTreeSet::new();
    for f in &program.functions {
        for e in ["__alloc", "__resize", "__free"] {
            if f.name.ends_with(e)
                && let Some((_, Ty::Ptr(to))) = f.params.first()
                && let Ty::Struct(id) = to.base()
            {
                all.insert((*id, e));
            }
        }
    }
    all.iter().filter(|(id, _)| ["__alloc", "__resize", "__free"].iter().all(|e| all.contains(&(*id, *e)))).map(|x| x.0).collect()
}

/// What a walk of a block meets.
pub(crate) enum Seen<'t> {
    Expr(&'t TypedExpr),
    /// What an assignment writes to, before the expressions in it.
    Assigned(&'t TypedExpr),
    /// An `assert` or a `panic`: the program may end here.
    Stops,
}

/// Every expression in a block, inner ones included: each before the expressions inside it.
pub(crate) fn walk_block(b: &TypedBlock, f: &mut dyn FnMut(&TypedExpr)) {
    visit_block(b, &mut |seen| {
        if let Seen::Expr(e) = seen {
            f(e)
        }
    });
}

pub(crate) fn visit_block<'t>(b: &'t TypedBlock, f: &mut dyn FnMut(Seen<'t>)) {
    for s in &b.stmts {
        visit_stmt(s, f);
    }
}

fn visit_stmt<'t>(s: &'t TypedStmt, f: &mut dyn FnMut(Seen<'t>)) {
    match s {
        TypedStmt::Let { init, .. } => visit_expr(init, f),
        TypedStmt::LetPattern { pattern, init, .. } => {
            visit_expr(init, f);
            pattern.exprs(&mut |e| visit_expr(e, f));
        }
        TypedStmt::Assign { target, value, .. } => {
            f(Seen::Assigned(target));
            visit_expr(target, f);
            visit_expr(value, f);
        }
        TypedStmt::Expr(e) | TypedStmt::Return(Some(e)) => visit_expr(e, f),
        // What it says when it fails reads values that nothing else in the block may (BUG 429).
        TypedStmt::Assert { cond, explain, .. } => {
            f(Seen::Stops);
            visit_expr(cond, f);
            explain.iter().for_each(|s| visit_stmt(s, f));
        }
        TypedStmt::If { cond, then_block, else_block } => {
            visit_expr(cond, f);
            visit_block(then_block, f);
            if let Some(b) = else_block {
                visit_block(b, f);
            }
        }
        TypedStmt::Loop { kind, body, .. } => {
            match &**kind {
                TypedLoopKind::While(c) => visit_expr(c, f),
                TypedLoopKind::Range { start, end, .. } => {
                    visit_expr(start, f);
                    visit_expr(end, f);
                }
                TypedLoopKind::Each { iterable, .. } => visit_expr(iterable, f),
                TypedLoopKind::Infinite => {}
            }
            visit_block(body, f);
        }
        TypedStmt::Match { scrutinee, arms } => {
            visit_expr(scrutinee, f);
            for a in arms {
                a.pattern.exprs(&mut |e| visit_expr(e, f));
                if let Some(g) = &a.guard {
                    visit_expr(g, f);
                }
                visit_block(&a.body, f);
            }
        }
        TypedStmt::Defer(s) | TypedStmt::ErrDefer(s) => visit_stmt(s, f),
        TypedStmt::Block(b) => visit_block(b, f),
        TypedStmt::Panic { msg, .. } => {
            f(Seen::Stops);
            msg.iter().for_each(|e| visit_expr(e, f));
        }
        TypedStmt::Return(None) | TypedStmt::Break(_) | TypedStmt::Continue(_) => {}
    }
}

pub(crate) fn visit_expr<'t>(e: &'t TypedExpr, f: &mut dyn FnMut(Seen<'t>)) {
    f(Seen::Expr(e));
    use TypedExprKind as K;
    match &e.kind {
        K::OptWrap(x) | K::OptHas(x) | K::OptValue(x) | K::Unary { expr: x, .. } | K::SlicePtr(x) | K::SliceLen(x)
        | K::Deref(x) | K::AddrOf(x) | K::Cast { expr: x, .. } | K::Err(x) | K::Try(x) | K::Ok(Some(x)) => visit_expr(x, f),
        K::Binary { left, right, .. } => {
            visit_expr(left, f);
            visit_expr(right, f);
        }
        K::Call { args, .. } | K::CallExtern { args, .. } | K::Intrinsic { args, .. } | K::ArrayLit(args) => {
            args.iter().for_each(|a| visit_expr(a, f))
        }
        K::CallIndirect { callee, args } => {
            visit_expr(callee, f);
            args.iter().for_each(|a| visit_expr(a, f));
        }
        K::MakeInterface { data_ptr, .. } => visit_expr(data_ptr, f),
        K::InterfaceCall { receiver, args, .. } => {
            visit_expr(receiver, f);
            args.iter().for_each(|a| visit_expr(a, f));
        }
        K::Field { base, .. } | K::BitField { base, .. } => visit_expr(base, f),
        K::Index { base, index } => {
            visit_expr(base, f);
            visit_expr(index, f);
        }
        K::SliceExpr { base, start, end } => {
            visit_expr(base, f);
            if let Some(s) = start {
                visit_expr(s, f);
            }
            if let Some(x) = end {
                visit_expr(x, f);
            }
        }
        K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => fields.iter().for_each(|(_, x)| visit_expr(x, f)),
        K::ArrayRepeat { val, .. } => visit_expr(val, f),
        K::Catch { expr, handler, .. } => {
            visit_expr(expr, f);
            visit_block(handler, f);
        }
        K::IfExpr { cond, then_expr, else_expr } => {
            visit_expr(cond, f);
            visit_expr(then_expr, f);
            visit_expr(else_expr, f);
        }
        K::MatchExpr { scrutinee, arms } => {
            visit_expr(scrutinee, f);
            for a in arms {
                a.pattern.exprs(&mut |e| visit_expr(e, f));
                if let Some(g) = &a.guard {
                    visit_expr(g, f);
                }
                visit_expr(&a.body, f);
            }
        }
        K::Bits { x, n, .. } => {
            visit_expr(x, f);
            visit_expr(n, f);
        }
        K::Block { body, value } => {
            visit_block(body, f);
            visit_expr(value, f);
        }
        K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Local(_) | K::Global(_) | K::FnRef(_)
        | K::ExternRef(_) | K::Ok(None) => {}
    }
}

/// Bytes `off..off + len` may point into `s` too: whether that is new.
fn put(parts: &mut Parts, off: usize, len: usize, s: &Set) -> bool {
    let i = match parts.iter().position(|(o, l, _)| *o == off && *l == len) {
        Some(i) => i,
        None => {
            parts.push((off, len, Set::new()));
            parts.len() - 1
        }
    };
    let had = parts[i].2.len();
    parts[i].2.extend(s);
    parts[i].2.len() > had
}

/// What a value taken apart by a pattern may point into.
enum Taken {
    /// All of it as one.
    Whole(Set),
    /// Each field of one that is written out, by its bytes.
    Fields(Vec<(usize, usize, Set)>),
    /// Part of a local, from this byte of it on.
    Local(usize, usize),
}

/// Whether a part of a local is, or lies in, an item of an array: which item is not known.
fn in_array(e: &TypedExpr) -> bool {
    match &e.kind {
        TypedExprKind::Field { base, .. } => in_array(base),
        TypedExprKind::Index { .. } => true,
        _ => false,
    }
}

/// Whether a value of `ty` can hold an address.
fn holds_pointer(ty: &Ty, types: &TypeTable) -> bool {
    match ty.base() {
        Ty::Ptr(_) | Ty::Row(_) | Ty::Slice(_) | Ty::Interface(_) => true,
        Ty::Optional(inner) => holds_pointer(inner, types),
        Ty::Array { elem, .. } => holds_pointer(elem, types),
        Ty::Struct(id) => types.structs[*id].fields.iter().any(|f| holds_pointer(&f.ty, types)),
        Ty::Union(id) => types.unions[*id].variants.iter().any(|v| v.payload_tys.iter().any(|t| holds_pointer(t, types))),
        Ty::ErrorUnion { ok, err } => holds_pointer(ok, types) || holds_pointer(err, types),
        _ => false,
    }
}

struct FnAnalysis<'a> {
    program: &'a TypedProgram,
    f: &'a TypedFn,
    summaries: &'a Summaries<'a>,
    by_id: &'a HashMap<FnId, usize>,
    impls: &'a HashMap<(InterfaceId, usize), BTreeSet<FnId>>,
    givers: &'a BTreeSet<usize>,
    /// The names in scope, a list for each open block, innermost last: two locals of one name
    /// in different blocks are two locals.
    scopes: Vec<Vec<(String, usize)>>,
    /// The local each declaration made, in the order a pass over the body meets them, so
    /// that every pass gives a declaration the same local.
    decls: Vec<usize>,
    next_decl: usize,
    /// The same of the values with no name whose address is taken, and how many blocks are open where the
    /// statement being looked at stands, which is where they are.
    nameless: Vec<usize>,
    next_nameless: usize,
    home: usize,
    /// The local last declared under each name, for a name read where no block in scope
    /// declares it, and the locals made for names nothing declared.
    names: HashMap<String, usize>,
    /// Locals, parameters first, and what each may point into, by byte range of the
    /// local (a record's fields are kept apart; `(0, WHOLE)` is the whole value).
    local_names: Vec<String>,
    origins: Vec<Vec<(usize, usize, Set)>>,
    changed: bool,
    /// What the function's result may point into, and its error.
    result: Parts,
    result_error: Set,
    /// The parameters through which it may store a fresh allocation.
    fills: BTreeSet<usize>,
    /// What it leaves of one parameter in what another reaches, as `Summary::keeps`.
    keeps: BTreeSet<(usize, usize)>,
    /// How many blocks were open where each local was declared.
    depth: Vec<usize>,
    /// The locals that are a loop's copy of an item, and those that give out memory.
    copies: BTreeSet<usize>,
    giving: BTreeSet<usize>,
    /// The whole numbers that were given anything but an address: the rest hold one.
    numbers: BTreeSet<usize>,
    /// The locals a `defer` names, which may free what they own when the function returns.
    deferred: BTreeSet<usize>,
    error: Option<Diagnostic>,
    /// The position of the statement being looked at, for messages.
    at: Option<Span>,
}

impl<'a> FnAnalysis<'a> {
    fn new(
        program: &'a TypedProgram,
        f: &'a TypedFn,
        summaries: &'a Summaries<'a>,
        by_id: &'a HashMap<FnId, usize>,
        impls: &'a HashMap<(InterfaceId, usize), BTreeSet<FnId>>,
        givers: &'a BTreeSet<usize>,
    ) -> Self {
        let mut fa = FnAnalysis {
            program,
            f,
            summaries,
            by_id,
            impls,
            givers,
            scopes: vec![Vec::new()],
            decls: Vec::new(),
            next_decl: 0,
            nameless: Vec::new(),
            next_nameless: 0,
            home: 1,
            names: HashMap::default(),
            local_names: Vec::new(),
            origins: Vec::new(),
            changed: false,
            result: Parts::new(),
            numbers: BTreeSet::new(),
            result_error: Set::new(),
            fills: BTreeSet::new(),
            keeps: BTreeSet::new(),
            depth: Vec::new(),
            copies: BTreeSet::new(),
            giving: BTreeSet::new(),
            deferred: BTreeSet::new(),
            error: None,
            at: None,
        };
        for (i, (name, ty)) in f.params.iter().enumerate() {
            let n = fa.new_local(name);
            fa.scopes[0].push((name.clone(), n));
            if let Ty::Struct(id) = ty.base() {
                for (k, field) in program.types.structs[*id].fields.iter().enumerate() {
                    let origin = if holds_pointer(&field.ty, &program.types) { field_of(i, k) } else { i };
                    fa.add_range(n, field.offset, program.types.size_of(&field.ty), &Set::from([Origin::Param(origin)]));
                }
            } else {
                fa.add(n, &Set::from([Origin::Param(i)]));
            }
            // Of a number that is given it is not known.
            fa.numbers.insert(n);
        }
        fa
    }

    fn new_local(&mut self, name: &str) -> usize {
        let n = self.origins.len();
        self.names.insert(name.to_string(), n);
        self.local_names.push(name.to_string());
        self.origins.push(Vec::new());
        self.depth.push(self.scopes.len());
        n
    }

    /// The local a declaration of `name` makes, in the innermost open block. A whole number counts as no
    /// address, but where a `let` gives it one.
    fn declare(&mut self, name: &str) -> usize {
        let n = self.declare_only(name);
        self.numbers.insert(n);
        n
    }

    /// The address of a value with no name, which holds what may point into `held`.
    fn address_of_nameless(&mut self, held: &Set) -> Set {
        let k = self.next_nameless;
        self.next_nameless += 1;
        let n = match self.nameless.get(k) {
            Some(&n) => n,
            None => {
                let n = self.new_local(NAMELESS);
                self.depth[n] = self.home;
                self.nameless.push(n);
                n
            }
        };
        self.add(n, held);
        Set::from([Origin::Local(n)])
    }

    /// Whether local `n` stands for a value the program gave no name: nothing frees what it holds.
    fn is_nameless(&self, n: usize) -> bool {
        self.local_names[n] == NAMELESS || self.local_names[n].starts_with(crate::sema::LOOP_ITER)
    }

    fn declare_only(&mut self, name: &str) -> usize {
        let k = self.next_decl;
        self.next_decl += 1;
        let n = match self.decls.get(k) {
            Some(&n) => {
                self.names.insert(name.to_string(), n);
                n
            }
            None => {
                let n = self.new_local(name);
                self.decls.push(n);
                n
            }
        };
        self.scopes.last_mut().expect("the function's own scope is never closed").push((name.to_string(), n));
        n
    }

    /// The local `name` names here.
    fn local(&mut self, name: &str) -> usize {
        match self.in_scope(name).or_else(|| self.names.get(name).copied()) {
            Some(n) => n,
            None => self.new_local(name),
        }
    }

    fn in_scope(&self, name: &str) -> Option<usize> {
        self.scopes.iter().rev().find_map(|scope| scope.iter().rev().find(|(held, _)| held == name)).map(|x| x.1)
    }

    /// Work out every local's origins (flow-insensitive: until nothing changes).
    fn run(&mut self) {
        loop {
            self.changed = false;
            self.next_decl = 0;
            self.next_nameless = 0;
            self.scopes.truncate(1);
            self.visit_block(&self.f.body);
            if !self.changed {
                break;
            }
        }
    }

    fn add(&mut self, n: usize, s: &Set) {
        self.add_range(n, 0, WHOLE, s);
    }

    /// Bytes `off..off + len` of local `n` may hold pointers into `s`.
    fn add_range(&mut self, n: usize, off: usize, len: usize, s: &Set) {
        // A local holding a pointer into memory it owns itself takes that memory along
        // when it is returned or copied.
        let s: Set = s.iter().copied().filter(|o| *o != Origin::Owned(n)).collect();
        if s.is_empty() {
            return;
        }
        self.changed |= put(&mut self.origins[n], off, len, &s);
    }

    /// What any part of local `n` may point into.
    fn read_all(&self, n: usize) -> Set {
        self.origins[n].iter().flat_map(|(_, _, s)| s.iter().copied()).collect()
    }

    /// What bytes `off..off + len` of local `n` may point into.
    fn read_range(&self, n: usize, off: usize, len: usize) -> Set {
        let end = off.saturating_add(len);
        self.origins[n]
            .iter()
            .filter(|(o, l, _)| *o < end && off < o.saturating_add(*l))
            .flat_map(|(_, _, s)| s.iter().copied())
            .collect()
    }

    /// The local an lvalue is a part of by value, and that part's byte range.
    fn path(&mut self, e: &TypedExpr) -> Option<(usize, usize, usize)> {
        match &e.kind {
            TypedExprKind::Local(name) => Some((self.local(name), 0, WHOLE)),
            TypedExprKind::Field { base, offset, is_ptr_auto_deref: false } => {
                let (n, off, _) = self.path(base)?;
                Some((n, off.saturating_add(*offset), self.program.types.size_of(&e.ty)))
            }
            // The element is not known: the whole array.
            TypedExprKind::Index { base, .. } if matches!(base.ty, Ty::Array { .. }) => self.path(base),
            _ => None,
        }
    }

    fn visit_block(&mut self, b: &TypedBlock) {
        self.scopes.push(Vec::new());
        self.visit_stmts(b);
        self.scopes.pop();
    }

    /// The statements of a block whose scope the caller opened.
    fn visit_stmts(&mut self, b: &TypedBlock) {
        for (i, s) in b.stmts.iter().enumerate() {
            if let Some(p) = b.positions.get(i) {
                self.at = Some(*p);
            }
            self.visit_stmt(s);
        }
    }

    fn visit_stmt(&mut self, s: &TypedStmt) {
        let outer = std::mem::replace(&mut self.home, self.scopes.len());
        self.visit_stmt_inner(s);
        self.home = outer;
    }

    fn visit_stmt_inner(&mut self, s: &TypedStmt) {
        match s {
            TypedStmt::Let { name, ty, init, .. } => {
                // The value is read before the name is in scope: `let p = p` reads an outer `p`.
                let parts = self.eval_parts(init);
                let address = self.is_address(init);
                let n = self.declare_only(name);
                if !address {
                    self.changed |= self.numbers.insert(n);
                }
                if matches!(ty.base(), Ty::Struct(id) if self.givers.contains(id)) {
                    self.giving.insert(n);
                }
                let holds = holds_pointer(ty, &self.program.types);
                for (off, len, v) in parts {
                    if holds {
                        self.outlived(&v, n);
                    }
                    self.add_range(n, off, len, &v);
                }
            }
            TypedStmt::LetPattern { pattern, init, .. } => {
                let v = self.matched(init, std::iter::once(&**pattern));
                self.bind_taken(pattern, &v, self.scopes.len());
            }
            TypedStmt::Assign { target, value, .. } => {
                if let TypedExprKind::Local(name) = &target.kind
                    && !self.is_address(value)
                {
                    let n = self.local(name);
                    self.changed |= self.numbers.insert(n);
                }
                let v = self.eval_parts(value);
                self.store(target, &v);
            }
            TypedStmt::Expr(e) | TypedStmt::Assert { cond: e, .. } => {
                self.eval(e);
            }
            TypedStmt::If { cond, then_block, else_block } => {
                self.eval(cond);
                self.visit_block(then_block);
                if let Some(b) = else_block {
                    self.visit_block(b);
                }
            }
            TypedStmt::Loop { kind, body, .. } => {
                // The loop's own names are in scope for its body alone.
                let level = self.scopes.len();
                self.scopes.push(Vec::new());
                match &**kind {
                    TypedLoopKind::While(c) => {
                        self.eval(c);
                    }
                    TypedLoopKind::Range { var, start, end, .. } => {
                        self.eval(start);
                        self.eval(end);
                        self.declare(var);
                    }
                    TypedLoopKind::Each { index_var, var, view, iterable, elem_ty } => {
                        // Each element is read from the slice's memory, or pointed to in it.
                        let it = self.eval(iterable);
                        // What the items lie in is there till the loop ends.
                        self.outlived_at(&it, var, level);
                        let elems = if *view { it } else { self.deep(&it, elem_ty) };
                        if let Some(index) = index_var {
                            self.declare(index);
                        }
                        let n = self.declare(var);
                        if !*view {
                            self.copies.insert(n);
                        }
                        if holds_pointer(elem_ty, &self.program.types) {
                            self.outlived_at(&elems, var, level);
                        }
                        self.add(n, &elems);
                    }
                    TypedLoopKind::Infinite => {}
                }
                self.visit_block(body);
                self.scopes.pop();
            }
            TypedStmt::Match { scrutinee, arms } => {
                let v = self.matched(scrutinee, arms.iter().map(|a| &a.pattern));
                let level = self.scopes.len();
                for a in arms {
                    self.scopes.push(Vec::new());
                    self.bind_taken(&a.pattern, &v, level);
                    if let Some(g) = &a.guard {
                        self.eval(g);
                    }
                    self.visit_block(&a.body);
                    self.scopes.pop();
                }
            }
            TypedStmt::Defer(s) => {
                visit_stmt(s, &mut |seen| {
                    if let Seen::Expr(TypedExpr { kind: TypedExprKind::Local(name), .. }) = seen
                        && let Some(n) = self.in_scope(name)
                    {
                        self.changed |= self.deferred.insert(n);
                    }
                });
                self.visit_stmt(s)
            }
            TypedStmt::ErrDefer(s) => self.visit_stmt(s),
            TypedStmt::Block(b) => self.visit_block(b),
            TypedStmt::Return(Some(e)) => {
                let (value, error) = self.eval_result(e);
                for (off, len, s) in &value {
                    put(&mut self.result, *off, *len, s);
                }
                self.result_error.extend(error.iter().copied());
                let v = together(&value).union(&error).copied().collect();
                if holds_pointer(&self.f.ret, &self.program.types) {
                    self.check_leaving(&v, Leaving::Return);
                }
            }
            TypedStmt::Panic { msg: Some(e), .. } => {
                self.eval(e);
            }
            TypedStmt::Return(None) | TypedStmt::Break(_) | TypedStmt::Continue(_) | TypedStmt::Panic { msg: None, .. } => {}
        }
    }

    /// What each field written out may point into, by its bytes.
    fn fields(&mut self, fields: &[(usize, TypedExpr)]) -> Parts {
        let mut parts = Vec::new();
        for (off, x) in fields {
            let v = self.eval(x);
            if holds_pointer(&x.ty, &self.program.types) {
                parts.push((*off, self.program.types.size_of(&x.ty), v));
            }
        }
        // A local that is itself one of the fields takes the memory it owns along, unless a `defer` may
        // free it: what the other fields point into there is owned by whoever holds the record.
        for (_, x) in fields {
            if let TypedExprKind::Local(name) = &x.kind
                && matches!(x.ty.base(), Ty::Struct(_) | Ty::Union(_) | Ty::Array { .. })
                && let n = self.local(name)
                && !self.deferred.contains(&n)
            {
                for (_, _, v) in &mut parts {
                    if v.remove(&Origin::Owned(n)) {
                        v.insert(Origin::Fresh);
                    }
                }
            }
        }
        parts
    }

    /// What the names of `patterns`, matched against `e`, may point into.
    fn matched<'p>(&mut self, e: &TypedExpr, patterns: impl Iterator<Item = &'p TypedPattern> + Clone) -> Taken {
        // A pattern that takes a value apart by its fields and holds no place in it: each to its own.
        if patterns.clone().any(|p| matches!(p, TypedPattern::Parts(_))) && !patterns.clone().any(|p| p.points_in()) {
            if let TypedExprKind::StructLit { fields, .. } = &e.kind {
                return Taken::Fields(self.fields(fields));
            }
            if let Some((n, off, _)) = self.path(e) {
                self.eval(e);
                return Taken::Local(n, off);
            }
        }
        Taken::Whole(self.matched_whole(e, patterns))
    }

    fn matched_whole<'p>(&mut self, e: &TypedExpr, patterns: impl Iterator<Item = &'p TypedPattern> + Clone) -> Set {
        let mut v = self.eval(e);
        // Matched through the pointer, what is bound is what it points at.
        if patterns.clone().any(|p| matches!(p, TypedPattern::Through(_)))
            && let Ty::Ptr(to) = &e.ty
        {
            v = self.eval(&TypedExpr { ty: (**to).clone(), kind: TypedExprKind::Deref(Box::new(e.clone())), at: NOWHERE });
            if patterns.clone().any(|p| p.bindings().iter().any(|b| b.view)) {
                v.extend(self.eval(e));
            }
        }
        if patterns.clone().any(|p| p.points_in()) {
            v.extend(self.address(e));
        }
        v
    }

    /// The names of `p` hold what they are matched with, a value that is made with `level` blocks open.
    fn bind_taken(&mut self, p: &TypedPattern, v: &Taken, level: usize) {
        let within = |fa: &Self, off: usize, len: usize| -> Set {
            match v {
                Taken::Whole(v) => v.clone(),
                Taken::Fields(all) => all.iter().filter(|(o, l, _)| *o < off.saturating_add(len) && off < o + l).flat_map(|x| x.2.iter().copied()).collect(),
                Taken::Local(n, at) => fa.read_range(*n, at + off, len),
            }
        };
        if let (TypedPattern::Parts(parts), Taken::Fields(_) | Taken::Local(..)) = (p, v) {
            for part in parts {
                let v = within(self, part.off, self.program.types.size_of(&part.ty));
                self.bind_pattern(&part.pattern, &v, level);
            }
        } else {
            let v = within(self, 0, WHOLE);
            self.bind_pattern(p, &v, level);
        }
    }

    fn bind_pattern(&mut self, p: &TypedPattern, v: &Set, level: usize) {
        p.each(&mut |p| {
            if let TypedPattern::Held(h) = p {
                let n = self.declare(&h.name);
                self.add(n, v);
                self.eval(&h.test);
                if let Some((_, rest)) = &h.rest {
                    self.eval(rest);
                }
            }
        });
        for b in p.bindings() {
            if b.view || holds_pointer(&b.ty, &self.program.types) {
                self.outlived_at(v, &b.name, level);
            }
            let n = self.declare(&b.name);
            self.add(n, v);
        }
    }

    /// A value leaving the function: an error if it points into a local or what one owns.
    fn check_leaving(&mut self, v: &Set, how: Leaving) {
        if self.error.is_some() {
            return;
        }
        let Some(o) = v.iter().find(|o| matches!(o, Origin::Local(_) | Origin::Owned(_))) else { return };
        let msg = match (*o, how) {
            (Origin::Local(n) | Origin::Owned(n), how) if self.local_names[n] == NAMELESS => {
                let what = match how {
                    Leaving::Return => "return a pointer or view",
                    Leaving::Global => "store a pointer or view in a global",
                    Leaving::Caller => "store a pointer or view where the caller can reach it",
                };
                format!("cannot {what} into a value made here, which ends with the function; give the value itself, or memory from an allocator")
            }
            // It has no name to tell.
            (Origin::Local(n) | Origin::Owned(n), how) if self.local_names[n].starts_with(crate::sema::LOOP_ITER) => {
                let what = match how {
                    Leaving::Return => "return a pointer or view",
                    Leaving::Global => "store a pointer or view in a global",
                    Leaving::Caller => "store a pointer or view where the caller can reach it",
                };
                format!("cannot {what} into the value made in the loop's line, which ends with the loop; take a copy of the item")
            }
            (Origin::Local(n), Leaving::Return) => format!(
                "cannot return pointer or slice referencing local variable '{}' (would dangle after function returns)",
                self.local_names[n]
            ),
            (Origin::Owned(n), Leaving::Return) => format!(
                "cannot return a pointer or view into memory owned by local '{}': it is freed or lost when the function returns; return '{}' itself, or a copy",
                self.local_names[n], self.local_names[n]
            ),
            (Origin::Local(n), Leaving::Global) => format!(
                "cannot store a pointer to local variable '{}' in a global (would dangle after function returns)",
                self.local_names[n]
            ),
            (Origin::Owned(n), Leaving::Global) => format!(
                "cannot store a pointer or view into memory owned by local '{}' in a global",
                self.local_names[n]
            ),
            (Origin::Local(n), Leaving::Caller) => format!(
                "cannot store a pointer to local variable '{}' where the caller can reach it through a parameter (would dangle after function returns)",
                self.local_names[n]
            ),
            (Origin::Owned(n), Leaving::Caller) => format!(
                "cannot store a pointer or view into memory owned by local '{}' where the caller can reach it through a parameter",
                self.local_names[n]
            ),
            _ => return,
        };
        self.refuse(msg);
    }

    fn refuse(&mut self, msg: String) {
        let span = self.at.unwrap_or_default();
        let file = self.program.files.get(span.file_id()).cloned().unwrap_or_else(|| self.f.file.clone());
        self.error = Some(Diagnostic::new(span, file, msg));
    }

    /// `v`, a value of type `ty` read out of local `n`: a pointer, slice or number read out of
    /// it points into what `n` owns (a view); a whole record, array or choice copied out of it,
    /// or an optional one, carries what it owns along.
    fn owned_by(&self, n: usize, ty: &Ty) -> Set {
        let v = self.read_all(n);
        let mut held = ty;
        loop {
            held = match held {
                Ty::Optional(inner) => inner,
                // Of what comes from a function that may fail only what is freed on the way out is told: whether
                // the rest is this local's, or an allocator's that it holds, is not known.
                Ty::ErrorUnion { ok, .. } if self.deferred.contains(&n) => ok,
                _ => break,
            };
        }
        if matches!(held, Ty::Struct(_) | Ty::Array { .. } | Ty::Union(_) | Ty::ErrorUnion { .. }) {
            return v;
        }
        // What has no name nothing frees: what it holds goes on.
        if self.is_nameless(n) {
            return v;
        }
        v.iter().map(|o| if *o == Origin::Fresh { Origin::Owned(n) } else { *o }).collect()
    }

    /// What a value of type `ty` read through a pointer with origins `v` may point into.
    fn deep(&self, v: &Set, ty: &Ty) -> Set {
        let mut out = Set::new();
        for o in v {
            match *o {
                Origin::Local(n) | Origin::Owned(n) => out.extend(self.owned_by(n, ty)),
                Origin::Param(i) | Origin::ParamDeep(i) => {
                    out.insert(Origin::ParamDeep(i));
                }
                Origin::Fresh => {
                    out.insert(Origin::Fresh);
                }
            }
        }
        out
    }

    /// What the address of lvalue `e` may point into.
    fn address(&mut self, e: &TypedExpr) -> Set {
        use TypedExprKind as K;
        match &e.kind {
            K::Local(name) => {
                let n = self.local(name);
                Set::from([Origin::Local(n)])
            }
            K::Field { base, is_ptr_auto_deref: true, .. } => self.eval(base),
            K::Field { base, .. } => self.address(base),
            K::Index { base, index } => {
                self.eval(index);
                if matches!(base.ty, Ty::Array { .. }) { self.address(base) } else { self.eval(base) }
            }
            K::Deref(p) => self.eval(p),
            K::OptValue(x) => self.address(x),
            K::Global(_) | K::ExternRef(_) => Set::new(),
            K::Cast { expr, .. } => self.address(expr),
            // Not a place: what is pointed at is a copy in the function's own memory.
            _ => {
                let held = self.eval(e);
                self.address_of_nameless(&held)
            }
        }
    }

    /// `v` is put in local `n`, or in what is reached through it: an error if it points into a local of a block
    /// that ends before `n` does, or into memory such a block frees as it ends.
    fn outlived(&mut self, v: &Set, n: usize) {
        if !self.giving.contains(&n) {
            self.outlived_at(v, &self.local_names[n].clone(), self.depth[n]);
        }
    }

    /// The same of a local `into` that goes on where `level` blocks are open.
    fn outlived_at(&mut self, v: &Set, into: &str, level: usize) {
        if self.error.is_some() {
            return;
        }
        let ends = |m: usize| self.depth[m] > level;
        let msg = v.iter().find_map(|o| {
            match *o {
                Origin::Local(m) if ends(m) && self.local_names[m].starts_with(crate::sema::LOOP_ITER) => {
                    Some(format!("cannot keep in `{into}` a pointer into the value made in the loop's line, which ends with the loop, and `{into}` goes on; take a copy of the item"))
                }
                Origin::Local(m) if ends(m) && self.local_names[m] == NAMELESS => {
                    Some(format!("cannot keep in `{into}` a pointer or view into a value made in a block that ends before `{into}` does; keep the value itself, or make it, with a name, where `{into}` is"))
                }
                Origin::Local(m) if ends(m) && self.copies.contains(&m) => {
                    let m = &self.local_names[m];
                    Some(format!("cannot keep the address of `{m}` in `{into}`: `{m}` is a loop's copy of an item, and ends with the turn; `&{m}` in the loop's line is the item itself"))
                }
                Origin::Local(m) if ends(m) => {
                    let m = &self.local_names[m];
                    Some(format!("cannot keep the address of `{m}` in `{into}`: `{m}` ends with its block, and `{into}` goes on"))
                }
                Origin::Owned(m) if ends(m) && self.deferred.contains(&m) => {
                    let m = &self.local_names[m];
                    Some(format!("cannot keep a view into the memory of `{m}` in `{into}`: a `defer` frees it as the block of `{m}` ends, and `{into}` goes on"))
                }
                _ => None,
            }
        });
        if let Some(msg) = msg {
            self.refuse(msg);
        }
    }

    /// What a function called leaves of its arguments in what others of them reach.
    fn keep(&mut self, id: FnId, args: &Args) {
        let Some(&i) = self.by_id.get(&id) else { return };
        let summaries = self.summaries;
        for &(from, to) in &summaries.of(i).keeps {
            let types = &self.program.types;
            let (Some(v), Some(at)) = (args.get(from, types), args.get(to, types)) else { continue };
            for o in &at {
                match *o {
                    Origin::Local(n) | Origin::Owned(n) => self.outlived(&v, n),
                    Origin::Param(k) | Origin::ParamDeep(k) => self.kept(&v, k),
                    Origin::Fresh => {}
                }
            }
        }
    }

    /// `v` is put in what parameter `k` reaches: which other parameters are kept there.
    fn kept(&mut self, v: &Set, k: usize) {
        for o in v {
            if let Origin::Param(j) = *o
                && param_of(j) != param_of(k)
            {
                self.changed |= self.keeps.insert((j, k));
            }
        }
    }

    /// A store of a value that may point into `parts` into lvalue `target`.
    fn store(&mut self, target: &TypedExpr, parts: &Parts) {
        let holds = holds_pointer(&target.ty, &self.program.types);
        let v = &together(parts);
        if let Some((n, off, len)) = self.path(target) {
            if holds {
                self.outlived(v, n);
            }
            if holds && !in_array(target) {
                for (at, l, v) in parts {
                    self.add_range(n, off + at, (*l).min(len.saturating_sub(*at)), v);
                }
            } else {
                self.add_range(n, off, len, v);
            }
            return;
        }
        if self.is_global_lvalue(target) {
            if holds {
                self.check_leaving(v, Leaving::Global);
            }
            return;
        }
        let addr = self.address(target);
        for o in &addr {
            match *o {
                Origin::Local(n) | Origin::Owned(n) => {
                    if holds {
                        self.outlived(v, n);
                    }
                    self.add(n, v)
                }
                Origin::Param(k) | Origin::ParamDeep(k) => {
                    if holds {
                        self.kept(v, k);
                        self.check_leaving(v, Leaving::Caller);
                        if v.contains(&Origin::Fresh) {
                            self.fills.insert(k);
                        }
                    }
                }
                Origin::Fresh => {}
            }
        }
    }

    fn is_global_lvalue(&self, e: &TypedExpr) -> bool {
        match &e.kind {
            TypedExprKind::Global(_) => true,
            TypedExprKind::Field { base, is_ptr_auto_deref: false, .. } => self.is_global_lvalue(base),
            TypedExprKind::Index { base, .. } if matches!(base.ty, Ty::Array { .. }) => self.is_global_lvalue(base),
            _ => false,
        }
    }

    /// A call to `id` storing fresh allocations through some of its arguments: what they point
    /// at comes to own memory (or, for this function's own parameters, is filled in turn).
    fn fill(&mut self, id: FnId, args: &Args) {
        let Some(&i) = self.by_id.get(&id) else { return };
        for &k in &self.summaries.of(i).fills {
            let Some(a) = args.get(k, &self.program.types) else { continue };
            for o in a {
                match o {
                    Origin::Local(n) | Origin::Owned(n) => self.add(n, &Set::from([Origin::Fresh])),
                    Origin::Param(j) | Origin::ParamDeep(j) => {
                        self.fills.insert(j);
                    }
                    Origin::Fresh => {}
                }
            }
        }
    }

    /// A call to `id` with arguments of origins `args`: its summary in terms of them, of the value it gives
    /// and of its error.
    fn apply(&self, id: FnId, args: &Args, ty: &Ty) -> (Parts, Set) {
        let Some(&i) = self.by_id.get(&id) else { return (vec![(0, WHOLE, Set::from([Origin::Fresh]))], Set::new()) };
        let Summary { result, error, .. } = self.summaries.of(i);
        let of_error = if let Ty::ErrorUnion { err, .. } = ty.base() { err } else { ty };
        (result.iter().map(|(off, len, s)| (*off, *len, self.in_terms_of(s, args, ty))).collect(), self.in_terms_of(error, args, of_error))
    }

    fn in_terms_of(&self, result: &Set, args: &Args, ty: &Ty) -> Set {
        let mut out = Set::new();
        for o in result {
            match *o {
                Origin::Param(k) => {
                    if let Some(a) = args.get(k, &self.program.types) {
                        out.extend(a);
                    }
                }
                Origin::ParamDeep(k) => {
                    if let Some(a) = args.get(k, &self.program.types) {
                        out.extend(self.deep(&a, ty));
                    }
                }
                Origin::Fresh => {
                    out.insert(Origin::Fresh);
                }
                Origin::Local(_) | Origin::Owned(_) => {}
            }
        }
        out
    }

    /// Whether a whole number is surely an address: one made from a pointer, or that far from one. What is not a
    /// whole number counts as one, for it is never asked.
    fn is_address(&mut self, e: &TypedExpr) -> bool {
        use crate::ast::BinaryOp as B;
        use TypedExprKind as K;
        if !e.ty.is_int() {
            return true;
        }
        match &e.kind {
            K::Cast { expr, .. } if expr.ty.is_int() => self.is_address(expr),
            K::Cast { expr, .. } => holds_pointer(&expr.ty, &self.program.types),
            K::Binary { op: B::Add, left, right, .. } => self.is_address(left) != self.is_address(right),
            K::Binary { op: B::Sub, left, right, .. } => self.is_address(left) && !self.is_address(right),
            K::Local(name) => {
                let n = self.local(name);
                !self.numbers.contains(&n)
            }
            _ => false,
        }
    }

    /// What `e` may point into, a record's fields kept apart where that is known.
    fn eval_parts(&mut self, e: &TypedExpr) -> Parts {
        use TypedExprKind as K;
        match &e.kind {
            _ if !holds_pointer(&e.ty, &self.program.types) => {}
            K::StructLit { fields, .. } => return self.fields(fields),
            K::Local(name) => {
                let n = self.local(name);
                return self.origins[n].clone();
            }
            K::Call { .. } | K::InterfaceCall { .. } if !matches!(e.ty.base(), Ty::ErrorUnion { .. }) => return self.call(e).0,
            K::Try(x) => return self.eval_try(x),
            // The value of a `?T` is at its start.
            K::OptWrap(x) | K::OptValue(x) => return self.eval_parts(x),
            K::IfExpr { .. } | K::MatchExpr { .. } | K::Catch { .. } | K::Block { .. } => return self.one_of(e),
            // A field of what a call gave.
            K::Field { base, offset, is_ptr_auto_deref: false } if self.path(e).is_none() => {
                let end = offset.saturating_add(self.program.types.size_of(&e.ty));
                let parts = self.eval_parts(base).into_iter().filter(|(off, len, _)| *off < end && *offset < off.saturating_add(*len));
                return parts.map(|(off, len, s)| if off < *offset { (0, WHOLE, s) } else { (off - offset, len, s) }).collect();
            }
            _ => {}
        }
        vec![(0, WHOLE, self.eval(e))]
    }

    /// What a value may point into that is that of one of several others, or of a block.
    fn one_of(&mut self, e: &TypedExpr) -> Parts {
        let mut out = Parts::new();
        let mut or = |parts: Parts| parts.iter().for_each(|(off, len, s)| _ = put(&mut out, *off, *len, s));
        match &e.kind {
            TypedExprKind::IfExpr { cond, then_expr, else_expr } => {
                self.eval(cond);
                or(self.eval_parts(then_expr));
                or(self.eval_parts(else_expr));
            }
            TypedExprKind::MatchExpr { scrutinee, arms } => {
                let v = self.matched(scrutinee, arms.iter().map(|a| &a.pattern));
                let level = self.scopes.len();
                for a in arms {
                    self.scopes.push(Vec::new());
                    self.bind_taken(&a.pattern, &v, level);
                    if let Some(g) = &a.guard {
                        self.eval(g);
                    }
                    or(self.eval_parts(&a.body));
                    self.scopes.pop();
                }
            }
            TypedExprKind::Catch { expr, err_binding, handler } => {
                let (value, error) = self.eval_result(expr);
                or(value);
                let level = self.scopes.len();
                self.scopes.push(Vec::new());
                if let Some((name, _)) = err_binding.as_deref() {
                    self.outlived_at(&error, name, level);
                    let n = self.declare(name);
                    self.add(n, &error);
                }
                or(self.block_value(handler));
                self.scopes.pop();
            }
            // The value reads the names the statements before it declared.
            TypedExprKind::Block { body, value } => {
                let at = self.at;
                self.scopes.push(Vec::new());
                self.visit_stmts(body);
                or(self.eval_parts(value));
                self.scopes.pop();
                self.at = at;
            }
            _ => unreachable!("one of several values, or a block"),
        }
        out
    }

    /// The error goes to the caller.
    fn eval_try(&mut self, x: &TypedExpr) -> Parts {
        let (value, error) = self.eval_result(x);
        self.result_error.extend(error.iter().copied());
        self.check_leaving(&error, Leaving::Return);
        value
    }

    fn eval(&mut self, e: &TypedExpr) -> Set {
        let v = self.eval_kind(e);
        // An address is a pointer, or an integer made from one by a cast (pointer
        // arithmetic); a number read out of memory, a float or a `bool` is not one.
        let reads_memory = matches!(e.kind, TypedExprKind::Field { .. } | TypedExprKind::Index { .. } | TypedExprKind::Deref(_));
        if holds_pointer(&e.ty, &self.program.types) || (e.ty.is_int() && !reads_memory) {
            v
        } else {
            Set::new()
        }
    }

    /// What the value `e` holds when all is well may point into, and what its error may. Of one that is no
    /// result there is no error.
    fn eval_result(&mut self, e: &TypedExpr) -> (Parts, Set) {
        use TypedExprKind as K;
        let Ty::ErrorUnion { ok, err } = e.ty.base() else { return (self.eval_parts(e), Set::new()) };
        let (value, error) = match &e.kind {
            K::Ok(Some(x)) => (self.eval_parts(x), Set::new()),
            K::Err(x) => (Parts::new(), self.eval(x)),
            K::Call { .. } | K::InterfaceCall { .. } => self.call(e),
            _ => {
                let v = self.eval(e);
                (vec![(0, WHOLE, v.clone())], v)
            }
        };
        let holds = |ty: &Ty| holds_pointer(ty, &self.program.types);
        (if holds(ok) { value } else { Parts::new() }, if holds(err) { error } else { Set::new() })
    }

    /// A call: what it gives, and its error.
    fn call(&mut self, e: &TypedExpr) -> (Parts, Set) {
        match &e.kind {
            TypedExprKind::Call { fn_id, args } => {
                let a = Args(args.iter().map(|x| (x.ty.clone(), self.eval_parts(x))).collect());
                self.fill(*fn_id, &a);
                self.keep(*fn_id, &a);
                self.apply(*fn_id, &a, &e.ty)
            }
            TypedExprKind::InterfaceCall { receiver, iface_id, method_idx, args, .. } => {
                let mut a = vec![(receiver.ty.clone(), self.eval_parts(receiver))];
                a.extend(args.iter().map(|x| (x.ty.clone(), self.eval_parts(x))));
                let a = Args(a);
                let mut out = (Parts::new(), Set::new());
                if let Some(ids) = self.impls.get(&(*iface_id, *method_idx)) {
                    for id in ids {
                        self.fill(*id, &a);
                        self.keep(*id, &a);
                        let (value, error) = self.apply(*id, &a, &e.ty);
                        for (off, len, s) in value {
                            put(&mut out.0, off, len, &s);
                        }
                        out.1.extend(error);
                    }
                }
                out
            }
            _ => unreachable!("a call"),
        }
    }

    fn eval_kind(&mut self, e: &TypedExpr) -> Set {
        use TypedExprKind as K;
        match &e.kind {
            K::BitField { .. } => unreachable!("the checker rewrites bit fields before this check"),
            K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Global(_) | K::FnRef(_)
            | K::ExternRef(_) | K::Ok(None) => Set::new(),
            K::Local(name) => {
                let n = self.local(name);
                self.read_all(n)
            }
            // A pointer made from a number (an empty collection's aligned pointer, an address
            // kept as an integer) is memory no local's storage holds: a fresh allocation, as the
            // buffer a collection later grows into is.
            K::Cast { expr, target_ty } if !expr.ty.is_ptr() && !expr.ty.is_optional_pointer() && holds_pointer(target_ty, &self.program.types) => {
                let mut v = self.eval(expr);
                v.insert(Origin::Fresh);
                v
            }
            K::Try(x) => together(&self.eval_try(x)),
            K::OptWrap(x) | K::OptValue(x) | K::SlicePtr(x) | K::Cast { expr: x, .. } | K::Err(x)
            | K::Ok(Some(x)) | K::MakeInterface { data_ptr: x, .. } => self.eval(x),
            K::Unary { expr, .. } => self.eval(expr),
            K::OptHas(x) | K::SliceLen(x) => {
                self.eval(x);
                Set::new()
            }
            K::Binary { op, left, right, .. } => {
                let l = self.eval(left);
                let r = self.eval(right);
                use crate::ast::BinaryOp as B;
                // (How far an address is from another is a number.)
                let apart = *op == B::Sub && e.ty.is_int() && self.is_address(left) && self.is_address(right);
                if apart || matches!(op, B::Eq | B::Ne | B::Lt | B::Le | B::Gt | B::Ge | B::And | B::Or) {
                    Set::new()
                } else {
                    l.union(&r).copied().collect()
                }
            }
            K::Call { .. } | K::InterfaceCall { .. } => {
                let (value, error) = self.call(e);
                together(&value).union(&error).copied().collect()
            }
            K::CallExtern { args, .. } => {
                args.iter().for_each(|x| {
                    self.eval(x);
                });
                Set::from([Origin::Fresh])
            }
            K::CallIndirect { callee, args } => {
                self.eval(callee);
                let mut out = Set::from([Origin::Fresh]);
                for x in args {
                    let a = self.eval(x);
                    out.extend(self.deep(&a, &e.ty));
                }
                out
            }
            K::Field { base, is_ptr_auto_deref: true, .. } => {
                let b = self.eval(base);
                self.deep(&b, &e.ty)
            }
            // A field taken straight out of a value is the value it holds: taking a pointer out
            // of a local record hands it on (a move); a view is what is reached through the
            // record's address, as its methods do.
            K::Field { base, .. } => match self.path(e) {
                Some((n, off, len)) => self.read_range(n, off, len),
                None if holds_pointer(&e.ty, &self.program.types) => together(&self.eval_parts(e)),
                None => self.eval(base),
            },
            K::Index { base, index } => {
                self.eval(index);
                let b = self.eval(base);
                if matches!(base.ty, Ty::Array { .. }) { b } else { self.deep(&b, &e.ty) }
            }
            K::SliceExpr { base, start, end } => {
                if let Some(s) = start {
                    self.eval(s);
                }
                if let Some(x) = end {
                    self.eval(x);
                }
                if matches!(base.ty, Ty::Array { .. }) { self.address(base) } else { self.eval(base) }
            }
            K::Deref(p) => {
                let v = self.eval(p);
                self.deep(&v, &e.ty)
            }
            K::AddrOf(lv) => {
                // What is written through it is not known.
                if let K::Local(name) = &lv.kind {
                    let n = self.local(name);
                    self.changed |= self.numbers.insert(n);
                }
                self.address(lv)
            }
            // Only a part that can hold an address carries one into the whole: an integer field
            // copied from a parameter does not make the record point at it.
            K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => {
                self.fields(fields).into_iter().flat_map(|x| x.2).collect()
            }
            K::ArrayLit(xs) | K::Intrinsic { args: xs, .. } => {
                let mut out = Set::new();
                for x in xs {
                    let v = self.eval(x);
                    if matches!(e.kind, K::ArrayLit(_)) && !holds_pointer(&x.ty, &self.program.types) {
                        continue;
                    }
                    if matches!(e.kind, K::Intrinsic { .. }) {
                        out.extend(self.deep(&v, &e.ty));
                    }
                    out.extend(v);
                }
                out
            }
            K::ArrayRepeat { val, .. } => self.eval(val),
            K::IfExpr { .. } | K::MatchExpr { .. } | K::Catch { .. } | K::Block { .. } => together(&self.one_of(e)),
            K::Bits { x, n, .. } => {
                self.eval(x);
                self.eval(n);
                Set::new()
            }
        }
    }

    /// Visit a block and give what its last expression statement may point into (a `catch`
    /// handler's value).
    fn block_value(&mut self, b: &TypedBlock) -> Parts {
        let saved = self.at;
        let mut out = Parts::new();
        self.scopes.push(Vec::new());
        for (i, s) in b.stmts.iter().enumerate() {
            if let Some(p) = b.positions.get(i) {
                self.at = Some(*p);
            }
            if i + 1 == b.stmts.len()
                && let TypedStmt::Expr(e) = s
            {
                out = self.eval_parts(e);
                continue;
            }
            self.visit_stmt(s);
        }
        self.scopes.pop();
        self.at = saved;
        out
    }
}

#[derive(Debug, Clone, Copy)]
enum Leaving {
    Return,
    Global,
    Caller,
}
