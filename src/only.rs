//! Function values that can only be one function. `heap.Heap.new[Node](alloc, near)` keeps `near` in a field,
//! and `push` and `pop` call what is there; where nothing in the whole program puts anything else in that
//! field, they call `near`, and may have it written in. The same for a parameter every call gives the same.
//!
//! What a field holds is what a record written out or an assignment puts there. A field somebody else may
//! write is left alone: one whose address is taken, one of a record a global holds or foreign code sees,
//! and every one of a foreign convention, as a COM object's are.

use crate::escape::{Seen, visit_block};
use crate::quick::{HashMap, HashSet};
use crate::typed_ast::*;
use crate::types::{FnId, StructId, Ty, TypeTable};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Field(StructId, usize),
    Param(FnId, usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Holds {
    /// The functions of `Work::ways` by this number: one for a function, its methods for an interface.
    One(usize),
    Any,
}

#[derive(Default)]
pub(crate) struct Only {
    ways: Vec<Vec<FnId>>,
    fields: HashMap<(StructId, usize), usize>,
    params: HashMap<FnId, HashMap<String, usize>>,
}

fn own_fn(ty: &Ty) -> bool {
    match ty {
        Ty::Fn { conv, .. } => !conv.is_foreign(),
        Ty::Interface(_) => true,
        _ => false,
    }
}

/// The field `e` names, if it is one.
fn field(e: &TypedExpr) -> Option<(StructId, usize)> {
    let TypedExprKind::Field { base, offset, .. } = &e.kind else { return None };
    match &base.ty {
        Ty::Struct(id) => Some((*id, *offset)),
        Ty::Ptr(to) => match &**to {
            Ty::Struct(id) => Some((*id, *offset)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether reading `e` does nothing else.
fn quiet(e: &TypedExpr) -> bool {
    match &e.kind {
        TypedExprKind::Local(_) | TypedExprKind::Global(_) => true,
        TypedExprKind::Field { base, .. } | TypedExprKind::Deref(base) => quiet(base),
        _ => false,
    }
}

struct Work<'a> {
    types: &'a TypeTable,
    holds: HashMap<Place, Holds>,
    /// What flows on from each place.
    on: HashMap<Place, Vec<Place>>,
    left: Vec<Place>,
    ways: Vec<Vec<FnId>>,
    numbers: HashMap<Vec<FnId>, usize>,
}

impl Work<'_> {
    fn one(&mut self, way: Vec<FnId>) -> Holds {
        if let Some(&n) = self.numbers.get(&way) {
            return Holds::One(n);
        }
        self.ways.push(way.clone());
        self.numbers.insert(way, self.ways.len() - 1);
        Holds::One(self.ways.len() - 1)
    }

    fn put(&mut self, to: Place, what: Holds) {
        let now = match self.holds.get(&to) {
            None => what,
            Some(&had) if had == what => return,
            Some(Holds::Any) => return,
            Some(_) => Holds::Any,
        };
        self.holds.insert(to, now);
        self.left.push(to);
    }

    /// Every field of a function type in a value of `ty`, or behind a pointer in it, may hold anything.
    fn seen_outside(&mut self, ty: &Ty, met: &mut HashSet<StructId>) {
        match ty {
            Ty::Ptr(t) | Ty::Row(t) | Ty::Optional(t) | Ty::Slice(t) | Ty::Array { elem: t, .. } | Ty::Distinct(_, t) => self.seen_outside(t, met),
            Ty::ErrorUnion { ok, err } => {
                self.seen_outside(ok, met);
                self.seen_outside(err, met);
            }
            Ty::Fn { params, ret, .. } => {
                params.iter().for_each(|t| self.seen_outside(t, met));
                self.seen_outside(ret, met);
            }
            Ty::Struct(id) if met.insert(*id) => {
                let types = self.types;
                for f in &types.structs[*id].fields {
                    if own_fn(&f.ty) {
                        self.put(Place::Field(*id, f.offset), Holds::Any);
                    }
                    self.seen_outside(&f.ty, met);
                }
            }
            Ty::Union(id) => {
                let types = self.types;
                // A choice may hold itself.
                let of = StructId::MAX - *id;
                if met.insert(of) {
                    types.unions[*id].variants.iter().flat_map(|v| &v.payload_tys).for_each(|t| self.seen_outside(t, met));
                }
            }
            _ => {}
        }
    }
}

/// What one function says of the places.
enum Told<'a> {
    Given(Place, From),
    /// Its address goes where it is not followed.
    Taken(FnId),
    /// Of a type somebody outside sees.
    Seen(&'a Ty),
    /// One record seen as another, which may be written under the other's names.
    Renamed(&'a Ty),
}

enum From {
    Way(Vec<FnId>),
    Any,
    Place(Place),
}

/// The parameters of `f` that are functions, by name, and what it does with such values.
fn read(f: &TypedFn) -> (HashMap<&str, usize>, Vec<Told<'_>>) {
    let mut own: HashMap<&str, usize> = f.params.iter().enumerate().filter(|(_, x)| own_fn(&x.1)).map(|(i, x)| (&*x.0, i)).collect();
    if !own.is_empty() {
        // A name written to, pointed to or used again is not looked into.
        let mut again: HashSet<String> = HashSet::default();
        names(&f.body, &mut again);
        visit_block(&f.body, &mut |seen| match seen {
            Seen::Assigned(TypedExpr { kind: TypedExprKind::Local(n), .. }) => {
                again.insert(n.clone());
            }
            Seen::Expr(TypedExpr { kind: TypedExprKind::AddrOf(x), .. }) => {
                if let TypedExprKind::Local(n) = &x.kind {
                    again.insert(n.clone());
                }
            }
            _ => {}
        });
        own.retain(|n, _| !again.contains(*n));
    }
    let of = |e: &TypedExpr| match &e.kind {
        TypedExprKind::FnRef(id) => From::Way(vec![*id]),
        TypedExprKind::MakeInterface { method_fn_ids, .. } => From::Way(method_fn_ids.clone()),
        TypedExprKind::Local(n) if own.contains_key(&**n) => From::Place(Place::Param(f.id, own[&**n])),
        _ => field(e).map_or(From::Any, |(s, o)| From::Place(Place::Field(s, o))),
    };
    let mut told = Vec::new();
    // What an assignment gives comes with its target.
    visit_values(&f.body, &mut |to, value| {
        if own_fn(&to.ty)
            && let Some((s, o)) = field(to)
        {
            told.push(Told::Given(Place::Field(s, o), of(value)));
        }
    });
    visit_block(&f.body, &mut |seen| {
        let Seen::Expr(e) = seen else { return };
        match &e.kind {
            TypedExprKind::StructLit { struct_id, fields } => {
                told.extend(fields.iter().filter(|(_, x)| own_fn(&x.ty)).map(|(o, x)| Told::Given(Place::Field(*struct_id, *o), of(x))));
            }
            TypedExprKind::Call { fn_id, args } => {
                told.extend(args.iter().enumerate().filter(|(_, x)| own_fn(&x.ty)).map(|(i, x)| Told::Given(Place::Param(*fn_id, i), of(x))));
            }
            TypedExprKind::AddrOf(x) if own_fn(&x.ty) => {
                told.extend(field(x).map(|(s, o)| Told::Given(Place::Field(s, o), From::Any)));
            }
            TypedExprKind::FnRef(id) => told.push(Told::Taken(*id)),
            TypedExprKind::MakeInterface { method_fn_ids, .. } => told.extend(method_fn_ids.iter().map(|&id| Told::Taken(id))),
            TypedExprKind::Cast { target_ty: Ty::Ptr(to), expr: x, .. } => {
                if let (Ty::Struct(a), Ty::Ptr(from)) = (&**to, &x.ty)
                    && let Ty::Struct(b) = &**from
                    && a != b
                {
                    told.extend([Told::Renamed(to), Told::Renamed(from)]);
                }
            }
            // A function found by name in a library is given what its type says.
            TypedExprKind::Cast { target_ty: t @ Ty::Fn { .. }, .. } => told.push(Told::Seen(t)),
            _ => {}
        }
    });
    (own, told)
}

pub(crate) fn find(p: &TypedProgram) -> Only {
    let mut w = Work { types: &p.types, holds: HashMap::default(), on: HashMap::default(), left: Vec::new(), ways: Vec::new(), numbers: HashMap::default() };
    let mut met = HashSet::default();
    for g in &p.globals {
        w.seen_outside(&g.ty, &mut met);
    }
    for e in &p.externs {
        e.params.iter().chain([&e.ret]).for_each(|t| w.seen_outside(t, &mut met));
    }
    let outside: HashSet<FnId> = p.handed_out.iter().copied().chain(p.dll_exports.iter().map(|e| e.1)).collect();
    for (id, s) in p.types.structs.iter().enumerate() {
        if s.overlay {
            w.seen_outside(&Ty::Struct(id), &mut HashSet::default());
        }
    }
    let mut taken: HashSet<FnId> = outside.clone();
    // A table of functions, `let ALL = [Format { reader: gzip_reader }]`: whoever reads it calls them.
    for g in &p.globals {
        taken.extend(g.init.fns.iter().map(|f| f.1));
        if let Some(q) = &g.pending {
            crate::escape::visit_expr(&q.expr, &mut |seen| {
                let Seen::Expr(e) = seen else { return };
                match &e.kind {
                    TypedExprKind::FnRef(id) => {
                        taken.insert(*id);
                    }
                    TypedExprKind::MakeInterface { method_fn_ids, .. } => taken.extend(method_fn_ids.iter().copied()),
                    _ => {}
                }
            });
        }
    }
    for f in &p.functions {
        if outside.contains(&f.id) || f.conv.is_foreign() {
            f.params.iter().map(|x| &x.1).chain([&f.ret]).for_each(|t| w.seen_outside(t, &mut met));
        }
    }
    let read = crate::share::each(p.functions.iter().collect(), crate::escape::size, read);
    let mut params: Vec<HashMap<&str, usize>> = Vec::with_capacity(p.functions.len());
    for (own, told) in read {
        params.push(own);
        for told in told {
            match told {
                Told::Given(to, From::Way(way)) => {
                    let what = w.one(way);
                    w.put(to, what);
                }
                Told::Given(to, From::Any) => w.put(to, Holds::Any),
                Told::Given(to, From::Place(from)) => {
                    w.on.entry(from).or_default().push(to);
                    if let Some(&h) = w.holds.get(&from) {
                        w.put(to, h);
                    }
                }
                Told::Taken(id) => {
                    taken.insert(id);
                }
                Told::Seen(t) => w.seen_outside(t, &mut met),
                Told::Renamed(t) => w.seen_outside(t, &mut HashSet::default()),
            }
        }
    }
    for &id in &taken {
        for (i, x) in p.functions[id].params.iter().enumerate() {
            if own_fn(&x.1) {
                w.put(Place::Param(id, i), Holds::Any);
            }
        }
    }
    // What nothing is seen to be put into, and is read all the same, was filled by somebody not looked at.
    let unseen: Vec<Place> = w.on.keys().filter(|at| !w.holds.contains_key(*at)).copied().collect();
    let mut left = std::mem::take(&mut w.left);
    let mut told = false;
    loop {
        while let Some(at) = left.pop() {
            let h = w.holds[&at];
            for to in w.on.get(&at).cloned().unwrap_or_default() {
                w.put(to, h);
            }
            left.append(&mut w.left);
        }
        if told {
            break;
        }
        told = true;
        for &at in &unseen {
            if !w.holds.contains_key(&at) {
                w.put(at, Holds::Any);
            }
        }
        left.append(&mut w.left);
    }
    let mut out = Only::default();
    for (at, h) in &w.holds {
        let Holds::One(id) = *h else { continue };
        match *at {
            Place::Field(s, o) => {
                out.fields.insert((s, o), id);
            }
            Place::Param(f, i) => {
                let name = &p.functions[f].params[i].0;
                if params[f].contains_key(&**name) {
                    out.params.entry(f).or_default().insert(name.clone(), id);
                }
            }
        }
    }
    out.ways = w.ways;
    out
}

/// Every assignment of a value whole: what is written to, and the value.
fn visit_values(b: &TypedBlock, f: &mut dyn FnMut(&TypedExpr, &TypedExpr)) {
    each_stmt(b, &mut |s| {
        if let TypedStmt::Assign { target, value, .. } = s {
            f(target, value)
        }
    });
}

/// Every name the block declares.
fn names(b: &TypedBlock, out: &mut HashSet<String>) {
    let of = |p: &TypedPattern, out: &mut HashSet<String>| {
        p.each(&mut |p| {
            if let TypedPattern::Bind(b) = p {
                out.insert(b.name.clone());
            }
        })
    };
    each_stmt(b, &mut |s| match s {
        TypedStmt::Let { name, .. } => {
            out.insert(name.clone());
        }
        TypedStmt::LetPattern { pattern, .. } => of(pattern, out),
        TypedStmt::Loop { kind, .. } => match &**kind {
            TypedLoopKind::Range { var, .. } => {
                out.insert(var.clone());
            }
            TypedLoopKind::Each { var, index_var, .. } => {
                out.insert(var.clone());
                out.extend(index_var.clone());
            }
            _ => {}
        },
        TypedStmt::Match { arms, .. } => arms.iter().for_each(|a| of(&a.pattern, out)),
        _ => {}
    });
    crate::escape::walk_block(b, &mut |e| match &e.kind {
        TypedExprKind::MatchExpr { arms, .. } => arms.iter().for_each(|a| of(&a.pattern, out)),
        TypedExprKind::Catch { err_binding: Some(b), .. } => {
            out.insert(b.0.clone());
        }
        _ => {}
    });
}

/// Every statement of the block, those inside others and inside expressions too.
fn each_stmt(b: &TypedBlock, f: &mut dyn FnMut(&TypedStmt)) {
    fn inner(b: &TypedBlock, f: &mut dyn FnMut(&TypedStmt)) {
        b.stmts.iter().for_each(|s| one(s, f));
    }
    fn one(s: &TypedStmt, f: &mut dyn FnMut(&TypedStmt)) {
        f(s);
        match s {
            TypedStmt::If { then_block, else_block, .. } => {
                inner(then_block, f);
                else_block.iter().for_each(|b| inner(b, f));
            }
            TypedStmt::Loop { body, .. } => inner(body, f),
            TypedStmt::Match { arms, .. } => arms.iter().for_each(|a| inner(&a.body, f)),
            TypedStmt::Defer(s) | TypedStmt::ErrDefer(s) => one(s, f),
            TypedStmt::Block(b) => inner(b, f),
            _ => {}
        }
    }
    inner(b, f);
    crate::escape::walk_block(b, &mut |e| match &e.kind {
        TypedExprKind::Block { body, .. } => body.stmts.iter().for_each(|s| one(s, f)),
        TypedExprKind::Catch { handler, .. } => handler.stmts.iter().for_each(|s| one(s, f)),
        _ => {}
    });
}

impl Only {
    /// The one function `e`, in function `here`, can be: for an interface value, its methods.
    pub(crate) fn at(&self, here: FnId, e: &TypedExpr) -> Option<&[FnId]> {
        if !own_fn(&e.ty) || !quiet(e) {
            return None;
        }
        let n = match &e.kind {
            TypedExprKind::Local(n) => self.params.get(&here)?.get(n)?,
            _ => self.fields.get(&field(e)?)?,
        };
        Some(&self.ways[*n])
    }
}
