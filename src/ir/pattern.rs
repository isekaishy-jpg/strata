//! Lowering of patterns: a `match` as one tree of tests.
//!
//! Each arm is a row of tests, each of one part of what is matched. A test is chosen that the first
//! row left asks for, and what it answers leaves rows on both sides: where it holds, those it does
//! not rule out, without what it has settled; where it does not, those that did not need it. So no
//! part is tested twice on the way to an arm, and a tag is read once. A row with nothing left to ask
//! has matched. An arm reached by more than one way is one block that each jumps to, and so is what
//! is left to test where two ways leave the same.
//!
//! Tests are plain compares: `opt::form_switches` makes tables of runs of them.

use crate::quick::{HashMap, HashSet};
use std::rc::Rc;

use super::text_table::{FEWEST, FEWEST_OF_CONSTANTS, TextTable};
use super::*;

/// How many rows alternatives inside one another are written out as; past it they are one test.
const MOST_ROWS: usize = 64;
/// A tree may have this many tests for each test its arms ask for. One that would have more tries
/// its arms one after another from there.
const MOST_TESTS: usize = 4;

/// Where what a pattern is matched against is, and what has been read of it.
#[derive(Clone, Copy, Default)]
struct Matched {
    /// The value, for what is held in a register.
    val: Option<VReg>,
    /// The address it is read at, and its own, which `&name` points at: the one may be a copy's.
    addr: Option<VReg>,
    real: Option<VReg>,
    /// What a pattern chooses by, read already.
    disc: Option<VReg>,
}

impl Matched {
    fn at(addr: VReg, real: Option<VReg>) -> Matched {
        Matched { addr: Some(addr), real, ..Matched::default() }
    }
}

/// Part of what is matched, by its number: 0 is the whole.
type Part = usize;

/// How a part is reached from the one it is in.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Step {
    /// A field of a record, or of the variant with this tag, by its offset and, for a bit field, its
    /// lowest bit and its width.
    Field(i64, usize, Option<(u8, u8)>),
    /// The value of a `?T`.
    Held,
    /// What a pointer points at.
    Behind,
    /// An item, counted from the first, or back from the end: 1 is the last.
    Item(usize),
    Last(usize),
}

/// The parts the patterns speak of: where each is reached from, and its type.
#[derive(Default)]
struct Parts {
    from: Vec<Option<(Part, Step)>>,
    tys: Vec<Ty>,
    known: HashMap<(Part, Step), Part>,
}

impl Parts {
    fn of(ty: &Ty) -> Parts {
        Parts { from: vec![None], tys: vec![ty.clone()], known: HashMap::default() }
    }

    fn step(&mut self, part: Part, step: Step, ty: &Ty) -> Part {
        *self.known.entry((part, step)).or_insert_with(|| {
            self.from.push(Some((part, step)));
            self.tys.push(ty.clone());
            self.from.len() - 1
        })
    }
}

/// What a row binds once it has matched.
#[derive(Clone, Copy)]
enum Bound<'p> {
    Part(Part, &'p Binding),
    /// The items a list does not name.
    Items(Part, &'p TypedList, &'p Binding),
    /// What is left of a text.
    Text(Part, &'p crate::typed_ast::Held),
}

impl Bound<'_> {
    /// Which of a pattern's names it is.
    fn which(&self) -> usize {
        let of = match self {
            Bound::Part(_, b) | Bound::Items(_, _, b) => *b,
            Bound::Text(_, h) => &h.rest.as_ref().unwrap().0,
        };
        of as *const Binding as usize
    }
}

/// One way for an arm to match: the tests left, and what it binds.
#[derive(Clone)]
struct Row<'p> {
    arm: usize,
    tests: Vec<(Part, &'p TypedPattern)>,
    /// The rows of memory still to look into, and the item each has come to: one is looked at when
    /// all before it are known to be there, for a row says nothing of how long it is.
    later: Vec<(Part, &'p TypedList, usize)>,
    binds: Vec<Bound<'p>>,
}

/// What reaching an arm does.
struct Arm<'p> {
    guard: Option<&'p TypedExpr>,
    block: BlockId,
    /// Where that block goes on once its names are bound.
    after: BlockId,
    /// Its names, and whether each that is bound to something in memory is read where that lies.
    scope: Names,
    /// Each of its rows binds the same names to the same parts, which its own block does.
    alike: bool,
    reached: bool,
}

/// Something read before a guard, to be compared after it.
enum Seen {
    /// What a part was chosen by, and where it was read.
    Tested(Part, VReg, VReg),
    /// What a name was bound to: where it lies, and a copy of its bytes.
    Bound(VReg, SlotId, usize),
}

/// What has been read on the way to a test, by the part it is of.
type Read = HashMap<Part, Matched>;

/// The rows left, by their arms and the tests each has left, what is read of what they ask, and
/// where to go when none matches.
type Left = (Vec<(usize, Vec<(Part, usize)>, usize)>, Vec<Option<VReg>>, BlockId);

struct Tree<'p> {
    parts: Parts,
    arms: Vec<Arm<'p>>,
    /// The blocks that settle the rows left, by what they are.
    known: HashMap<Left, BlockId>,
    /// The blocks that bind for rows with nothing left to ask, by the arm and what is bound.
    matched: HashMap<(usize, Vec<usize>), BlockId>,
    /// How many tests may still be written.
    tests: usize,
    /// How many texts are worth a table (`text_table`).
    texts: usize,
    /// The whole, as it was before the first test.
    whole: Matched,
}

/// What an answer to one test says of another of the same part.
enum Then {
    /// It holds, and these stand in its place.
    Holds,
    /// It cannot hold.
    Fails,
    /// It is still to be asked.
    Ask,
}

/// The numbers a test takes, for one of a number or of a length.
fn span(p: &TypedPattern) -> Option<(i128, i128)> {
    match p {
        TypedPattern::Int(v) => Some((*v as i128, *v as i128)),
        TypedPattern::Range { start, end, unsigned: false } => Some((*start as i128, *end as i128)),
        TypedPattern::Range { start, end, unsigned: true } => Some((*start as u64 as i128, *end as u64 as i128)),
        TypedPattern::List(l) => {
            let least = (l.front.len() + l.back.len()) as i128;
            Some((least, if l.rest.is_none() { least } else { i128::MAX }))
        }
        _ => None,
    }
}

