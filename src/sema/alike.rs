//! What the compiler writes for each shape of type: the comparison a `==` calls, and the hashes
//! `std.hash`'s `of` and `keyed` give, all three from one walk of the type, so that equal values
//! hash alike.
//!
//! A shape is what is to be compared and where it sits: numbers, runs of bytes, slices, and what an
//! optional or a choice holds, by offset, with no names in it. Two types of one shape share one
//! function. What an element is compared by is a function of its own, called for each.

use super::*;

/// Which function of a shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum What {
    /// `fn(a: *u8, b: *u8) -> bool`: whether two values are equal.
    Same,
    /// `fn(h: u64, p: *u8) -> u64`: `h` with the value taken into it, by the quick hash.
    Mixed,
    /// `fn(state: *u64, p: *u8)`: the value taken into SipHash's four words.
    Absorbed,
    /// `fn(k0: u64, k1: u64, p: *u8) -> u64`: the keyed hash, from its key to its answer.
    Keyed,
}

/// One thing compared, at an offset from the value's start.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Step {
    /// A number of 1, 2, 4 or 8 bytes, or a float, which goes by its value.
    Number { at: usize, width: usize, float: bool },
    /// A run of bytes longer than a few numbers.
    Run { at: usize, len: usize },
    Slice { at: usize, items: Items },
    Array { at: usize, len: usize, items: Items },
    /// The byte at `flag` says whether there is anything, and `inner` is what.
    Optional { flag: usize, inner: Vec<Step> },
    /// The tag, and what each variant carries. Variants alike in that are one arm, and those that
    /// carry nothing are in none.
    Choice { at: usize, width: usize, arms: Vec<(Vec<i64>, Vec<Step>)> },
    /// What has a function of its own, being large.
    Apart { at: usize, by: FnId },
}

/// What a slice or an array is made of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Items {
    /// Items whose bytes say all there is, of this size.
    Bytes(usize),
    Each { stride: usize, by: FnId },
}

/// The functions written so far.
#[derive(Default)]
pub(super) struct Alike {
    of_type: HashMap<(What, Ty), FnId>,
    of_shape: HashMap<(What, Vec<Step>), FnId>,
    /// The types being written: one that holds itself, through a slice, is met again.
    open: Vec<(What, Ty)>,
}

/// The most steps an optional or a choice inside another value is written out in, where it stands.
const WRITTEN_IN: usize = 8;
/// The most numbers a keyed hash takes in with its state in registers, written out.
const SIP_WRITTEN_OUT: usize = 4;
/// FxHash's multiplier.
const MULTIPLIER: u64 = 0x517C_C1B7_2722_0A95;
/// SipHash's four starting words, before the key.
const SIP_START: [u64; 4] = [0x736f_6d65_7073_6575, 0x646f_7261_6e64_6f6d, 0x6c79_6765_6e65_7261, 0x7465_6462_7974_6573];

fn weight(steps: &[Step]) -> usize {
    steps
        .iter()
        .map(|s| match s {
            Step::Optional { inner, .. } => 1 + weight(inner),
            Step::Choice { arms, .. } => 1 + arms.iter().map(|(_, s)| weight(s)).sum::<usize>(),
            Step::Slice { .. } | Step::Array { .. } => 2,
            _ => 1,
        })
        .sum()
}

// ---------------------------------------------------------------- how a type is compared

/// What one step of a type's plan compares: bytes as they are, 1, 2, 4 or 8 of them or a longer run;
/// a float by its value; a slice by its contents; an array element by element; an optional by
/// whether it holds a value and then that; a choice by its tag and then its variant's plan. An
/// overlay or an interface is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    Bytes,
    Float,
    Slice,
    Array,
    Optional,
    Choice,
    Refused,
}

/// One step of a type's plan, on the `len` bytes at `offset`; `info` is the type of a slice, an
/// array, an optional or a choice.
#[derive(Clone)]
struct StepDesc {
    op: Plan,
    offset: usize,
    len: usize,
    info: Option<Ty>,
}

// The most bytes a run of a plan is split into steps of 8, 4, 2 and 1 for; a longer one is one
// step. And the most steps an array's elements are written out into before it is one step.
const PLAN_SPLIT: usize = 64;
const PLAN_INLINE: usize = 16;

/// How a value of `ty` is compared and hashed: its fields flattened, padding left out, adjacent bytes
/// taken together; and whether that is one run over all its bytes.
fn plan_of(types: &TypeTable, ty: &Ty) -> (Vec<StepDesc>, bool) {
    let mut raw = Vec::new();
    collect_steps(types, ty, 0, &mut raw);
    plan_from(raw, types.size_of(ty))
}

// The most comparisons `==` on a record is written out as, where it stands, rather than called.
const COMPARED_IN_PLACE: usize = 8;

/// For a type whose comparison plan is a few numbers, what `==` on it compares: the place of each
/// and the type it is compared as (its bytes as a whole number, a float by its value). `None` for
/// a larger type, or one that holds text, a choice that carries something, or an optional.
pub(super) fn compared_in_place(types: &TypeTable, ty: &Ty) -> Option<Vec<(usize, Ty)>> {
    let (plan, _) = plan_of(types, ty);
    if plan.len() > COMPARED_IN_PLACE {
        return None;
    }
    plan.iter()
        .map(|s| {
            let as_ty = match (s.op, s.len) {
                (Plan::Bytes, 1) => Ty::U8,
                (Plan::Bytes, 2) => Ty::U16,
                (Plan::Bytes, 4) => Ty::U32,
                (Plan::Bytes, 8) => Ty::U64,
                (Plan::Float, 4) => Ty::F32,
                (Plan::Float, 8) => Ty::F64,
                _ => return None,
            };
            Some((s.offset, as_ty))
        })
        .collect()
}

/// The plan for steps collected at their offsets: the bytes merged into runs, each split into
/// steps of 8, 4, 2 and 1 bytes unless longer than `PLAN_SPLIT`.
fn plan_from(mut raw: Vec<StepDesc>, size: usize) -> (Vec<StepDesc>, bool) {
    raw.sort_by_key(|s| s.offset);
    let mut out: Vec<StepDesc> = Vec::new();
    let mut run: Option<(usize, usize)> = None;
    let flush = |run: &mut Option<(usize, usize)>, out: &mut Vec<StepDesc>| {
        let Some((start, end)) = run.take() else { return };
        let len = end - start;
        if len > PLAN_SPLIT {
            out.push(StepDesc { op: Plan::Bytes, offset: start, len, info: None });
            return;
        }
        let mut at = start;
        while at < end {
            let width = [8, 4, 2, 1].into_iter().find(|w| *w <= end - at).unwrap_or(1);
            out.push(StepDesc { op: Plan::Bytes, offset: at, len: width, info: None });
            at += width;
        }
    };
    for step in raw {
        if step.op == Plan::Bytes {
            match &mut run {
                Some((_, end)) if step.offset <= *end => *end = (*end).max(step.offset + step.len),
                _ => {
                    flush(&mut run, &mut out);
                    run = Some((step.offset, step.offset + step.len));
                }
            }
        } else {
            flush(&mut run, &mut out);
            out.push(step);
        }
    }
    flush(&mut run, &mut out);
    let mut covered = 0;
    let plain = out.iter().all(|s| {
        let next = s.op == Plan::Bytes && s.offset == covered;
        covered += s.len;
        next
    }) && covered == size;
    (out, plain)
}

/// The steps for a value of `ty` at `offset`, before runs are merged.
fn collect_steps(types: &TypeTable, ty: &Ty, offset: usize, out: &mut Vec<StepDesc>) {
    let size = types.size_of(ty);
    let step = |op: Plan, info: Option<Ty>| StepDesc { op, offset, len: size, info };
    match ty {
        // A run taken as one value keeps its name, so that a text is told from a row of bytes.
        Ty::Distinct(..) if ty.run_of().is_some() => out.push(step(Plan::Slice, Some(ty.clone()))),
        Ty::Distinct(_, base) => collect_steps(types, base, offset, out),
        Ty::Void | Ty::Value(..) => {}
        Ty::F32 | Ty::F64 => out.push(step(Plan::Float, None)),
        Ty::Slice(_) => out.push(step(Plan::Slice, Some(ty.clone()))),
        // `?*T` and `?fn` are the address, null for nothing.
        Ty::Optional(_) if ty.is_optional_pointer() => out.push(step(Plan::Bytes, None)),
        Ty::Optional(_) => out.push(step(Plan::Optional, Some(ty.clone()))),
        Ty::Array { elem, len } => {
            let (inner, plain) = plan_of(types, elem);
            let stride = types.size_of(elem);
            if plain {
                out.push(step(Plan::Bytes, None));
            } else if inner.len() * *len <= PLAN_INLINE {
                for i in 0..*len {
                    out.extend(inner.iter().map(|s| StepDesc { offset: offset + i * stride + s.offset, ..s.clone() }));
                }
            } else {
                out.push(step(Plan::Array, Some(ty.clone())));
            }
        }
        Ty::Struct(id) => {
            let s = &types.structs[*id];
            if s.overlay {
                out.push(step(Plan::Refused, None));
                return;
            }
            let declared = types.declared_fields.get(id);
            for (k, f) in s.fields.iter().enumerate() {
                // A bit field is its unit's bytes, which its neighbours share.
                if f.bits.is_some() {
                    out.push(StepDesc { op: Plan::Bytes, offset: offset + f.offset, len: types.size_of(&f.ty), info: None });
                } else {
                    collect_steps(types, declared.and_then(|tys| tys.get(k)).unwrap_or(&f.ty), offset + f.offset, out);
                }
            }
        }
        // Whose variants carry nothing: its tag, a number.
        Ty::Union(id) if types.unions[*id].variants.iter().all(|v| v.payload_tys.iter().all(|t| types.size_of(t) == 0)) => {
            out.push(StepDesc { op: Plan::Bytes, offset, len: types.tag_size(ty), info: None })
        }
        Ty::Union(_) | Ty::ErrorUnion { .. } => out.push(step(Plan::Choice, Some(ty.clone()))),
        Ty::Interface(_) => out.push(step(Plan::Refused, None)),
        Ty::Bool | Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 | Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 | Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. } => {
            out.push(step(Plan::Bytes, None))
        }
    }
}