/// What `q` is once `p`, of the same part, is known to hold or not to.
fn then(p: &TypedPattern, holds: bool, q: &TypedPattern) -> Then {
    use TypedPattern as P;
    let same = match (p, q) {
        (P::Bool(a), P::Bool(b)) => a == b,
        (P::Null, P::Null) | (P::Some(_), P::Some(_)) => true,
        (P::Null, P::Some(_)) | (P::Some(_), P::Null) => false,
        (P::Variant { tag: a, .. }, P::Variant { tag: b, .. }) => a == b,
        (P::Held(a), P::Held(b)) => match (&a.text, &b.text) {
            (Some((s, s_at)), Some((t, t_at))) => return then_text((s, *s_at), holds, (t, *t_at)),
            _ if std::ptr::eq(a, b) => true,
            _ => return Then::Ask,
        },
        (P::Or(_), _) | (_, P::Or(_)) if std::ptr::eq(p, q) => true,
        _ => {
            // A number of a `u64` past the largest `i64` is written as a negative one.
            let (Some((a, b)), Some((x, y))) = (span(p), span(q)) else { return Then::Ask };
            let wide = |p: &P| matches!(p, P::Range { unsigned: true, .. });
            let (a, b, x, y) = if wide(p) || wide(q) {
                let up = |p: &P, v: i128| if wide(p) || v >= 0 { v } else { v + (1 << 64) };
                (up(p, a), up(p, b), up(q, x), up(q, y))
            } else {
                (a, b, x, y)
            };
            return match holds {
                true if x <= a && b <= y => Then::Holds,
                true if b < x || y < a => Then::Fails,
                false if a <= x && y <= b => Then::Fails,
                _ => Then::Ask,
            };
        }
    };
    match (same, holds) {
        (true, true) => Then::Holds,
        (true, false) | (false, true) => Then::Fails,
        (false, false) => Then::Ask,
    }
}

/// `then` for two texts and where each is looked for.
fn then_text((s, s_at): (&str, TextAt), holds: bool, (t, t_at): (&str, TextAt)) -> Then {
    // Whether a text found at `at` in what is matched, `whole` of it if so, has `t` where it is looked for.
    let within = |s: &str, t: &str, t_at: TextAt| match t_at {
        TextAt::Whole => s == t,
        TextAt::Start => s.starts_with(t),
        TextAt::End => s.ends_with(t),
    };
    if !holds {
        // Whatever has `t` there has `s` as well.
        let implied = match t_at {
            TextAt::Whole => within(t, s, s_at),
            _ => s_at == t_at && within(t, s, s_at),
        };
        return if implied { Then::Fails } else { Then::Ask };
    }
    if s_at == TextAt::Whole {
        return if within(s, t, t_at) { Then::Holds } else { Then::Fails };
    }
    match t_at {
        TextAt::Whole if !within(t, s, s_at) => Then::Fails,
        _ if s_at == t_at && within(s, t, t_at) => Then::Holds,
        _ if s_at == t_at && !within(t, s, s_at) => Then::Fails,
        _ => Then::Ask,
    }
}

/// `row` with `pattern` asked of `part` too: one row, or one for each of its alternatives.
fn ask<'p>(parts: &mut Parts, row: Row<'p>, part: Part, pattern: &'p TypedPattern, room: usize) -> Vec<Row<'p>> {
    let mut row = row;
    match pattern {
        TypedPattern::Wildcard => vec![row],
        TypedPattern::Bind(b) => {
            row.binds.push(Bound::Part(part, b));
            vec![row]
        }
        TypedPattern::Through(inner) => {
            let Ty::Ptr(to) = parts.tys[part].clone() else { unreachable!("only a pointer points") };
            let there = parts.step(part, Step::Behind, &to);
            ask(parts, row, there, inner, room)
        }
        TypedPattern::Parts(fields) => ask_fields(parts, vec![row], part, 0, fields, room),
        TypedPattern::Or(all) if all.len() <= room || !pattern.bindings().is_empty() || row_is_new(&row) => {
            let room = room / all.len().max(1);
            all.iter().flat_map(|p| ask(parts, row.clone(), part, p, room)).collect()
        }
        TypedPattern::List(l) => {
            let (whole, items) = match &parts.tys[part] {
                Ty::Array { .. } => (true, true),
                Ty::Slice(_) => (l.front.is_empty() && l.back.is_empty() && l.rest.is_some(), false),
                _ => {
                    row.later.push((part, l, 0));
                    (true, false)
                }
            };
            if let Some(Some(b)) = &l.rest {
                row.binds.push(Bound::Items(part, l, b));
            }
            if items {
                return ask_items(parts, vec![row], part, l, room);
            }
            if !whole {
                row.tests.push((part, pattern));
            }
            vec![row]
        }
        TypedPattern::Held(h) => {
            if h.rest.is_some() {
                row.binds.push(Bound::Text(part, h));
            }
            row.tests.push((part, pattern));
            vec![row]
        }
        _ => {
            row.tests.push((part, pattern));
            vec![row]
        }
    }
}

/// Whether nothing is asked of `row` yet, so that alternatives add to the rows and do not multiply them.
fn row_is_new(row: &Row) -> bool {
    row.tests.is_empty() && row.later.is_empty()
}

fn ask_fields<'p>(parts: &mut Parts, rows: Vec<Row<'p>>, part: Part, tag: i64, fields: &'p [TypedPart], room: usize) -> Vec<Row<'p>> {
    fields.iter().fold(rows, |rows, x| {
        let there = parts.step(part, Step::Field(tag, x.off, x.bits), &x.ty);
        let room = room / rows.len().max(1);
        rows.into_iter().flat_map(|r| ask(parts, r, there, &x.pattern, room)).collect()
    })
}

fn ask_items<'p>(parts: &mut Parts, rows: Vec<Row<'p>>, part: Part, l: &'p TypedList, room: usize) -> Vec<Row<'p>> {
    let front = l.front.iter().enumerate().map(|(i, p)| (Step::Item(i), p));
    let back = l.back.iter().enumerate().map(|(i, p)| match l.len {
        Some(n) => (Step::Item(n - l.back.len() + i), p),
        None => (Step::Last(l.back.len() - i), p),
    });
    front.chain(back).filter(|(_, p)| !matches!(p, TypedPattern::Wildcard)).fold(rows, |rows, (step, p)| {
        let there = parts.step(part, step, &l.elem);
        let room = room / rows.len().max(1);
        rows.into_iter().flat_map(|r| ask(parts, r, there, p, room)).collect()
    })
}

/// `row` with the next item of a row of memory asked for, where nothing else is left to ask.
fn go_on<'p>(parts: &mut Parts, mut row: Row<'p>) -> Vec<Row<'p>> {
    while row.tests.is_empty() {
        let Some((part, l, at)) = row.later.pop() else { break };
        let Some(p) = l.front.get(at) else { continue };
        row.later.push((part, l, at + 1));
        let there = parts.step(part, Step::Item(at), &l.elem);
        let rows = ask(parts, row, there, p, MOST_ROWS);
        return rows.into_iter().flat_map(|r| go_on(parts, r)).collect();
    }
    vec![row]
}