/// Each variant's tag, and how what it carries is compared, by offsets from the start of the choice
/// (or error union) `ty`.
fn variant_plans(types: &TypeTable, ty: &Ty) -> Vec<(i64, Vec<StepDesc>)> {
    let size = types.size_of(ty);
    let plan = |carried: &mut dyn Iterator<Item = (&Ty, usize)>| {
        let mut raw = Vec::new();
        carried.for_each(|(t, at)| collect_steps(types, t, at, &mut raw));
        plan_from(raw, size).0
    };
    match ty {
        Ty::Union(id) => types.unions[*id]
            .variants
            .iter()
            .enumerate()
            .map(|(k, v)| {
                let tys = types.declared_payloads.get(&(*id, k)).unwrap_or(&v.payload_tys);
                (v.tag, plan(&mut tys.iter().zip(v.payload_offsets.iter().copied())))
            })
            .collect(),
        Ty::ErrorUnion { ok, err } => {
            let at = types.error_payload_offset(ty);
            [(0, ok), (1, err)].map(|(tag, t)| (tag, plan(&mut std::iter::once((&**t, at))))).into()
        }
        other => unreachable!("{other:?} has no variants"),
    }
}

// ---------------------------------------------------------------- the code written

fn ex(ty: Ty, kind: TypedExprKind) -> TypedExpr {
    TypedExpr { ty, kind, at: NOWHERE }
}

fn int(n: i64) -> TypedExpr {
    ex(Ty::I64, TypedExprKind::Int(n))
}

fn word(n: u64) -> TypedExpr {
    ex(Ty::U64, TypedExprKind::Int(n as i64))
}

fn local(name: &str, ty: Ty) -> TypedExpr {
    ex(ty, TypedExprKind::Local(name.to_string()))
}

fn bytes_ptr() -> Ty {
    Ty::Ptr(Box::new(Ty::U8))
}

/// The value of type `ty` at `at` from where the pointer `p` points.
fn read(p: &str, at: usize, ty: Ty) -> TypedExpr {
    ex(ty, TypedExprKind::Field { base: Box::new(local(p, bytes_ptr())), offset: at, is_ptr_auto_deref: true })
}

fn address(p: &str, at: usize) -> TypedExpr {
    match at {
        0 => local(p, bytes_ptr()),
        _ => ex(bytes_ptr(), TypedExprKind::AddrOf(Box::new(read(p, at, Ty::U8)))),
    }
}

fn binary(op: BinaryOp, ty: Ty, left: TypedExpr, right: TypedExpr) -> TypedExpr {
    let wrapping = matches!(op, BinaryOp::Add | BinaryOp::Mul);
    ex(ty, TypedExprKind::Binary { op, wrapping, line: 0, left: Box::new(left), right: Box::new(right) })
}

fn not(e: TypedExpr) -> TypedExpr {
    ex(Ty::Bool, TypedExprKind::Unary { op: UnaryOp::Not, expr: Box::new(e) })
}

fn call(fn_id: FnId, ty: Ty, args: Vec<TypedExpr>) -> TypedExpr {
    ex(ty, TypedExprKind::Call { fn_id, args })
}

fn let_(name: &str, init: TypedExpr) -> TypedStmt {
    TypedStmt::Let { name: name.to_string(), ty: init.ty.clone(), init, fixed: false }
}

fn set(name: &str, value: TypedExpr) -> TypedStmt {
    TypedStmt::Assign { target: Box::new(local(name, value.ty.clone())), op: AssignOp::Assign, value, line: 0 }
}

fn when(cond: TypedExpr, then: Vec<TypedStmt>) -> TypedStmt {
    TypedStmt::If { cond: Box::new(cond), then_block: TypedBlock::made(then), else_block: None }
}

fn number_ty(width: usize, float: bool) -> Ty {
    match (width, float) {
        (4, true) => Ty::F32,
        (_, true) => Ty::F64,
        (1, _) => Ty::U8,
        (2, _) => Ty::U16,
        (4, _) => Ty::U32,
        _ => Ty::U64,
    }
}

/// `for i in 0..n`, with the items at `x` (and at `y`) as the pointers `names`.
fn each(count: &mut usize, n: TypedExpr, stride: usize, rows: &[TypedExpr], body: impl FnOnce(&[TypedExpr]) -> Vec<TypedStmt>) -> Vec<TypedStmt> {
    *count += 1;
    let i = format!("i#{count}");
    let row = Ty::Ptr(Box::new(Ty::Array { elem: Box::new(Ty::U8), len: stride }));
    let mut out = Vec::new();
    let mut items = Vec::new();
    for (k, first) in rows.iter().enumerate() {
        let name = format!("row#{count}_{k}");
        out.push(let_(&name, TypedExpr { ty: row.clone(), kind: TypedExprKind::Cast { expr: Box::new(first.clone()), target_ty: row.clone() }, at: NOWHERE }));
        let Ty::Ptr(item) = &row else { unreachable!() };
        let at = ex((**item).clone(), TypedExprKind::Index { base: Box::new(local(&name, row.clone())), index: Box::new(local(&i, Ty::I64)) });
        let there = ex(row.clone(), TypedExprKind::AddrOf(Box::new(at)));
        items.push(ex(bytes_ptr(), TypedExprKind::Cast { expr: Box::new(there), target_ty: bytes_ptr() }));
    }
    out.push(TypedStmt::Loop { label: None, kind: Box::new(TypedLoopKind::Range { var: i, start: int(0), end: n, through: false }), body: TypedBlock::made(body(&items)) });
    out
}

fn arms_of(arms: &[(Vec<i64>, Vec<Step>)], mut body: impl FnMut(&[Step]) -> Vec<TypedStmt>) -> Vec<TypedMatchArm> {
    let mut out: Vec<TypedMatchArm> = arms
        .iter()
        .map(|(tags, steps)| {
            let pattern = match tags.as_slice() {
                [only] => TypedPattern::Int(*only),
                many => TypedPattern::Or(many.iter().map(|t| TypedPattern::Int(*t)).collect()),
            };
            TypedMatchArm { pattern, guard: None, body: TypedBlock::made(body(steps)) }
        })
        .collect();
    out.push(TypedMatchArm { pattern: TypedPattern::Wildcard, guard: None, body: TypedBlock::made(Vec::new()) });
    out
}

/// Bytes in `n` items of `size`.
fn bytes_in(n: TypedExpr, size: usize) -> TypedExpr {
    if size == 1 { n } else { binary(BinaryOp::Mul, Ty::I64, n, int(size as i64)) }
}

/// The comparison's code: statements that return `false` at the first difference.
struct Comparing {
    same_bytes: FnId,
    count: usize,
}

impl Comparing {
    fn steps(&mut self, steps: &[Step]) -> Vec<TypedStmt> {
        steps.iter().flat_map(|s| self.step(s)).collect()
    }

    /// What is true if this one step's values are equal, for a step that is one test.
    fn test(&self, step: &Step) -> Option<TypedExpr> {
        let both = |at: usize, ty: Ty| binary(BinaryOp::Eq, Ty::Bool, read("a#", at, ty.clone()), read("b#", at, ty));
        Some(match step {
            Step::Number { at, width, float } => both(*at, number_ty(*width, *float)),
            Step::Run { at, len } => call(self.same_bytes, Ty::Bool, vec![address("a#", *at), address("b#", *at), int(*len as i64)]),
            Step::Apart { at, by } => call(*by, Ty::Bool, vec![address("a#", *at), address("b#", *at)]),
            _ => return None,
        })
    }

    fn step(&mut self, step: &Step) -> Vec<TypedStmt> {
        let differ = |cond: TypedExpr| when(cond, vec![TypedStmt::Return(Some(ex(Ty::Bool, TypedExprKind::Bool(false))))]);
        let unlike = |at: usize, ty: Ty| binary(BinaryOp::Ne, Ty::Bool, read("a#", at, ty.clone()), read("b#", at, ty));
        match step {
            Step::Number { at, width, float: false } => vec![differ(unlike(*at, number_ty(*width, false)))],
            Step::Number { .. } | Step::Run { .. } | Step::Apart { .. } => {
                let same = self.test(step).expect("one test");
                vec![differ(not(same))]
            }
            Step::Slice { at, items } => {
                let mut out = vec![differ(unlike(at + 8, Ty::I64))];
                let n = read("a#", at + 8, Ty::I64);
                let rows = [read("a#", *at, bytes_ptr()), read("b#", *at, bytes_ptr())];
                out.extend(self.items(items, n, &rows));
                out
            }
            Step::Array { at, len, items } => self.items(items, int(*len as i64), &[address("a#", *at), address("b#", *at)]),
            Step::Optional { flag, inner } => {
                let has = binary(BinaryOp::Ne, Ty::Bool, read("a#", *flag, Ty::U8), ex(Ty::U8, TypedExprKind::Int(0)));
                vec![differ(unlike(*flag, Ty::U8)), when(has, self.steps(inner))]
            }
            Step::Choice { at, width, arms } => {
                let ty = number_ty(*width, false);
                let mut out = vec![differ(unlike(*at, ty.clone()))];
                if !arms.is_empty() {
                    let tag = ex(Ty::I64, TypedExprKind::Cast { expr: Box::new(read("a#", *at, ty)), target_ty: Ty::I64 });
                    out.push(TypedStmt::Match { scrutinee: tag, arms: arms_of(arms, |s| self.steps(s)) });
                }
                out
            }
        }
    }

    fn items(&mut self, items: &Items, n: TypedExpr, rows: &[TypedExpr; 2]) -> Vec<TypedStmt> {
        let no = || vec![TypedStmt::Return(Some(ex(Ty::Bool, TypedExprKind::Bool(false))))];
        match items {
            Items::Bytes(size) => {
                let same = call(self.same_bytes, Ty::Bool, vec![rows[0].clone(), rows[1].clone(), bytes_in(n, *size)]);
                vec![when(not(same), no())]
            }
            Items::Each { stride, by } => each(&mut self.count, n, *stride, rows, |at| vec![when(not(call(*by, Ty::Bool, at.to_vec())), no())]),
        }
    }
}

/// Where a hash's words go.
#[derive(Clone, Copy, PartialEq)]
enum Into {
    /// The quick hash, in the local `h#`.
    Quick,
    /// SipHash's state, in the four locals `v0#` to `v3#`.
    Registers,
    /// SipHash's state, at the pointer `s#`.
    Memory,
}

/// The functions of `std.hash` a hash is written with.
#[derive(Clone, Copy)]
struct Hashers {
    mix_bytes: FnId,
    sip_word: FnId,
    sip_run: FnId,
}

struct Hashing {
    into: Into,
    by: Hashers,
    count: usize,
}

const V: [&str; 4] = ["v0#", "v1#", "v2#", "v3#"];