/// What stands in the place of a test that holds: what it says of the parts inside.
fn inside<'p>(parts: &mut Parts, row: Row<'p>, part: Part, held: &'p TypedPattern) -> Vec<Row<'p>> {
    match held {
        TypedPattern::Some(inner) => {
            let Ty::Optional(of) = parts.tys[part].clone() else { unreachable!("only a `?T` holds a value") };
            let there = parts.step(part, Step::Held, &of);
            ask(parts, row, there, inner, MOST_ROWS)
        }
        TypedPattern::Variant { tag, parts: fields } => ask_fields(parts, vec![row], part, *tag, fields, MOST_ROWS),
        TypedPattern::List(l) => ask_items(parts, vec![row], part, l, MOST_ROWS),
        _ => vec![row],
    }
}

/// What the rows are once `test` of `part` is known to hold: as far as one that matches whatever else
/// there is, for none after it is reached.
fn settle<'p>(parts: &mut Parts, arms: &[Arm], rows: &[Rc<Row<'p>>], part: Part, test: &TypedPattern) -> Vec<Rc<Row<'p>>> {
    let mut out: Vec<Rc<Row<'p>>> = Vec::new();
    'rows: for row in rows {
        if out.last().is_some_and(|r| r.tests.is_empty() && arms[r.arm].guard.is_none()) {
            break;
        }
        let mut held = Vec::new();
        for (i, &(p, q)) in row.tests.iter().enumerate() {
            if p == part {
                match then(test, true, q) {
                    Then::Holds => held.push((i, q)),
                    Then::Fails => continue 'rows,
                    Then::Ask => {}
                }
            }
        }
        if held.is_empty() {
            out.push(row.clone());
            continue;
        }
        let left = row.tests.iter().enumerate().filter(|(i, _)| !held.iter().any(|h| h.0 == *i)).map(|(_, t)| *t).collect();
        let mut rows = vec![Row { tests: left, ..(**row).clone() }];
        for (_, q) in held {
            rows = rows.into_iter().flat_map(|r| inside(parts, r, part, q)).collect();
        }
        out.extend(rows.into_iter().flat_map(|r| go_on(parts, r)).map(Rc::new));
    }
    out
}

/// Leave out of `rows` those that cannot match once `test` of `part` is known not to hold, which is
/// all that says of any.
fn settle_not(rows: &mut Vec<Rc<Row>>, part: Part, test: &TypedPattern) {
    rows.retain(|r| !r.tests.iter().any(|&(p, q)| p == part && matches!(then(test, false, q), Then::Fails)));
}

/// The variable `e` is or is a part of.
pub(super) fn part_of(e: &TypedExpr) -> Option<&str> {
    match &e.kind {
        TypedExprKind::Local(name) => Some(name),
        TypedExprKind::OptValue(of) => part_of(of),
        TypedExprKind::Field { base, is_ptr_auto_deref: false, .. } => part_of(base),
        TypedExprKind::Index { base, .. } if matches!(base.ty.base(), Ty::Array { .. }) => part_of(base),
        _ => None,
    }
}

/// What an arm runs, which may be asked what it does.
pub(super) trait Body {
    fn visit(&self, f: &mut dyn FnMut(crate::escape::Seen));
    /// Whether all it does is give a constant.
    fn is_constant(&self) -> bool;
}

impl Body for TypedBlock {
    fn visit(&self, f: &mut dyn FnMut(crate::escape::Seen)) {
        crate::escape::visit_block(self, f);
    }

    fn is_constant(&self) -> bool {
        match &self.stmts[..] {
            [] => true,
            [TypedStmt::Return(value)] => value.as_ref().is_none_or(Body::is_constant),
            [TypedStmt::Assign { target, value, .. }] => matches!(target.kind, TypedExprKind::Local(_)) && value.is_constant(),
            _ => false,
        }
    }
}

impl Body for TypedExpr {
    fn visit(&self, f: &mut dyn FnMut(crate::escape::Seen)) {
        crate::escape::visit_expr(self, f);
    }

    fn is_constant(&self) -> bool {
        use TypedExprKind as K;
        match &self.kind {
            K::Int(_) | K::Float(_) | K::Bool(_) | K::Char(_) | K::Null => true,
            K::OptWrap(of) => of.is_constant(),
            K::UnionLit { payloads, .. } => payloads.is_empty(),
            _ => false,
        }
    }
}

/// Whether running `body` may change the variable `of`, or without one any memory that is not a
/// variable's alone; `viewed` are the names something in the function has a pointer into.
fn may_change(body: &dyn Body, of: Option<&str>, viewed: &HashSet<String>) -> bool {
    use TypedExprKind as K;
    let own = of.filter(|name| !viewed.contains(*name));
    let mut changed = false;
    body.visit(&mut |seen| {
        changed |= match (seen, own) {
            (crate::escape::Seen::Assigned(to), Some(name)) => part_of(to) == Some(name),
            (crate::escape::Seen::Assigned(to), None) => part_of(to).is_none_or(|name| viewed.contains(name)),
            (crate::escape::Seen::Expr(_), Some(_)) | (crate::escape::Seen::Stops, _) => false,
            (crate::escape::Seen::Expr(e), None) => {
                matches!(e.kind, K::Call { .. } | K::CallExtern { .. } | K::CallIndirect { .. } | K::InterfaceCall { .. } | K::Intrinsic { .. })
            }
        }
    });
    changed
}