fn xor(left: TypedExpr, right: TypedExpr) -> TypedExpr {
    binary(BinaryOp::BitXor, Ty::U64, left, right)
}

fn turn(x: TypedExpr, n: i64) -> TypedExpr {
    ex(Ty::U64, TypedExprKind::Bits { op: BitsOp::Rotl, x: Box::new(x), n: Box::new(int(n)) })
}

fn sip_round() -> Vec<TypedStmt> {
    let v = |i: usize| local(V[i], Ty::U64);
    let add = |to: usize, from: usize| set(V[to], binary(BinaryOp::Add, Ty::U64, v(to), v(from)));
    let turn_xor = |to: usize, by: i64, with: usize| set(V[to], xor(turn(v(to), by), v(with)));
    let half = |to: usize| set(V[to], turn(v(to), 32));
    vec![
        add(0, 1),
        turn_xor(1, 13, 0),
        half(0),
        add(2, 3),
        turn_xor(3, 16, 2),
        add(0, 3),
        turn_xor(3, 21, 0),
        add(2, 1),
        turn_xor(1, 17, 2),
        half(2),
    ]
}

impl Hashing {
    fn word(&mut self, w: TypedExpr) -> Vec<TypedStmt> {
        match self.into {
            Into::Quick => {
                let mixed = binary(BinaryOp::Mul, Ty::U64, xor(turn(local("h#", Ty::U64), 5), w), word(MULTIPLIER));
                vec![set("h#", mixed)]
            }
            Into::Memory => vec![TypedStmt::Expr(call(self.by.sip_word, Ty::Void, vec![local("s#", Ty::Ptr(Box::new(Ty::U64))), w]))],
            Into::Registers => {
                self.count += 1;
                let m = format!("m#{}", self.count);
                let mut out = vec![let_(&m, w), set(V[3], xor(local(V[3], Ty::U64), local(&m, Ty::U64)))];
                out.extend(sip_round());
                out.push(set(V[0], xor(local(V[0], Ty::U64), local(&m, Ty::U64))));
                out
            }
        }
    }

    fn run(&mut self, p: TypedExpr, n: TypedExpr) -> Vec<TypedStmt> {
        match self.into {
            Into::Quick => vec![set("h#", call(self.by.mix_bytes, Ty::U64, vec![local("h#", Ty::U64), p, n]))],
            _ => vec![TypedStmt::Expr(call(self.by.sip_run, Ty::Void, vec![local("s#", Ty::Ptr(Box::new(Ty::U64))), p, n]))],
        }
    }

    fn apart(&mut self, by: FnId, p: TypedExpr) -> Vec<TypedStmt> {
        match self.into {
            Into::Quick => vec![set("h#", call(by, Ty::U64, vec![local("h#", Ty::U64), p]))],
            _ => vec![TypedStmt::Expr(call(by, Ty::Void, vec![local("s#", Ty::Ptr(Box::new(Ty::U64))), p]))],
        }
    }

    fn number(&mut self, at: usize, width: usize, float: bool) -> Vec<TypedStmt> {
        let whole = |ty: Ty| match ty {
            Ty::U64 => read("p#", at, Ty::U64),
            _ => ex(Ty::U64, TypedExprKind::Cast { expr: Box::new(read("p#", at, ty)), target_ty: Ty::U64 }),
        };
        let bits = whole(number_ty(width, false));
        if !float {
            return self.word(bits);
        }
        // Equal floats hash alike: `-0.0` as `0.0`; and every NaN as the one NaN `std.math` gives,
        // though no NaN is equal to anything.
        self.count += 1;
        let name = format!("f#{}", self.count);
        let ty = number_ty(width, true);
        let v = || local(&name, ty.clone());
        let nan = if width == 4 { 0x7FC0_0000 } else { 0x7FF8_0000_0000_0000 };
        let choose = |cond: TypedExpr, a: TypedExpr, b: TypedExpr| {
            ex(Ty::U64, TypedExprKind::IfExpr { cond: Box::new(cond), then_expr: Box::new(a), else_expr: Box::new(b) })
        };
        let zero = binary(BinaryOp::Eq, Ty::Bool, v(), ex(ty.clone(), TypedExprKind::Float(0.0)));
        let none = binary(BinaryOp::Ne, Ty::Bool, v(), v());
        let mut out = vec![let_(&name, read("p#", at, ty.clone()))];
        out.extend(self.word(choose(zero, word(0), choose(none, word(nan), bits))));
        out
    }

    fn steps(&mut self, steps: &[Step]) -> Vec<TypedStmt> {
        steps.iter().flat_map(|s| self.step(s)).collect()
    }

    fn step(&mut self, step: &Step) -> Vec<TypedStmt> {
        match step {
            Step::Number { at, width, float } => self.number(*at, *width, *float),
            Step::Run { at, len } => self.run(address("p#", *at), int(*len as i64)),
            Step::Apart { at, by } => self.apart(*by, address("p#", *at)),
            Step::Slice { at, items } => {
                let n = read("p#", at + 8, Ty::I64);
                let mut out = self.word(ex(Ty::U64, TypedExprKind::Cast { expr: Box::new(n.clone()), target_ty: Ty::U64 }));
                out.extend(self.items(items, n, read("p#", *at, bytes_ptr())));
                out
            }
            Step::Array { at, len, items } => self.items(items, int(*len as i64), address("p#", *at)),
            Step::Optional { flag, inner } => {
                let mut out = self.number(*flag, 1, false);
                let has = binary(BinaryOp::Ne, Ty::Bool, read("p#", *flag, Ty::U8), ex(Ty::U8, TypedExprKind::Int(0)));
                out.push(when(has, self.steps(inner)));
                out
            }
            Step::Choice { at, width, arms } => {
                let read_tag = || read("p#", *at, number_ty(*width, false));
                // A tag of 0 taken into a quick hash that is still 0 would leave it so, and what that
                // variant carries would land where another's tag does: the tag is counted from 1.
                let mut out = match self.into {
                    Into::Quick => {
                        let tag = ex(Ty::U64, TypedExprKind::Cast { expr: Box::new(read_tag()), target_ty: Ty::U64 });
                        self.word(binary(BinaryOp::Add, Ty::U64, tag, word(1)))
                    }
                    _ => self.number(*at, *width, false),
                };
                if !arms.is_empty() {
                    let tag = read_tag();
                    let tag = ex(Ty::I64, TypedExprKind::Cast { expr: Box::new(tag), target_ty: Ty::I64 });
                    out.push(TypedStmt::Match { scrutinee: tag, arms: arms_of(arms, |s| self.steps(s)) });
                }
                out
            }
        }
    }

    fn items(&mut self, items: &Items, n: TypedExpr, first: TypedExpr) -> Vec<TypedStmt> {
        match items {
            Items::Bytes(size) => self.run(first, bytes_in(n, *size)),
            Items::Each { stride, by } => {
                let mut count = self.count;
                let out = each(&mut count, n, *stride, &[first], |at| self.apart(*by, at[0].clone()));
                self.count = self.count.max(count);
                out
            }
        }
    }
}

/// The body of `hash.of[T]` or `hash.keyed[T]`: a call of `by`, the function of `T`'s shape, with
/// what it was given, the value's address last.
pub(super) fn handed_on(by: FnId, what: What, params: &[(String, Ty)]) -> TypedBlock {
    let mut args: Vec<TypedExpr> = params.iter().map(|(name, ty)| local(name, ty.clone())).collect();
    if let Some(value) = args.pop() {
        args.push(ex(bytes_ptr(), TypedExprKind::Cast { expr: Box::new(value), target_ty: bytes_ptr() }));
    }
    if what == What::Mixed {
        args.insert(0, word(0));
    }
    TypedBlock::made(vec![TypedStmt::Return(Some(call(by, Ty::U64, args)))])
}

// ---------------------------------------------------------------- one function for a shape