impl<'b, 'a> FnBuilder<'b, 'a> {
    /// The arms of a `match`, statement or expression, after its scrutinee: the tests that choose
    /// one, its names and its guard, then its body through `on_body`, which jumps to `merge_bb`
    /// unless it leaves. Ends in the block reached when no arm matches.
    pub(super) fn lower_match_arms<B: Body>(
        &mut self,
        scrutinee: &TypedExpr,
        arms: &[TypedArm<B>],
        merge_bb: BlockId,
        on_body: &mut dyn FnMut(&mut Self, &B),
    ) {
        // Where the `match` is, for the stop a corrupt tag makes.
        let at = self.here();
        let place = scrutinee.is_place();
        let changes = |b: &mut Self, body: &dyn Body| place && may_change(body, part_of(scrutinee), &b.viewed);
        // A guard may run between two tests, so what it can change is copied first.
        let apart = arms.iter().filter_map(|a| a.guard.as_ref()).any(|g| changes(self, g));
        let whole = self.place_matched(scrutinee, arms.iter().any(|a| a.pattern.points_in()), apart);
        let mut chosen = Vec::with_capacity(arms.len());
        for arm in arms {
            // Read where it lies, if nothing changes that while the name is in use and no debugger looks for it.
            let bindings = arm.pattern.bindings();
            let stays = bindings.iter().any(|b| b.ty.is_aggregate()) && (apart || !changes(self, &arm.body));
            // What lies behind a pointer is no part of what is matched, nor of a copy of it.
            let behind = arm.pattern.bound_behind();
            let stays_behind = !behind.is_empty() && !may_change(&arm.body, None, &self.viewed);
            let mut scope = Names::default();
            for b in bindings {
                let stays = if behind.contains(&b.name.as_str()) { stays_behind } else { stays };
                let home = if stays && !self.shows_locals() && b.ty.is_aggregate() && !b.view && !self.viewed.contains(&b.name) { Home::At(self.new_vreg(IrTy::I64)) } else { self.home_of(b) };
                scope.insert(b.name.clone(), (home, b.ty.clone()));
            }
            let block = self.new_block();
            chosen.push(Arm { guard: arm.guard.as_ref(), block, after: block, scope, alike: false, reached: false });
        }
        let end = self.new_block();
        let patterns: Vec<&TypedPattern> = arms.iter().map(|a| &a.pattern).collect();
        self.var_scopes.push(Names::default());
        let texts = if arms.iter().all(|a| a.guard.is_none() && a.body.is_constant()) { FEWEST_OF_CONSTANTS } else { FEWEST };
        let chosen = self.lower_tree(whole, &scrutinee.ty, &patterns, chosen, end, texts);
        self.var_scopes.pop();
        for (arm, mut to) in arms.iter().zip(chosen) {
            if !to.reached {
                self.ir_fn.blocks[to.block].term = Terminator::Jump(end);
                continue;
            }
            self.cur_bb = to.after;
            self.var_scopes.push(std::mem::take(&mut to.scope));
            if self.marks_ends() || self.lowerer.debug_checks {
                let depth = self.open_handler_scope();
                self.mark_ends(&arm.pattern);
                self.hold_bound(&arm.pattern, super::Kept::Bound);
                on_body(self, &arm.body);
                self.close_handler_scope(depth);
            } else {
                on_body(self, &arm.body);
            }
            self.var_scopes.pop();
            if !self.is_terminated() {
                self.set_term(Terminator::Jump(merge_bb));
            }
        }
        self.cur_bb = end;
        // The arms take every value there is, but for the numbers and `bool`s a statement may leave
        // out. So what reaches no arm is no value of its type: it is a choice whose tag names none of
        // its variants, or has one in it, or a `bool` that is neither (memory read as what it does not hold).
        let mut seen = scrutinee.ty.base();
        while let Ty::Ptr(to) = seen {
            seen = to.base();
        }
        if self.lowerer.debug_checks && !self.lowerer.comptime && !seen.is_int() && *seen != Ty::Bool {
            let shown = self.lowerer.prog.types.display_ty(&scrutinee.ty);
            // Whether an arm asks for more than which variant it is.
            let mut within = false;
            for arm in arms {
                arm.pattern.each(&mut |p| {
                    if let TypedPattern::Variant { parts, .. } = p {
                        within |= parts.iter().any(|x| !matches!(x.pattern, TypedPattern::Wildcard | TypedPattern::Bind(_)));
                    }
                });
            }
            let msg = match seen {
                Ty::Union(_) if !within => {
                    format!("corrupt choice in {} ({at}: a `match` on {shown} met a tag that is none of its variants)\n", self.named())
                }
                _ => format!(
                    "corrupt value in {} ({at}: a `match` on {shown} met one that is none of its values: a choice's tag in it names no variant, or a `bool` is neither true nor false)\n",
                    self.named()
                ),
            };
            self.emit_stop(&msg, None);
            let after = self.new_block();
            self.cur_bb = after;
        }
    }

    /// `let` or `var` with a pattern, which cannot fail: its names are bound in the scope it is in.
    pub(super) fn lower_let_pattern(&mut self, pattern: &TypedPattern, init: &TypedExpr, fixed: bool) {
        let whole = self.place_matched(init, pattern.points_in(), false);
        let mut scope = Names::default();
        for b in pattern.bindings() {
            let home = self.home_of(b);
            scope.insert(b.name.clone(), (home, b.ty.clone()));
        }
        let on = self.new_block();
        let arm = Arm { guard: None, block: on, after: on, scope, alike: false, reached: false };
        self.var_scopes.push(Names::default());
        let mut arms = self.lower_tree(whole, &init.ty, &[pattern], vec![arm], on, FEWEST);
        self.var_scopes.pop();
        self.cur_bb = arms[0].after;
        self.var_scopes.last_mut().unwrap().extend(std::mem::take(&mut arms[0].scope));
        self.mark_ends(pattern);
        if fixed {
            self.hold_bound(pattern, super::Kept::Let);
        }
    }

    /// [`super::FnBuilder::hold`] for each name `pattern` just bound.
    fn hold_bound(&mut self, pattern: &TypedPattern, kept: super::Kept) {
        for b in pattern.bindings() {
            if let (Home::Slot(slot), _) = self.lookup_local(&b.name) {
                self.hold(&b.name, &b.ty, slot, kept);
            }
        }
    }

    fn home_of(&mut self, b: &Binding) -> Home {
        let types = self.lowerer.prog.types;
        let slot = self.new_slot(types.size_of(&b.ty), types.align_of(&b.ty));
        self.name_slot(slot, format!("`{}`", b.name));
        self.declare_local(slot, &b.name, &b.ty);
        Home::Slot(slot)
    }

    /// The names `pattern` just bound end with the innermost scope.
    fn mark_ends(&mut self, pattern: &TypedPattern) {
        for b in pattern.bindings() {
            if let (Home::Slot(slot), _) = self.lookup_local(&b.name) {
                self.mark_end(slot);
            }
        }
    }

    /// `e`, which a pattern is matched against, worked out once: a place where it lies, unless
    /// something may change it before the last test, when a copy is matched (`apart`), and anything
    /// else in memory of its own.
    fn place_matched(&mut self, e: &TypedExpr, points_in: bool, apart: bool) -> Matched {
        let real = (points_in || e.ty.is_aggregate() && e.is_place()).then(|| self.lower_lvalue(e));
        if !e.ty.is_aggregate() {
            let val = match real {
                Some(at) => {
                    let v = self.new_vreg(IrLowerer::ir_ty_of(&e.ty));
                    self.load_as(v, at, &e.ty);
                    v
                }
                None => self.lower_scalar(e),
            };
            return Matched { val: Some(val), real, ..Matched::default() };
        }
        match real {
            Some(at) if apart => Matched::at(self.copied(at, &e.ty), real),
            Some(at) => Matched::at(at, real),
            None => {
                let types = self.lowerer.prog.types;
                let slot = self.new_slot(types.size_of(&e.ty), types.align_of(&e.ty).max(8));
                let addr = self.slot_addr(slot);
                self.lower_expr_into(e, addr);
                Matched::at(addr, None)
            }
        }
    }