impl Sema<'_> {
    /// The function of `std.hash` or `std.reflect` (`module`) the code written calls.
    fn helper(&self, module: ModuleId, name: &str) -> FnId {
        match self.mod_envs[module].symbols.get(name) {
            Some(Symbol::Fn(id)) => *id,
            _ => panic!("the standard library's `{}` declares no `{name}`, which the compiler calls", self.mod_envs[module].name),
        }
    }

    /// The function that does `what` for values of `ty`, which can be compared (`incomparable`).
    /// `from` is the module with what it calls: `std.reflect` to compare, `std.hash` to hash.
    pub(super) fn alike(&mut self, what: What, ty: &Ty, from: ModuleId) -> FnId {
        let key = (what, ty.clone());
        if let Some(&made) = self.alike.of_type.get(&key) {
            return made;
        }
        if self.alike.open.contains(&key) {
            // It holds itself: it is called by a number it is given before its body is written.
            let id = self.alike_fn(what);
            self.alike.of_type.insert(key, id);
            return id;
        }
        self.alike.open.push(key.clone());
        let (plan, _) = plan_of(&self.types, ty);
        // A `keyed` is made of functions that take a value into its state.
        let parts = if what == What::Keyed { What::Absorbed } else { what };
        let steps = self.alike_steps(parts, &plan, 0, true, from);
        self.alike.open.pop();
        let given = self.alike.of_type.get(&key).copied();
        let shape = (what, steps);
        if let (None, Some(&made)) = (given, self.alike.of_shape.get(&shape)) {
            self.alike.of_type.insert(key, made);
            return made;
        }
        let body = self.alike_body(what, &shape.1, from);
        let id = given.unwrap_or_else(|| self.alike_fn(what));
        self.functions[id].body = TypedBlock::made(body);
        self.bodies_done.insert(id);
        self.alike.of_type.insert(key, id);
        self.alike.of_shape.entry(shape).or_insert(id);
        id
    }

    /// A function that does `what`, its body still to be written.
    fn alike_fn(&mut self, what: What) -> FnId {
        let p = |name: &str| (name.to_string(), bytes_ptr());
        let w = |name: &str| (name.to_string(), Ty::U64);
        let (name, params, ret) = match what {
            What::Same => ("same", vec![p("a#"), p("b#")], Ty::Bool),
            What::Mixed => ("hash", vec![w("h#"), p("p#")], Ty::U64),
            What::Absorbed => ("absorb", vec![("s#".to_string(), Ty::Ptr(Box::new(Ty::U64))), p("p#")], Ty::Void),
            What::Keyed => ("keyed", vec![w("k0#"), w("k1#"), p("p#")], Ty::U64),
        };
        let id = self.functions.len();
        self.fn_sigs.push((params.iter().map(|(_, t)| t.clone()).collect(), ret.clone()));
        self.functions.push(TypedFn {
            id,
            name: format!("alike_{name}{id}"),
            // The file of the function that first wanted it: it has no lines of its own.
            file: self.functions.last().map(|f| f.file.clone()).unwrap_or_default(),
            params,
            ret,
            body: TypedBlock::made(Vec::new()),
            conv: CallConv::Strata,
            instead: None,
        });
        id
    }

    fn alike_steps(&mut self, what: What, plan: &[StepDesc], base: usize, whole: bool, from: ModuleId) -> Vec<Step> {
        plan.iter().map(|s| self.alike_step(what, s, base + s.offset, whole, from)).collect()
    }

    /// `s` as a step at `at`; `whole` when it is of the value itself, and not of what an optional
    /// or a choice in it holds.
    fn alike_step(&mut self, what: What, s: &StepDesc, at: usize, whole: bool, from: ModuleId) -> Step {
        let of = |ty: &Option<Ty>| ty.clone().expect("a step for a type names it");
        let step = match s.op {
            Plan::Bytes if s.len <= 8 => return Step::Number { at, width: s.len, float: false },
            Plan::Bytes => return Step::Run { at, len: s.len },
            Plan::Float => return Step::Number { at, width: s.len, float: true },
            Plan::Refused => unreachable!("what cannot be compared is refused before"),
            Plan::Slice => {
                let ty = of(&s.info);
                let Ty::Slice(elem) = ty.base() else { unreachable!("a slice") };
                return Step::Slice { at, items: self.alike_items(what, elem, from) };
            }
            Plan::Array => {
                let ty = of(&s.info);
                let Ty::Array { elem, len } = ty.base() else { unreachable!("an array") };
                return Step::Array { at, len: *len, items: self.alike_items(what, elem, from) };
            }
            Plan::Optional => {
                let ty = of(&s.info);
                let Ty::Optional(elem) = &ty else { unreachable!("an optional") };
                let (inner, _) = plan_of(&self.types, elem);
                Step::Optional { flag: at + self.types.opt_flag_offset(&ty), inner: self.alike_steps(what, &inner, at, false, from) }
            }
            Plan::Choice => {
                let ty = of(&s.info);
                let width = self.types.tag_size(&ty);
                let mut arms: Vec<(Vec<i64>, Vec<Step>)> = Vec::new();
                for (tag, plan) in variant_plans(&self.types, &ty) {
                    let steps = self.alike_steps(what, &plan, at, false, from);
                    // As its bytes are read, with no sign.
                    let tag = if width == 8 { tag } else { tag & ((1i64 << (width * 8)) - 1) };
                    match arms.iter_mut().find(|(_, s)| *s == steps) {
                        _ if steps.is_empty() => {}
                        Some((tags, _)) => tags.push(tag),
                        None => arms.push((vec![tag], steps)),
                    }
                }
                Step::Choice { at, width, arms }
            }
        };
        // A large one inside another value has a function of its own; one that is all there is of its
        // value is in that function already.
        let alone = whole && self.alike.open.last().is_some_and(|(_, t)| s.offset == 0 && Some(t) == s.info.as_ref());
        if !alone && weight(std::slice::from_ref(&step)) > WRITTEN_IN {
            return Step::Apart { at, by: self.alike(what, &of(&s.info), from) };
        }
        step
    }

    fn alike_items(&mut self, what: What, elem: &Ty, from: ModuleId) -> Items {
        let size = self.types.size_of(elem);
        match plan_of(&self.types, elem) {
            (_, true) => Items::Bytes(size),
            _ => Items::Each { stride: size, by: self.alike(what, elem, from) },
        }
    }

    fn alike_body(&mut self, what: What, steps: &[Step], from: ModuleId) -> Vec<TypedStmt> {
        let give = |e: TypedExpr| TypedStmt::Return(Some(e));
        if what == What::Same {
            let mut c = Comparing { same_bytes: self.helper(from, "same_bytes"), count: 0 };
            // The last step's test is the answer, where it is one test.
            let (first, last) = match steps.split_last() {
                Some((last, first)) if c.test(last).is_some() => (first, c.test(last)),
                _ => (steps, None),
            };
            let mut out = c.steps(first);
            out.push(give(last.unwrap_or(ex(Ty::Bool, TypedExprKind::Bool(true)))));
            return out;
        }
        let by = Hashers { mix_bytes: self.helper(from, "mix_bytes"), sip_word: self.helper(from, "sip_word"), sip_run: self.helper(from, "sip_run") };
        let mut h = Hashing { into: if what == What::Mixed { Into::Quick } else { Into::Memory }, by, count: 0 };
        let mut out = Vec::new();
        match what {
            What::Same => unreachable!("above"),
            What::Mixed => {
                out.extend(h.steps(steps));
                out.push(give(local("h#", Ty::U64)));
            }
            What::Absorbed => out.extend(h.steps(steps)),
            What::Keyed => {
                let key = |i: usize| local(["k0#", "k1#"][i % 2], Ty::U64);
                let first = |i: usize| xor(word(SIP_START[i]), key(i));
                // One text, or one run of plain items: SipHash of its bytes, as anyone writes it. And a
                // few numbers: of their words. The last word ends with how many bytes there were.
                let written = match steps {
                    [Step::Slice { at, items: Items::Bytes(size) }] => {
                        let bytes = bytes_in(read("p#", at + 8, Ty::I64), *size);
                        out.push(let_("n#", bytes));
                        let (row, n) = (read("p#", *at, bytes_ptr()), local("n#", Ty::I64));
                        let words = binary(BinaryOp::Shr, Ty::I64, n.clone(), int(3));
                        let last = call(self.helper(from, "sip_last"), Ty::U64, vec![row.clone(), n]);
                        h.into = Into::Registers;
                        let mut count = 0;
                        let whole = each(&mut count, words, 8, &[row], |at| {
                            let there = Ty::Ptr(Box::new(Ty::U64));
                            let there = ex(there.clone(), TypedExprKind::Cast { expr: Box::new(at[0].clone()), target_ty: there });
                            h.word(ex(Ty::U64, TypedExprKind::Deref(Box::new(there))))
                        });
                        Some((whole, last))
                    }
                    _ if steps.len() <= SIP_WRITTEN_OUT && steps.iter().all(|s| matches!(s, Step::Number { .. })) => {
                        h.into = Into::Registers;
                        Some((h.steps(steps), word((steps.len() as u64 * 8) << 56)))
                    }
                    _ => None,
                };
                if let Some((words, last)) = written {
                    out.extend((0..4).map(|i| let_(V[i], first(i))));
                    out.extend(words);
                    out.extend(h.word(last));
                    out.push(set(V[2], xor(local(V[2], Ty::U64), word(0xff))));
                    (0..3).for_each(|_| out.extend(sip_round()));
                    let v = |i: usize| local(V[i], Ty::U64);
                    out.push(give(xor(xor(v(0), v(1)), xor(v(2), v(3)))));
                    return out;
                }
                let state = Ty::Array { elem: Box::new(Ty::U64), len: 4 };
                out.push(let_("state#", ex(state.clone(), TypedExprKind::ArrayLit((0..4).map(first).collect()))));
                let first = ex(Ty::U64, TypedExprKind::Index { base: Box::new(local("state#", state)), index: Box::new(int(0)) });
                out.push(let_("s#", ex(Ty::Ptr(Box::new(Ty::U64)), TypedExprKind::AddrOf(Box::new(first)))));
                out.extend(h.steps(steps));
                out.push(give(call(self.helper(from, "sip_end"), Ty::U64, vec![local("s#", Ty::Ptr(Box::new(Ty::U64)))])));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fields flattened, padding left out, adjacent bytes merged and split into 8, 4, 2 and 1; a
    /// step of its own for floats, slices, optionals, choices and long arrays; an overlay refused.
    #[test]
    fn a_type_is_compared_by_a_plan() {
        let src = "type M = { a: i64, b: u8, s: str, c: i32, d: i32 }
type P = { x: i64, y: i64 }
type F = { x: f64, y: f32 }
type Shape = | Circle(f64) | Box(i32, i32) | Nothing
type Mode = | On | Off
type Bits = { lo: u8:3, hi: u8:5, n: u16 }
type Outer = { p: P, tag: u8, m: ?i32 }
type Moded = { n: i32, a: Mode, b: Mode, s: Shape }
type Meters = distinct f64
type Ov = union { i: i64, f: f64 }
type All = { m: M, p: P, f: F, q: ?i64, sh: Shape, two: [2]str, long: [100]i64, texts: [40]str, b: Bits, o: Outer, mo: Moded, me: Meters, ov: Ov }
up fn f(a: *All) -> i64 { return a.p.x }
fn main() { }
";
        let file = std::env::temp_dir().join(format!("strata_plans_{}.str", std::process::id()));
        std::fs::write(&file, src).unwrap();
        let program = Sema::analyze(crate::module::ModuleLoader::new(&file, Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("std"))).load_program(&file).unwrap()).unwrap();
        let _ = std::fs::remove_file(&file);
        let types = &program.types;
        let shown = |plan: &[StepDesc]| plan.iter().map(|s| format!(" {}{}@{}", &format!("{:?}", s.op)[..1], s.len, s.offset)).collect::<String>();
        let (all, declared) = types.structs.iter().enumerate().find(|(_, s)| s.name == "All").map(|(id, s)| (s, types.declared_fields.get(&id))).unwrap();
        let mut out = String::new();
        for (k, f) in all.fields.iter().enumerate() {
            let ty = declared.and_then(|d| d.get(k)).unwrap_or(&f.ty);
            let (plan, plain) = plan_of(types, ty);
            out += &format!("{}{}:{}\n", types.display_ty(ty), if plain { " plain" } else { "" }, shown(&plan));
            if matches!(ty, Ty::Union(_)) {
                out += &variant_plans(types, ty).iter().map(|(tag, plan)| format!("  {tag}{}\n", shown(plan))).collect::<String>();
            }
        }
        assert_eq!(
            out,
            "M: B8@0 B1@8 S16@16 B8@32
P plain: B8@0 B8@8
F: F8@0 F4@8
?i64: O16@0
Shape: C16@0
  0 F8@8
  1 B8@4
  2
[2]str: S16@0 S16@16
[100]i64 plain: B800@0
[40]str: A640@0
Bits: B1@0 B2@2
Outer: B8@0 B8@8 B1@16 O8@20
Moded: B4@0 B2@4 C16@8
Meters: F8@0
Ov: R8@0
"
        );
    }
}