    /// The tests that choose among `patterns`, from the block reached: to the block of the arm that
    /// matches, or to `end`.
    fn lower_tree<'p>(&mut self, whole: Matched, ty: &Ty, patterns: &[&'p TypedPattern], arms: Vec<Arm<'p>>, end: BlockId, texts: usize) -> Vec<Arm<'p>> {
        let mut parts = Parts::of(ty);
        let mut rows = Vec::new();
        let mut arms = arms;
        for (arm, pattern) in patterns.iter().enumerate() {
            let row = Row { arm, tests: Vec::new(), later: Vec::new(), binds: Vec::new() };
            let mine: Vec<Row> = ask(&mut parts, row, 0, pattern, MOST_ROWS).into_iter().flat_map(|r| go_on(&mut parts, r)).collect();
            let mut apart = arms[arm].guard.is_some();
            pattern.each(&mut |p| apart |= matches!(p, TypedPattern::Or(_)) && !p.bindings().is_empty());
            arms[arm].alike = !apart;
            rows.extend(mine.into_iter().map(Rc::new));
        }
        let asked: usize = rows.iter().map(|r| r.tests.len() + r.later.iter().map(|l| l.1.front.len()).sum::<usize>()).sum();
        let mut tree = Tree { parts, arms, known: HashMap::default(), matched: HashMap::default(), tests: 64 + MOST_TESTS * asked, texts, whole };
        self.lower_rows(&mut tree, rows, Read::from_iter([(0, whole)]), end);
        tree.arms
    }

    /// The tests that settle `rows`, from the block reached.
    fn lower_rows<'p>(&mut self, tree: &mut Tree<'p>, rows: Vec<Rc<Row<'p>>>, read: Read, end: BlockId) {
        let (mut rows, mut read) = (rows, read);
        // The parts known not to be of these variants.
        let mut not: HashMap<Part, HashSet<i64>> = HashMap::default();
        let mut last = None;
        loop {
            let Some(first) = rows.first().cloned() else {
                self.set_term(Terminator::Jump(end));
                return;
            };
            if first.tests.is_empty() {
                if tree.arms[first.arm].guard.is_none() {
                    let to = self.matched_block(tree, &first);
                    self.set_term(Terminator::Jump(to));
                    return;
                }
                let on = self.new_block();
                self.lower_guard(tree, &first, &read, on);
                rows.remove(0);
                self.cur_bb = on;
                continue;
            }
            // Of what the first row asks, the part most of the rows ask of: the one just tested, if
            // it is as good, so that the tests of a part stand together.
            let asks = |part: Part| rows.iter().filter(|r| r.tests.iter().any(|t| t.0 == part)).count();
            let &(part, test) = if first.tests.len() == 1 || tree.tests == 0 {
                &first.tests[0]
            } else {
                first.tests.iter().rev().max_by_key(|t| (asks(t.0), Some(t.0) == last)).unwrap()
            };
            last = Some(part);
            if tree.tests > 0
                && matches!(test, TypedPattern::Held(h) if matches!(h.text, Some((_, TextAt::Whole))))
                && let Some(miss) = self.lower_text_table(tree, &rows, part, &mut read, end)
            {
                rows = miss;
                continue;
            }
            tree.tests = tree.tests.saturating_sub(1);
            // One after another, once there are too many: what the first row's test says of the rest
            // is not followed, but for the row itself.
            let in_order = tree.tests == 0;
            let yes = settle(&mut tree.parts, &tree.arms, if in_order { &rows[..1] } else { &rows }, part, test);
            let mut no = std::mem::take(&mut rows);
            if in_order {
                no.remove(0);
            } else {
                settle_not(&mut no, part, test);
            }
            let certain = !self.lowerer.debug_checks && {
                let one = match (test, tree.parts.tys[part].base()) {
                    (TypedPattern::Variant { tag, .. }, Ty::Union(uid)) => Some((*tag, self.lowerer.prog.types.unions[*uid].variants.len())),
                    (TypedPattern::Variant { tag, .. }, _) => Some((*tag, 2)),
                    (TypedPattern::Bool(b), _) => Some((*b as i64, 2)),
                    (TypedPattern::Null, _) => Some((0, 2)),
                    (TypedPattern::Some(_), _) => Some((1, 2)),
                    // Of a number, a text or many alternatives at once it says nothing of a variant (BUG 785).
                    _ => None,
                };
                one.is_some_and(|(tag, of)| {
                    let not = not.entry(part).or_default();
                    not.insert(tag);
                    not.len() == of
                })
            };
            if certain {
                rows = yes;
                if in_order {
                    rows.extend(no);
                }
                continue;
            }
            let no_bb = if no.is_empty() {
                end
            } else if in_order {
                self.block_of_rest(tree, no.clone(), end)
            } else {
                self.new_block()
            };
            // What is read to test it is read on both ways.
            let yes_bb = self.lower_test(tree, part, test, &mut read, no_bb);
            self.cur_bb = yes_bb;
            self.settle_in_block(tree, yes, read.clone(), if in_order { no_bb } else { end });
            if in_order || no.is_empty() {
                return;
            }
            self.cur_bb = no_bb;
            rows = no;
        }
    }

    /// The texts `rows` ask `part` to be, looked up in one table, each going on to what it leaves: the
    /// rows left where it is none of them, from the block reached. `None` where they are too few.
    fn lower_text_table<'p>(&mut self, tree: &mut Tree<'p>, rows: &[Rc<Row<'p>>], part: Part, read: &mut Read, end: BlockId) -> Option<Vec<Rc<Row<'p>>>> {
        if self.lowerer.comptime {
            return None;
        }
        let mut texts: Vec<(&'p TypedPattern, &'p crate::typed_ast::Held, Vec<u8>)> = Vec::new();
        let mut seen = HashSet::default();
        for &(p, test) in rows.iter().flat_map(|r| &r.tests) {
            if p == part
                && let TypedPattern::Held(h) = test
                && let Some((text, TextAt::Whole)) = &h.text
                && !text.is_empty()
                && seen.insert(text)
            {
                texts.push((test, h, text.chars().map(|c| c as u8).collect()));
            }
        }
        if texts.len() < tree.texts {
            return None;
        }
        let table = TextTable::of(&texts.iter().map(|t| t.2.clone()).collect::<Vec<_>>())?;
        let place = self.place_of(&tree.parts, part, read);
        let ty = tree.parts.tys[part].clone();
        let (from, len) = self.items_at(place, &ty);
        let miss = self.new_block();
        let found = self.lower_text_place(&table, from, len.expect("a text has a length"), miss);
        let mut left = rows.to_vec();
        for (i, (test, h, bytes)) in texts.iter().enumerate() {
            tree.tests = tree.tests.saturating_sub(1);
            let yes = settle(&mut tree.parts, &tree.arms, rows, part, test);
            settle_not(&mut left, part, test);
            let mut next = None;
            if i + 1 < texts.len() {
                let (then_bb, else_bb) = (self.new_block(), self.new_block());
                let cond = self.number(BinaryOp::Eq, found, table.places[i] as i64, false);
                self.set_term(Terminator::Branch { cond, then_bb, else_bb });
                self.cur_bb = then_bb;
                next = Some(else_bb);
            }
            if bytes.len() > 16 {
                let then_bb = self.new_block();
                self.hold_part(h, place);
                let cond = self.lower_scalar(&h.test);
                self.set_term(Terminator::Branch { cond, then_bb, else_bb: miss });
                self.cur_bb = then_bb;
            }
            self.settle_in_block(tree, yes, read.clone(), end);
            self.cur_bb = next.unwrap_or(miss);
        }
        Some(left)
    }

    /// Go on with `rows` from the block reached: by a jump, where what is left to ask and what is
    /// read of it are what they were on another way here.
    fn settle_in_block<'p>(&mut self, tree: &mut Tree<'p>, rows: Vec<Rc<Row<'p>>>, read: Read, end: BlockId) {
        if rows.first().is_none_or(|r| r.tests.is_empty()) {
            return self.lower_rows(tree, rows, read, end);
        }
        let mut of: Vec<Part> = rows.iter().flat_map(|r| r.tests.iter().map(|t| t.0)).collect();
        of.sort_unstable();
        of.dedup();
        // Each part asked of, and those it is reached through.
        let mut i = 0;
        while i < of.len() {
            if let Some((from, _)) = tree.parts.from[of[i]]
                && !of.contains(&from)
            {
                of.push(from);
            }
            i += 1;
        }
        let have = of.iter().flat_map(|p| read.get(p).map_or([None; 4], |m| [m.val, m.addr, m.real, m.disc])).collect();
        let left = rows
            .iter()
            .map(|r| {
                let tests = r.tests.iter().map(|&(p, t)| (p, t as *const TypedPattern as usize));
                (r.arm, tests.chain(r.binds.iter().map(|b| (Part::MAX, b.which()))).collect(), r.later.iter().map(|l| l.2).sum())
            })
            .collect();
        let key = (left, have, end);
        if let Some(&bb) = tree.known.get(&key) {
            self.set_term(Terminator::Jump(bb));
            return;
        }
        let bb = self.new_block();
        self.set_term(Terminator::Jump(bb));
        self.cur_bb = bb;
        tree.known.insert(key, bb);
        // Of anything else read by now, another way here may have read nothing.
        let mut read = read;
        read.retain(|p, _| of.contains(p));
        self.lower_rows(tree, rows, read, end);
    }

    /// The block that tries `rows` one after another, knowing nothing of them.
    fn block_of_rest<'p>(&mut self, tree: &mut Tree<'p>, rows: Vec<Rc<Row<'p>>>, end: BlockId) -> BlockId {
        let back = self.cur_bb;
        let bb = self.new_block();
        self.cur_bb = bb;
        let whole = tree.whole;
        self.settle_in_block(tree, rows, Read::from_iter([(0, whole)]), end);
        self.cur_bb = back;
        bb
    }

    /// The block that binds the names of a row that has matched and goes to its arm.
    fn matched_block<'p>(&mut self, tree: &mut Tree<'p>, row: &Row<'p>) -> BlockId {
        let arm = &mut tree.arms[row.arm];
        let (block, first) = (arm.block, !std::mem::replace(&mut arm.reached, true));
        if arm.alike && !first || row.binds.is_empty() {
            return block;
        }
        let back = self.cur_bb;
        let to = if arm.alike {
            block
        } else {
            let of = (row.arm, row.binds.iter().map(Bound::which).collect());
            if let Some(&bb) = tree.matched.get(&of) {
                return bb;
            }
            let bb = self.new_block();
            tree.matched.insert(of, bb);
            bb
        };
        self.cur_bb = to;
        // From the whole alone: what was read on one way here was not on another.
        let mut read = Read::from_iter([(0, tree.whole)]);
        self.bind_row(tree, row, &mut read);
        if to != block {
            self.set_term(Terminator::Jump(block));
        } else {
            tree.arms[row.arm].after = self.cur_bb;
        }
        self.cur_bb = back;
        to
    }

    /// Bind the names of `row`, and go to its arm if its guard holds, or else to `fail`.
    fn lower_guard<'p>(&mut self, tree: &mut Tree<'p>, row: &Row<'p>, read: &Read, fail: BlockId) {
        let mut read = read.clone();
        self.bind_row(tree, row, &mut read);
        let checked = self.lowerer.debug_checks && !self.lowerer.comptime && may_change(tree.arms[row.arm].guard.unwrap(), None, &self.viewed);
        let seen = if checked { self.seen_behind(&tree.parts, row, &read) } else { Vec::new() };
        let arm = &mut tree.arms[row.arm];
        arm.reached = true;
        let (guard, block, scope) = (arm.guard.unwrap(), arm.block, arm.scope.clone());
        self.var_scopes.push(scope);
        let cond = self.lower_scalar(guard);
        self.var_scopes.pop();
        self.check_seen(&tree.parts, seen);
        self.set_term(Terminator::Branch { cond, then_bb: block, else_bb: fail });
    }

    /// What has been read of what lies behind a pointer, before a guard that may write there: what is
    /// matched itself is copied, and that is not (BUG 524).
    fn seen_behind(&mut self, parts: &Parts, row: &Row, read: &Read) -> Vec<Seen> {
        let behind = |mut part: Part| {
            while let Some((from, step)) = parts.from[part] {
                match step {
                    Step::Behind => return true,
                    Step::Item(_) | Step::Last(_) if !matches!(parts.tys[from].base(), Ty::Array { .. }) => return true,
                    _ => part = from,
                }
            }
            false
        };
        let mut tested: Vec<(Part, VReg, VReg)> = read.iter().filter(|(p, _)| behind(**p)).filter_map(|(&p, m)| Some((p, m.addr?, m.disc.or(m.val)?))).collect();
        tested.sort_unstable();
        let mut seen: Vec<Seen> = tested.into_iter().map(|(part, addr, was)| Seen::Tested(part, addr, was)).collect();
        for bound in &row.binds {
            let &Bound::Part(part, b) = bound else { continue };
            let size = self.lowerer.prog.types.size_of(&b.ty);
            if b.view || size == 0 || !behind(part) {
                continue;
            }
            let Some(addr) = read[&part].addr else { continue };
            let copy = self.new_slot(size, self.lowerer.prog.types.align_of(&b.ty));
            self.name_slot(copy, format!("the copy of `{}` it is compared with", b.name));
            let was = self.slot_addr(copy);
            self.copy_value(was, addr, &b.ty);
            seen.push(Seen::Bound(addr, copy, size));
        }
        seen
    }

    /// Stop if any of `seen` is no longer what it was before the guard.
    fn check_seen(&mut self, parts: &Parts, seen: Vec<Seen>) {
        if self.is_terminated() {
            return;
        }
        let at = self.here();
        for one in seen {
            let changed = match one {
                Seen::Tested(part, addr, was) => {
                    let now = self.disc_at(Matched::at(addr, None), &parts.tys[part]);
                    let changed = self.new_vreg(IrTy::I64);
                    self.emit(Instr::BinOp { dst: changed, op: BinaryOp::Ne, lhs: now, rhs: was, ty: IrTy::I64, signed: false });
                    changed
                }
                Seen::Bound(now, copy, size) => {
                    let was = self.slot_addr(copy);
                    self.bytes_differ(now, was, size)
                }
            };
            let msg = format!("a guard changed what is being matched, in {} ({at}): call it before the `match`, or inside the arm\n", self.named());
            self.trap_if(changed, &msg);
        }
    }

    fn bind_row<'p>(&mut self, tree: &mut Tree<'p>, row: &Row<'p>, read: &mut Read) {
        for bound in &row.binds {
            let (part, b) = match *bound {
                Bound::Part(part, b) | Bound::Items(part, _, b) => (part, b),
                Bound::Text(part, h) => (part, &h.rest.as_ref().unwrap().0),
            };
            let place = self.place_of(&tree.parts, part, read);
            let home = tree.arms[row.arm].scope.by_name[&b.name].0;
            match *bound {
                Bound::Part(..) => match home {
                    Home::At(name) => self.emit(Instr::Copy { dst: name, src: place.addr.expect("it is in memory") }),
                    Home::Slot(slot) => {
                        let dst = self.slot_addr(slot);
                        if b.view {
                            self.emit(Instr::Store { addr: dst, val: place.real.expect("what is pointed at has a place"), size: MemSize::B8 });
                        } else if b.ty.is_aggregate() {
                            self.copy_value(dst, place.addr.expect("it is in memory"), &b.ty);
                        } else {
                            let val = self.value_at(place, &b.ty);
                            self.store_as(dst, val, &b.ty);
                        }
                    }
                },
                Bound::Items(_, l, _) => {
                    let dst = self.made_home(home, &b.ty);
                    let size = self.lowerer.prog.types.size_of(&l.elem) as i64;
                    let (from, len) = self.items_at(place, &tree.parts.tys[part]);
                    let from = self.moved_by(from, l.front.len() as i64 * size);
                    self.emit(Instr::Store { addr: dst, val: from, size: MemSize::B8 });
                    if matches!(b.ty.base(), Ty::Slice(_)) {
                        let least = (l.front.len() + l.back.len()) as i64;
                        let len = match (len, l.len) {
                            (Some(len), _) => self.moved_by(len, -least),
                            (None, n) => {
                                let v = self.new_vreg(IrTy::I64);
                                self.emit(Instr::ConstInt { dst: v, val: n.expect("a row's rest is no slice") as i64 - least });
                                v
                            }
                        };
                        let at = self.moved_by(dst, 8);
                        self.emit(Instr::Store { addr: at, val: len, size: MemSize::B8 });
                    }
                }
                Bound::Text(_, h) => {
                    self.hold_part(h, place);
                    let dst = self.made_home(home, &b.ty);
                    let value = &h.rest.as_ref().unwrap().1;
                    if b.ty.is_aggregate() {
                        self.lower_expr_into(value, dst);
                    } else {
                        let v = self.lower_scalar(value);
                        self.store_as(dst, v, &b.ty);
                    }
                }
            }
        }
    }

    /// Where a value made for a name is put.
    fn made_home(&mut self, home: Home, ty: &Ty) -> VReg {
        match home {
            Home::Slot(slot) => self.slot_addr(slot),
            Home::At(name) => {
                let types = self.lowerer.prog.types;
                let slot = self.new_slot(types.size_of(ty), types.align_of(ty));
                let at = self.slot_addr(slot);
                self.emit(Instr::Copy { dst: name, src: at });
                at
            }
        }
    }

    /// Give what is compared by an expression the name the expression reads it by.
    fn hold_part(&mut self, h: &crate::typed_ast::Held, place: Matched) {
        let home = match place.addr {
            Some(at) => Home::At(at),
            None => {
                let types = self.lowerer.prog.types;
                let slot = self.new_slot(types.size_of(&h.ty), types.align_of(&h.ty));
                let dst = self.slot_addr(slot);
                let val = self.value_at(place, &h.ty);
                self.store_as(dst, val, &h.ty);
                Home::Slot(slot)
            }
        };
        self.var_scopes.last_mut().unwrap().insert(h.name.clone(), (home, h.ty.clone()));
    }

    /// Test `part`: to the block returned if `test` holds, and to `no` if not.
    fn lower_test<'p>(&mut self, tree: &mut Tree<'p>, part: Part, test: &'p TypedPattern, read: &mut Read, no: BlockId) -> BlockId {
        let ty = tree.parts.tys[part].clone();
        let place = self.place_of(&tree.parts, part, read);
        let yes = self.new_block();
        let (then_bb, else_bb) = if matches!(test, TypedPattern::Null) { (no, yes) } else { (yes, no) };
        let cond = match test {
            TypedPattern::Held(h) => {
                self.hold_part(h, place);
                self.lower_scalar(&h.test)
            }
            // Alternatives too many to write out: tried one after another, as a `match` of their own.
            TypedPattern::Or(all) => {
                let arm = Arm { guard: None, block: yes, after: yes, scope: Names::default(), alike: true, reached: false };
                let mut parts = Parts::of(&ty);
                let row = || Row { arm: 0, tests: Vec::new(), later: Vec::new(), binds: Vec::new() };
                let rows: Vec<Rc<Row>> =
                    all.iter().flat_map(|p| ask(&mut parts, row(), 0, p, MOST_ROWS)).collect::<Vec<_>>().into_iter().flat_map(|r| go_on(&mut parts, r)).map(Rc::new).collect();
                let tests = 64 + MOST_TESTS * all.len();
                let mut inner = Tree { parts, arms: vec![arm], known: HashMap::default(), matched: HashMap::default(), tests, texts: FEWEST, whole: place };
                self.lower_rows(&mut inner, rows, Read::from_iter([(0, place)]), no);
                return yes;
            }
            TypedPattern::List(l) => {
                let (_, len) = self.items_at(place, &ty);
                let least = (l.front.len() + l.back.len()) as i64;
                self.number(if l.rest.is_none() { BinaryOp::Eq } else { BinaryOp::Ge }, len.expect("only a slice is asked its length"), least, true)
            }
            _ => {
                let d = self.disc_at(place, &ty);
                if place.disc.is_none()
                    && let Ty::Union(uid) = ty.base()
                    && !self.lowerer.debug_checks
                {
                    // Its tags may start past 0 and have gaps; of one that may be negative nothing is said.
                    let tags = self.lowerer.prog.types.unions[*uid].variants.iter().map(|v| v.tag);
                    if let (Some(0..), Some(last)) = (tags.clone().min(), tags.max())
                        && last < i64::MAX
                    {
                        self.emit(Instr::Below { val: d, n: last + 1 });
                    }
                }
                read.get_mut(&part).unwrap().disc = Some(d);
                match test {
                    TypedPattern::Null | TypedPattern::Some(_) => d,
                    TypedPattern::Int(v) | TypedPattern::Variant { tag: v, .. } => self.number(BinaryOp::Eq, d, *v, true),
                    TypedPattern::Bool(b) => self.number(BinaryOp::Eq, d, *b as i64, true),
                    TypedPattern::Range { start, end, unsigned } => {
                        let from = self.number(BinaryOp::Ge, d, *start, !*unsigned);
                        let on = self.new_block();
                        self.set_term(Terminator::Branch { cond: from, then_bb: on, else_bb: no });
                        self.cur_bb = on;
                        self.number(BinaryOp::Le, d, *end, !*unsigned)
                    }
                    _ => unreachable!("taken apart, not tested"),
                }
            }
        };
        self.set_term(Terminator::Branch { cond, then_bb, else_bb });
        yes
    }

    /// Where `part` is, worked out from the parts it is in and kept in `read`.
    fn place_of(&mut self, parts: &Parts, part: Part, read: &mut Read) -> Matched {
        if let Some(&at) = read.get(&part) {
            return at;
        }
        let (from, step) = parts.from[part].expect("the whole is read already");
        let whole = self.place_of(parts, from, read);
        let ty = &parts.tys[from];
        let moved = |b: &mut Self, by: i64| Matched::at(b.moved_by(whole.addr.expect("what has parts is in memory"), by), whole.real.map(|r| b.moved_by(r, by)));
        let place = match step {
            Step::Held => Matched { disc: None, ..whole },
            Step::Behind => {
                let p = self.value_at(whole, ty);
                if self.lowerer.debug_checks {
                    self.emit_debug_null_check(p, "match");
                }
                Matched::at(p, Some(p))
            }
            Step::Field(_, off, None) => moved(self, off as i64),
            // A bit field: its unit, shifted to the top and back down, so that a signed one's sign spreads.
            Step::Field(_, off, Some((shift, width))) => {
                let of = &parts.tys[part];
                let at = moved(self, off as i64).addr.unwrap();
                let unit = self.new_vreg(IrTy::I64);
                self.load_as(unit, at, &bit_unit_ty(of));
                let up = self.number(BinaryOp::Shl, unit, 64 - shift as i64 - width as i64, false);
                let val = self.number(BinaryOp::Shr, up, 64 - width as i64, of.is_signed());
                Matched { val: Some(val), ..Matched::default() }
            }
            Step::Item(i) if matches!(ty.base(), Ty::Array { .. }) => {
                let size = self.lowerer.prog.types.size_of(&parts.tys[part]);
                moved(self, (i * size) as i64)
            }
            Step::Item(_) | Step::Last(_) => {
                let size = self.lowerer.prog.types.size_of(&parts.tys[part]) as i64;
                let (from, len) = self.items_at(whole, ty);
                let at = match step {
                    Step::Item(i) => self.moved_by(from, i as i64 * size),
                    Step::Last(i) => {
                        let bytes = self.number(BinaryOp::Mul, len.expect("a row has no last item"), size, true);
                        let end = self.new_vreg(IrTy::I64);
                        self.emit(Instr::BinOp { dst: end, op: BinaryOp::Add, lhs: from, rhs: bytes, ty: IrTy::I64, signed: true });
                        self.moved_by(end, -(i as i64 * size))
                    }
                    _ => unreachable!(),
                };
                Matched::at(at, Some(at))
            }
        };
        read.insert(part, place);
        place
    }

    fn value_at(&mut self, place: Matched, ty: &Ty) -> VReg {
        if let Some(v) = place.val {
            return v;
        }
        let v = self.new_vreg(IrLowerer::ir_ty_of(ty));
        self.load_as(v, place.addr.expect("a value or its place"), ty);
        v
    }

    /// What a pattern chooses by: a choice's or a result's tag, a `?T`'s flag (for `?*T`, whether the
    /// pointer is set), or the number or `bool` itself.
    fn disc_at(&mut self, place: Matched, ty: &Ty) -> VReg {
        if let Some(d) = place.disc {
            return d;
        }
        match ty {
            Ty::Optional(_) if ty.is_optional_pointer() => {
                let p = self.value_at(place, ty);
                self.number(BinaryOp::Ne, p, 0, false)
            }
            Ty::Optional(_) => self.load_opt_flag(place.addr.expect("a `?T` is in memory"), ty),
            Ty::Union(_) | Ty::ErrorUnion { .. } => self.load_tag(place.addr.expect("a choice is in memory"), ty),
            _ => self.value_at(place, ty),
        }
    }

    /// Where the items of a list are, and how many: `None` for an array, whose length is known, and
    /// for a row, which has none.
    fn items_at(&mut self, place: Matched, ty: &Ty) -> (VReg, Option<VReg>) {
        if matches!(ty.base(), Ty::Array { .. }) {
            return (place.real.or(place.addr).expect("an array is in memory"), None);
        }
        if !matches!(ty.base(), Ty::Slice(_)) {
            return (self.value_at(place, ty), None);
        }
        let addr = place.addr.expect("a slice is in memory");
        let mut word = |off| {
            let at = self.moved_by(addr, off);
            let dst = self.new_vreg(IrTy::I64);
            self.emit(Instr::Load { dst, addr: at, size: MemSize::B8, signed: false });
            dst
        };
        (word(0), Some(word(8)))
    }

    pub(super) fn moved_by(&mut self, at: VReg, imm: i64) -> VReg {
        if imm == 0 {
            return at;
        }
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst, src: at, imm });
        dst
    }

    pub(super) fn number(&mut self, op: BinaryOp, lhs: VReg, rhs: i64, signed: bool) -> VReg {
        let r = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: r, val: rhs });
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst, op, lhs, rhs: r, ty: IrTy::I64, signed });
        dst
    }
}
