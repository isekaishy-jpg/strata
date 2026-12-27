//! Loops worked as rows: `loop k in 0..8 { b.x[k] += b.v[k] * dt }` does what `b.x += b.v * dt` does, and
//! becomes the operations on rows (`IrTy::Wide`) that is lowered to.
//!
//! One turn is worked out as an expression first (`Turn`): of the count, of what no turn changes, and of
//! what memory held when the turn began. An `if` is a choice between two such expressions, whatever its
//! blocks. The turns may then be done side by side where none needs what another gave, but for a total of
//! whole numbers, which may be added in any order (SPEC.md), and where no place written is another that is
//! read or written (`Turn::beside`); of two that may be one, that is asked before the loop. Each lane does what
//! its turn did, to the bit: a total of floats is left alone, and so is what the processor has no
//! instruction for.
//!
//! A turn may go down through its items while another place in it goes up, `xs[i]` and `xs[n - 1 - i]`. A row
//! that goes down begins at its last turn's item, and is turned round as it is read and as it is written
//! (`MathOp::Turned`), so that lane `k` is turn `k`'s wherever it came from.
//!
//! Whole numbers are 64 bits wide in the IR whatever their type, and in a lane only as wide as the row's. The
//! low bits of a sum, a difference, a product or what `&`, `|` and `^` give need only the low bits of what
//! they are of, so what is stored in four bytes is worked in four (`Rows::whole`). A comparison and a shift
//! down need the number itself, and are done in lanes that hold it: `Turn::range` says how large each
//! may be.
//!
//! What goes up with the count, `i * 3 + b`, is a row too (`Going`): made once for the first turns, and moved
//! on by what a row's worth of turns adds. Another that goes up by as much is that row and a number.

use crate::ast::{BinaryOp, UnaryOp};
use crate::codegen::emit::{for_each_term_use, for_each_use};
use crate::ir::*;
use crate::few::Few;
use crate::joined::Before;
use crate::opt::{DomTree, code_len, count_defs, instr_def_any, mem_size_bytes, reachable_preds_and_doms};
use crate::quick::{HashMap, HashSet};
use crate::types::GlobalId;
use crate::wide::new_value;

/// The fewest turns worth it and the most of a known number.
const FEWEST: i64 = 4;
const MOST: i64 = 64;
/// How large a turn may be: its blocks as they are walked, and the expressions they come to.
const MOST_BLOCKS: usize = 32;
const MOST_NODES: usize = 240;
/// The most instructions written one row after another. More are a loop.
const STRAIGHT: usize = 96;
/// The most pairs of places asked about before a loop.
const MOST_PAIRS: usize = 4;
/// What putting the lanes of a total together costs, in instructions.
const TOGETHER: usize = 12;

/// Work as rows each loop of `f` that can be: whether there was any.
pub(crate) fn as_rows(f: &mut IrFn) -> bool {
    let mut any = false;
    // Worked out once for all its loops: what is written for one goes in blocks of its own, and says
    // nothing of the values and places of another that was not so before.
    let mut shape: Option<Shape> = None;
    for h in 0..f.blocks.len() {
        let Some(asks) = asked_by(f, h) else { continue };
        let shape = shape.get_or_insert_with(|| Shape::of(f));
        let names = f.vreg_types.len();
        let done = loop_at(f, h, asks, shape)
            .filter(|l| l.turns.is_some_and(|t| (FEWEST..=MOST).contains(&t)))
            .and_then(|l| Turn::of(f, &l, shape).map(|t| (l, t)))
            .is_some_and(|(l, t)| t.write(f, &l));
        if !done {
            f.vreg_types.truncate(names);
        }
        any |= done;
    }
    any
}

/// Put a loop of rows before each loop of `f` that can be worked so whatever its number of turns, which
/// then does what is left: whether there was any. Once, for what is left is such a loop too.
pub(crate) fn rows_first(f: &mut IrFn) -> bool {
    let mut shape: Option<Shape> = None;
    let mut added: Vec<Before> = Vec::new();
    for h in 0..f.blocks.len() {
        let Some(asks) = asked_by(f, h) else { continue };
        let shape = shape.get_or_insert_with(|| Shape::of(f));
        let Some(l) = loop_at(f, h, asks, shape) else { continue };
        // (One that copies or clears goes by 32 bytes already, `joined::copy_loops`.)
        if let Some(t) = Turn::of(f, &l, shape)
            && crate::joined::copy_loop_at(f, h).is_none()
            && let Some(blocks) = t.write_first(f, &l)
        {
            added.push(Before { header: h, inside: l.blocks, blocks });
        }
    }
    let any = !added.is_empty();
    crate::joined::put_before(f, added);
    any
}

/// What is asked of a whole function for each of its loops.
struct Shape {
    /// What leads to each block.
    preds: Vec<Few>,
    doms: DomTree,
    /// How often each value is written, and read.
    defs: Vec<usize>,
    uses: Vec<usize>,
    /// Where each is written, in the order of the values.
    writes: Vec<(VReg, BlockId, usize)>,
    params: HashSet<VReg>,
    /// `private_slots`.
    slots: std::cell::OnceCell<(HashSet<SlotId>, HashMap<VReg, SlotId>)>,
}

impl Shape {
    fn of(f: &IrFn) -> Shape {
        let (preds, doms) = reachable_preds_and_doms(f);
        let mut uses = vec![0; f.vreg_types.len()];
        let mut writes = Vec::new();
        for b in &f.blocks {
            for (k, i) in b.instrs.iter().enumerate() {
                for_each_use(i, |u| uses[u] += 1);
                writes.extend(instr_def_any(i).map(|d| (d, b.id, k)));
            }
            for_each_term_use(&b.term, |u| uses[u] += 1);
        }
        writes.sort_unstable();
        Shape { preds, doms, defs: count_defs(f), uses, writes, params: f.params.iter().map(|p| p.0).collect(), slots: std::cell::OnceCell::new() }
    }

    fn written(&self, v: VReg) -> &[(VReg, BlockId, usize)] {
        let from = self.writes.partition_point(|w| w.0 < v);
        &self.writes[from..from + self.writes[from..].iter().take_while(|w| w.0 == v).count()]
    }

    /// The instruction that makes `v`, or none where the function is given it, if that is the one place
    /// it is written.
    fn made<'f>(&self, f: &'f IrFn, v: VReg) -> Option<Option<&'f Instr>> {
        if self.defs[v] != 1 {
            return None;
        }
        match self.written(v) {
            [] => self.params.contains(&v).then_some(None),
            &[(_, b, k), ..] => Some(Some(&f.blocks[b].instrs[k])),
        }
    }
}

/// What block `h` asks to go into a loop or on: the answer, the count and what it is to stay below.
fn asked_by(f: &IrFn, h: BlockId) -> Option<(VReg, VReg, VReg)> {
    let Terminator::Branch { cond, .. } = f.blocks[h].term else { return None };
    let mut asks = f.blocks[h].instrs.iter().filter(|i| !i.is_mark() && !matches!(i, Instr::ConstInt { .. } | Instr::ConstFloat { .. }));
    let &Instr::BinOp { dst, op: BinaryOp::Lt, lhs, rhs, ty: IrTy::I64, signed: true } = asks.next()? else { return None };
    (asks.next().is_none() && dst == cond).then_some((cond, lhs, rhs))
}

/// A loop that counts.
struct Loop {
    header: BlockId,
    body: BlockId,
    exit: BlockId,
    /// All its blocks but the header.
    blocks: Vec<BlockId>,
    count: VReg,
    limit: VReg,
    /// What it counts from, what to and how many turns that is, where they are known.
    start: Option<i64>,
    end: Option<i64>,
    turns: Option<i64>,
}

fn loop_at(f: &IrFn, h: BlockId, (cond, count, limit): (VReg, VReg, VReg), shape: &Shape) -> Option<Loop> {
    let Shape { defs, preds, doms, uses, .. } = shape;
    let Terminator::Branch { then_bb: body, else_bb: exit, .. } = f.blocks[h].term else { return None };
    let once = |v: VReg| defs[v] == 1;
    // (All it works out besides is constants.)
    if body == h || body == exit || defs[count] != 2 || !once(limit) || !f.blocks[h].instrs.iter().filter_map(instr_def_any).all(once) {
        return None;
    }
    let constant = |v: VReg| match shape.made(f, v) {
        Some(Some(&Instr::ConstInt { val, .. })) => Some(val),
        _ => None,
    };
    let &[a, b] = &preds[h][..] else { return None };
    let (before, last) = match (doms.dominates(h, a), doms.dominates(h, b)) {
        (false, true) => (a, b),
        (true, false) => (b, a),
        _ => return None,
    };
    let mut blocks = vec![last];
    let mut at = 0;
    while at < blocks.len() {
        for &p in preds[blocks[at]].iter() {
            if p != h && !blocks.contains(&p) {
                blocks.push(p);
            }
        }
        at += 1;
        if blocks.len() > MOST_BLOCKS {
            return None;
        }
    }
    if last == h || !blocks.contains(&body) || blocks.contains(&exit) || blocks.contains(&before) || preds[body][..] != [h] {
        return None;
    }
    // Its answer is asked for by its own branch alone.
    if uses[cond] != 1 || blocks.iter().any(|&b| f.blocks[b].instrs.iter().any(|i| instr_def_any(i) == Some(limit))) {
        return None;
    }
    // What the count is when the loop is come to.
    let start = f.blocks[before].instrs.iter().rev().find(|i| instr_def_any(i) == Some(count)).and_then(|i| match *i {
        Instr::ConstInt { val, .. } => Some(val),
        Instr::Copy { src, .. } if once(src) => constant(src),
        _ => None,
    });
    let end = constant(limit);
    let turns = start.zip(end).and_then(|(start, end)| end.checked_sub(start));
    Some(Loop { header: h, body, exit, blocks, count, limit, start, end, turns })
}

/// What a whole number that is the same for every turn, or goes by the count, is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Base {
    Slot(SlotId),
    Global(GlobalId),
    Value(VReg),
}

/// `terms` each so many times, and `turn` times the count, and `off`: all wrapping.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Sum {
    terms: Vec<(Base, i64)>,
    turn: i64,
    off: i64,
}

impl Sum {
    fn number(off: i64) -> Sum {
        Sum { off, ..Sum::default() }
    }

    fn plus(&self, other: &Sum, times: i64) -> Sum {
        let mut terms = self.terms.clone();
        for &(b, by) in &other.terms {
            let by = by.wrapping_mul(times);
            match terms.iter_mut().find(|t| t.0 == b) {
                Some(t) => t.1 = t.1.wrapping_add(by),
                None => terms.push((b, by)),
            }
        }
        terms.retain(|t| t.1 != 0);
        terms.sort_unstable();
        Sum { terms, turn: self.turn.wrapping_add(other.turn.wrapping_mul(times)), off: self.off.wrapping_add(other.off.wrapping_mul(times)) }
    }

    fn times(&self, by: i64) -> Sum {
        Sum::default().plus(self, by)
    }

    fn constant(&self) -> Option<i64> {
        (self.terms.is_empty() && self.turn == 0).then_some(self.off)
    }

    /// The slot or the global it is an address in.
    fn object(&self) -> Option<Base> {
        self.terms.iter().find(|t| !matches!(t.0, Base::Value(_)) && t.1 == 1).map(|t| t.0)
    }
}

type Id = usize;

/// A value of one turn.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    /// A whole number that is a sum.
    Sum(Sum),
    /// A float, by its bits, and one worked out before the loop.
    Real { bits: u64, single: bool },
    Held { value: VReg, single: bool },
    /// What a place held when the turn began.
    Loaded { place: usize, signed: bool },
    /// What a variable held then.
    Carried(VReg),
    Bin { op: BinaryOp, l: Id, r: Id, ty: IrTy, signed: bool },
    /// Moved up or down by a known amount.
    Shift { up: bool, x: Id, by: u8, signed: bool },
    Un { op: UnaryOp, x: Id, ty: IrTy },
    Math { op: MathOp, args: [Id; 3], ty: IrTy },
    Cut { x: Id, size: MemSize, signed: bool },
    ToFloat { x: Id, signed: bool, single: bool },
    ToWhole { x: Id, size: MemSize, signed: bool },
    /// An `f32` as an `f64`.
    Widened(Id),
    /// `yes` where `cond` is not 0.
    Choice { cond: Id, yes: Id, no: Id },
}

/// Somewhere a turn reads or writes, or both: `at.turn` is the size of an item, less than nothing where the
/// turns go down through them, or 0 where every turn reads the same.
struct Place {
    at: Sum,
    size: MemSize,
    /// Every turn touches it.
    always: bool,
    /// A turn reads it when it has written something already.
    read_late: bool,
}

impl Place {
    /// Where the bytes that `turns` turns from `start` on touch begin, past `at.terms`, and how many lie from
    /// there to their end. An address goes round at 64 bits, and so does where they begin.
    fn span(&self, start: i64, turns: i64) -> (i64, i128) {
        let lowest = if self.down() { start.wrapping_add(turns).wrapping_sub(1) } else { start };
        let long = self.at.turn.unsigned_abs() as i128 * (turns as i128 - 1) + mem_size_bytes(self.size) as i128;
        (self.at.off.wrapping_add(self.at.turn.wrapping_mul(lowest)), long)
    }

    /// The turns go down through its items.
    fn down(&self) -> bool {
        self.at.turn < 0
    }
}

/// What a way through a turn comes to.
#[derive(Clone)]
struct State {
    values: HashMap<VReg, Id>,
    /// What each place written holds, and whether it is written whichever way is gone.
    written: Vec<(usize, Id, bool)>,
    touched: Vec<usize>,
}

/// How the turns' shares of a variable are put together.
struct Total {
    variable: VReg,
    op: BinaryOp,
    share: Id,
    /// The type it is cut to at each turn.
    cut: Option<(MemSize, bool)>,
}

struct Turn {
    nodes: Vec<Node>,
    places: Vec<Place>,
    writes: Vec<(usize, Id)>,
    totals: Vec<Total>,
    /// Read after the loop: the count.
    count_after: bool,
    /// The most turns that may be done side by side, where the places of each of these pairs, the first
    /// written, do not lie over each other. Only memory can say whether they do.
    side_by_side: i64,
    apart: Vec<(usize, usize)>,
    /// The least and the most a value from before the loop can be, where how it was made says so.
    limits: HashMap<VReg, (i128, i128)>,
    /// The least and the most the count is in a turn.
    counts: (i128, i128),
    /// What was cut before the loop, to what, and the value that is: the same cut again is that one.
    cuts: Vec<((VReg, MemSize, bool), VReg)>,
}

/// A turn while it is worked out.
struct Reader<'f> {
    f: &'f IrFn,
    shape: &'f Shape,
    count: VReg,
    header: BlockId,
    inside: HashSet<BlockId>,
    /// Written in the loop.
    own: HashSet<VReg>,
    nodes: Vec<Node>,
    places: Vec<Place>,
    /// (As in `Turn`.)
    limits: HashMap<VReg, (i128, i128)>,
    cuts: Vec<((VReg, MemSize, bool), VReg)>,
    walked: usize,
}

fn single(ty: IrTy) -> Option<bool> {
    match ty {
        IrTy::F32 => Some(true),
        IrTy::F64 => Some(false),
        _ => None,
    }
}

/// The least and the most a number of `size` in memory can be, as a register then has it with a sign.
fn held(size: MemSize, signed: bool) -> (i128, i128) {
    let bits = 8 * mem_size_bytes(size) as u32;
    match (size, signed) {
        (MemSize::B1 | MemSize::B2 | MemSize::B4, false) => (0, (1 << bits) - 1),
        (MemSize::B1 | MemSize::B2 | MemSize::B4, true) => (-(1 << (bits - 1)), (1 << (bits - 1)) - 1),
        _ => (i64::MIN as i128, i64::MAX as i128),
    }
}

fn compares(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge)
}

fn add_node(nodes: &mut Vec<Node>, n: Node) -> Id {
    nodes.iter().position(|m| *m == n).unwrap_or_else(|| {
        nodes.push(n);
        nodes.len() - 1
    })
}

fn choice(nodes: &mut Vec<Node>, cond: Id, yes: Id, no: Id) -> Id {
    if yes == no {
        return yes;
    }
    let (is, is_not) = (Node::Sum(Sum::number(1)), Node::Sum(Sum::number(0)));
    if nodes[yes] == is && nodes[no] == is_not && matches!(nodes[cond], Node::Bin { op, .. } if compares(op)) {
        return cond;
    }
    add_node(nodes, Node::Choice { cond, yes, no })
}

fn whole_op(nodes: &mut Vec<Node>, op: BinaryOp, l: Id, r: Id, signed: bool) -> Id {
    if let (Node::Sum(a), Node::Sum(b)) = (&nodes[l], &nodes[r]) {
        let sum = match op {
            BinaryOp::Add => Some(a.plus(b, 1)),
            BinaryOp::Sub => Some(a.plus(b, -1)),
            BinaryOp::Mul => b.constant().map(|c| a.times(c)).or_else(|| a.constant().map(|c| b.times(c))),
            _ => None,
        };
        if let Some(sum) = sum {
            return add_node(nodes, Node::Sum(sum));
        }
    }
    let none = Node::Sum(Sum::number(0));
    match op {
        BinaryOp::Add | BinaryOp::BitOr | BinaryOp::BitXor if nodes[l] == none => return r,
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::BitOr | BinaryOp::BitXor if nodes[r] == none => return l,
        _ => {}
    }
    add_node(nodes, Node::Bin { op, l, r, ty: IrTy::I64, signed })
}

impl<'f> Reader<'f> {
    fn add(&mut self, n: Node) -> Id {
        add_node(&mut self.nodes, n)
    }

    /// `v`, worked out before the loop, as a sum of what it is made of.
    fn before(&mut self, v: VReg, deep: usize) -> Sum {
        let itself = |v: VReg| Sum { terms: vec![(Base::Value(v), 1)], ..Sum::default() };
        let Some(Some(made)) = self.shape.made(self.f, v).filter(|_| deep < 8) else { return itself(v) };
        // What it is made of has to be the same still.
        let mut of = |v: VReg| (self.shape.made(self.f, v).is_some() && !self.own.contains(&v)).then(|| self.before(v, deep + 1));
        match *made {
            Instr::ConstInt { val, .. } => Some(Sum::number(val)),
            Instr::SlotAddr { slot, .. } => Some(Sum { terms: vec![(Base::Slot(slot), 1)], ..Sum::default() }),
            Instr::GlobalAddr { global_id, .. } => Some(Sum { terms: vec![(Base::Global(global_id), 1)], ..Sum::default() }),
            Instr::Copy { src, .. } => of(src),
            Instr::AddImm { src, imm, .. } => of(src).map(|s| s.plus(&Sum::number(imm), 1)),
            Instr::BinOp { op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } => of(lhs).zip(of(rhs)).map(|(a, b)| a.plus(&b, 1)),
            Instr::Trunc { src, size, signed, .. } => {
                let cut = (src, size, signed);
                let first = self.cuts.iter().find(|c| c.0 == cut && self.shape.made(self.f, src).is_some()).map(|c| c.1);
                if first.is_none() {
                    self.cuts.push((cut, v));
                    self.limits.insert(v, held(size, signed));
                }
                first.map(itself)
            }
            Instr::Load { size: size @ (MemSize::B1 | MemSize::B2 | MemSize::B4), signed, .. } => {
                self.limits.insert(v, held(size, signed));
                None
            }
            Instr::BinOp { op, .. } if compares(op) => {
                self.limits.insert(v, (0, 1));
                None
            }
            _ => None,
        }
        .unwrap_or_else(|| itself(v))
    }

    fn value(&mut self, s: &State, v: VReg) -> Id {
        if let Some(&id) = s.values.get(&v) {
            return id;
        }
        if self.own.contains(&v) {
            return self.add(Node::Carried(v));
        }
        let ty = self.f.vreg_types[v];
        let n = match (single(ty), self.shape.made(self.f, v)) {
            (Some(single), Some(Some(&Instr::ConstFloat { val, .. }))) => Node::Real { bits: val.to_bits(), single },
            (Some(single), _) => Node::Held { value: v, single },
            _ => Node::Sum(self.before(v, 0)),
        };
        self.add(n)
    }

    fn place(&mut self, s: &mut State, at: Id, size: MemSize) -> Option<usize> {
        let Node::Sum(at) = &self.nodes[at] else { return None };
        if matches!(size, MemSize::Row { .. }) || at.turn != 0 && at.turn.abs() != mem_size_bytes(size) || at.terms.is_empty() {
            return None;
        }
        // (Rows of smaller numbers are not turned round.)
        if at.turn < 0 && at.turn > -4 {
            return None;
        }
        let k = self.places.iter().position(|p| p.at == *at && p.size == size).unwrap_or_else(|| {
            self.places.push(Place { at: at.clone(), size, always: false, read_late: false });
            self.places.len() - 1
        });
        if !s.touched.contains(&k) {
            s.touched.push(k);
        }
        Some(k)
    }

    /// What is done from block `b` on to the end of the turn.
    fn walk(&mut self, b: BlockId, mut s: State, on_way: &mut Vec<BlockId>) -> Option<State> {
        self.walked += 1;
        if self.walked > MOST_BLOCKS || self.nodes.len() > MOST_NODES || on_way.contains(&b) {
            return None;
        }
        for i in self.f.blocks[b].instrs.iter().filter(|i| !i.is_mark()) {
            self.step(&mut s, i)?;
        }
        match self.f.blocks[b].term {
            Terminator::Jump(t) if t == self.header => Some(s),
            Terminator::Jump(t) => {
                on_way.push(b);
                let out = self.walk(t, s, on_way);
                on_way.pop();
                out
            }
            Terminator::Branch { cond, then_bb, else_bb } => {
                let cond = self.value(&s, cond);
                on_way.push(b);
                let mut ways = [then_bb, else_bb].into_iter().map(|t| {
                    if t == self.header { Some(s.clone()) } else if self.inside.contains(&t) { self.walk(t, s.clone(), on_way) } else { None }
                });
                let (yes, no) = (ways.next()??, ways.next()??);
                drop(ways);
                on_way.pop();
                Some(self.either(cond, yes, no))
            }
            _ => None,
        }
    }

    /// Two ways that meet again.
    fn either(&mut self, cond: Id, yes: State, no: State) -> State {
        let mut values = HashMap::default();
        let mut names: Vec<VReg> = yes.values.keys().chain(no.values.keys()).copied().collect();
        names.sort_unstable();
        names.dedup();
        for v in names {
            let (a, b) = (self.value(&yes, v), self.value(&no, v));
            values.insert(v, choice(&mut self.nodes, cond, a, b));
        }
        let mut places: Vec<usize> = yes.written.iter().chain(&no.written).map(|w| w.0).collect();
        places.sort_unstable();
        places.dedup();
        let written = places
            .into_iter()
            .map(|p| {
                let old = self.add(Node::Loaded { place: p, signed: false });
                let of = |s: &State| s.written.iter().find(|w| w.0 == p).map_or((old, false), |w| (w.1, w.2));
                let ((a, always), (b, too)) = (of(&yes), of(&no));
                (p, choice(&mut self.nodes, cond, a, b), always && too)
            })
            .collect();
        let touched = yes.touched.into_iter().filter(|p| no.touched.contains(p)).collect();
        State { values, written, touched }
    }

    /// `x` cut, where it is from before the loop and that was done there, or takes nothing off it.
    fn cut_before(&mut self, x: Id, size: MemSize, signed: bool) -> Option<Id> {
        let Node::Sum(Sum { terms, turn: 0, off: 0 }) = &self.nodes[x] else { return None };
        let &[(Base::Value(v), 1)] = &terms[..] else { return None };
        let all = held(size, signed);
        if self.limits.get(&v).is_some_and(|r| r.0 >= all.0 && r.1 <= all.1) {
            return Some(x);
        }
        let cut = self.cuts.iter().find(|c| c.0 == (v, size, signed))?.1;
        Some(self.add(Node::Sum(Sum { terms: vec![(Base::Value(cut), 1)], ..Sum::default() })))
    }

    fn step(&mut self, s: &mut State, i: &Instr) -> Option<()> {
        let (dst, id) = match *i {
            Instr::ConstInt { dst, val } => (dst, self.add(Node::Sum(Sum::number(val)))),
            Instr::ConstFloat { dst, val } => (dst, self.add(Node::Real { bits: val.to_bits(), single: self.f.vreg_types[dst] == IrTy::F32 })),
            Instr::Copy { dst, src } => (dst, self.value(s, src)),
            Instr::SlotAddr { dst, slot } => (dst, self.add(Node::Sum(Sum { terms: vec![(Base::Slot(slot), 1)], ..Sum::default() }))),
            Instr::GlobalAddr { dst, global_id } => (dst, self.add(Node::Sum(Sum { terms: vec![(Base::Global(global_id), 1)], ..Sum::default() }))),
            Instr::AddImm { dst, src, imm } => {
                let (x, by) = (self.value(s, src), self.add(Node::Sum(Sum::number(imm))));
                (dst, whole_op(&mut self.nodes, BinaryOp::Add, x, by, true))
            }
            Instr::MulImm { dst, src, imm } => {
                let (x, by) = (self.value(s, src), self.add(Node::Sum(Sum::number(imm as i64))));
                (dst, whole_op(&mut self.nodes, BinaryOp::Mul, x, by, true))
            }
            Instr::ShlImm { dst, src, shift } => {
                let x = self.value(s, src);
                (dst, match &self.nodes[x] {
                    Node::Sum(sum) if shift < 64 => {
                        let sum = sum.times(1i64 << shift);
                        self.add(Node::Sum(sum))
                    }
                    _ => self.add(Node::Shift { up: true, x, by: shift, signed: true }),
                })
            }
            Instr::ShrImm { dst, src, shift, signed } => {
                let x = self.value(s, src);
                (dst, self.add(Node::Shift { up: false, x, by: shift, signed }))
            }
            Instr::BinOp { dst, op, lhs, rhs, ty, signed } => {
                let (l, r) = (self.value(s, lhs), self.value(s, rhs));
                (dst, match ty {
                    IrTy::I64 => whole_op(&mut self.nodes, op, l, r, signed),
                    IrTy::Wide { .. } => return None,
                    _ => self.add(Node::Bin { op, l, r, ty, signed: true }),
                })
            }
            Instr::UnOp { dst, op, src, ty } if !matches!(ty, IrTy::Wide { .. }) => {
                let x = self.value(s, src);
                (dst, self.add(Node::Un { op, x, ty }))
            }
            Instr::Math { dst, op, args, ty } if single(ty).is_some() => {
                let args = args.map(|a| self.value(s, a));
                let args = [args[0], if op.takes() > 1 { args[1] } else { args[0] }, if op.takes() > 2 { args[2] } else { args[0] }];
                (dst, self.add(Node::Math { op, args, ty }))
            }
            Instr::Trunc { dst, src, size, signed } => {
                let x = self.value(s, src);
                (dst, self.cut_before(x, size, signed).unwrap_or_else(|| self.add(Node::Cut { x, size, signed })))
            }
            Instr::IntToFloat { dst, src, signed } => {
                let x = self.value(s, src);
                (dst, self.add(Node::ToFloat { x, signed, single: self.f.vreg_types[dst] == IrTy::F32 }))
            }
            Instr::FloatToInt { dst, src, size, signed } if self.f.vreg_types[src] == IrTy::F32 => {
                let x = self.value(s, src);
                (dst, self.add(Node::ToWhole { x, size, signed }))
            }
            Instr::FloatCast { dst, src, to_f32: false } => {
                let x = self.value(s, src);
                (dst, self.add(Node::Widened(x)))
            }
            Instr::Load { dst, addr, size, signed } => {
                let at = self.value(s, addr);
                let place = self.place(s, at, size)?;
                let float = matches!(size, MemSize::F32 | MemSize::F64);
                match s.written.iter().find(|w| w.0 == place) {
                    // What this turn put there itself, as wide as the place.
                    Some(&(_, x, _)) if float || size == MemSize::B8 => (dst, x),
                    Some(&(_, x, _)) => (dst, self.add(Node::Cut { x, size, signed })),
                    None => {
                        self.places[place].read_late |= !s.written.is_empty();
                        (dst, self.add(Node::Loaded { place, signed: signed && !float }))
                    }
                }
            }
            Instr::Store { addr, val, size } => {
                let (at, val) = (self.value(s, addr), self.value(s, val));
                let place = self.place(s, at, size)?;
                if self.places[place].at.turn == 0 {
                    return None;
                }
                s.written.retain(|w| w.0 != place);
                s.written.push((place, val, true));
                return Some(());
            }
            _ => return None,
        };
        s.values.insert(dst, id);
        Some(())
    }
}

/// The slots whose address goes nowhere but to loads, stores and copies of `f`: nothing else can name a
/// place in one. And which values are an address in which slot.
fn private_slots(f: &IrFn) -> (HashSet<SlotId>, HashMap<VReg, SlotId>) {
    let defs = count_defs(f);
    let mut of: HashMap<VReg, SlotId> = HashMap::default();
    loop {
        let known = of.len();
        for i in f.blocks.iter().flat_map(|b| &b.instrs) {
            let (dst, slot) = match *i {
                Instr::SlotAddr { dst, slot } => (dst, Some(slot)),
                Instr::AddImm { dst, src, .. } | Instr::Copy { dst, src } => (dst, of.get(&src).copied()),
                Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } => (dst, of.get(&lhs).or(of.get(&rhs)).copied()),
                _ => continue,
            };
            if let Some(slot) = slot {
                of.insert(dst, slot);
            }
        }
        if of.len() == known {
            break;
        }
    }
    let mut private: HashSet<SlotId> = f.slots.iter().map(|s| s.id).collect();
    for b in &f.blocks {
        for i in &b.instrs {
            let goes = match *i {
                Instr::BinOp { op: BinaryOp::Add, lhs, rhs, .. } if of.contains_key(&lhs) && of.contains_key(&rhs) => None,
                Instr::SlotAddr { dst, .. } | Instr::AddImm { dst, .. } | Instr::Copy { dst, .. } | Instr::BinOp { dst, op: BinaryOp::Add, ty: IrTy::I64, .. } if defs[dst] == 1 => continue,
                Instr::Load { .. } | Instr::WideLoad { .. } | Instr::MemZero { .. } => continue,
                Instr::MemCopy { over: false, .. } => continue,
                Instr::Store { addr, val, .. } | Instr::WideStore { addr, val, .. } => {
                    if of.contains_key(&addr) && !of.contains_key(&val) {
                        continue;
                    }
                    of.get(&val).copied()
                }
                _ => None,
            };
            if let Some(slot) = goes {
                private.remove(&slot);
                continue;
            }
            if let Instr::SlotAddr { slot, .. } = *i {
                private.remove(&slot);
            }
            for_each_use(i, |u| {
                if !matches!(*i, Instr::Store { addr, .. } | Instr::WideStore { addr, .. } if addr == u)
                    && let Some(slot) = of.get(&u)
                {
                    private.remove(slot);
                }
            });
        }
        for_each_term_use(&b.term, |u| {
            if let Some(slot) = of.get(&u) {
                private.remove(slot);
            }
        });
    }
    (private, of)
}

impl Turn {
    fn of(f: &IrFn, l: &Loop, shape: &Shape) -> Option<Turn> {
        let within = || l.blocks.iter().flat_map(|&b| &f.blocks[b].instrs);
        let own: HashSet<VReg> = within().filter_map(instr_def_any).collect();
        let mut r = Reader { f, shape, count: l.count, header: l.header, inside: l.blocks.iter().copied().collect(), own, nodes: Vec::new(), places: Vec::new(), limits: HashMap::default(), cuts: Vec::new(), walked: 0 };
        let first = r.add(Node::Sum(Sum { turn: 1, ..Sum::default() }));
        let begins = State { values: HashMap::from_iter([(r.count, first)]), written: Vec::new(), touched: Vec::new() };
        let ends = r.walk(l.body, begins, &mut Vec::new())?;
        if r.nodes[*ends.values.get(&l.count)?] != Node::Sum(Sum { turn: 1, off: 1, ..Sum::default() }) {
            return None;
        }
        for &p in &ends.touched {
            r.places[p].always = true;
        }
        let (private, slot_of) = shape.slots.get_or_init(|| private_slots(f));
        // Only sometimes written: the old value written again has to be nobody's to see.
        for &(p, _, always) in &ends.written {
            if !always && !matches!(r.places[p].at.object(), Some(Base::Slot(s)) if private.contains(&s)) {
                return None;
            }
        }
        // Only sometimes read: the memory may not be there the other times.
        let in_frame = |p: &Place| match (&p.at.terms[..], l.start.zip(l.turns)) {
            (&[(Base::Slot(s), 1)], Some((start, turns))) => {
                let (from, long) = p.span(start, turns);
                from >= 0 && from as i128 + long <= f.slots.iter().find(|x| x.id == s).map_or(0, |x| x.size as i128)
            }
            _ => false,
        };
        if r.places.iter().any(|p| !p.always && !in_frame(p)) {
            return None;
        }
        // What is read somewhere else than in the loop.
        let mut here: HashMap<VReg, usize> = HashMap::default();
        for b in l.blocks.iter().chain([&l.header]).map(|&b| &f.blocks[b]) {
            b.instrs.iter().for_each(|i| for_each_use(i, |u| *here.entry(u).or_default() += 1));
            for_each_term_use(&b.term, |u| *here.entry(u).or_default() += 1);
        }
        let after = |v: VReg| shape.uses[v] > here.get(&v).copied().unwrap_or(0);
        let counts = (l.start.unwrap_or(i64::MIN) as i128, l.end.unwrap_or(i64::MAX) as i128 - 1);
        let mut t = Turn { counts, nodes: r.nodes, places: r.places, limits: r.limits, cuts: r.cuts, writes: ends.written.iter().map(|w| (w.0, w.1)).collect(), totals: Vec::new(), count_after: after(l.count), side_by_side: 0, apart: Vec::new() };
        // What a variable is left with: what it had and each turn's share, or nothing that is read.
        let mut left: Vec<(VReg, Id)> = ends.values.into_iter().filter(|v| v.0 != l.count).collect();
        left.sort_unstable();
        for (v, end) in left {
            // (What only it reads itself is nothing's.)
            if t.nodes[end] == Node::Carried(v) || !after(v) {
                continue;
            }
            let total = t.total(v, end)?;
            // A turn that adds nothing leaves it as it was, which has to be what cutting it gives.
            if let (Some(cut), false) = (total.cut, matches!(t.nodes[end], Node::Cut { .. }))
                && !cut_before(f, &r.inside, shape, v, cut)
            {
                return None;
            }
            t.totals.push(total);
        }
        let mut roots: Vec<Id> = t.writes.iter().map(|w| w.1).collect();
        roots.extend(t.totals.iter().map(|t| t.share));
        let seen = t.reached(&roots);
        if seen.iter().any(|&n| matches!(t.nodes[n], Node::Carried(_))) || roots.is_empty() {
            return None;
        }
        let given = |v: VReg| shape.made(f, v) == Some(None);
        (t.side_by_side, t.apart) = t.beside(private, slot_of, &given, l);
        (t.side_by_side >= FEWEST).then_some(t)
    }

    fn parts(&self, n: Id) -> Vec<Id> {
        match self.nodes[n] {
            Node::Bin { l, r, .. } => vec![l, r],
            Node::Shift { x, .. } | Node::Un { x, .. } | Node::Cut { x, .. } | Node::ToFloat { x, .. } | Node::ToWhole { x, .. } | Node::Widened(x) => vec![x],
            Node::Math { args, .. } => args.to_vec(),
            Node::Choice { cond, yes, no } => vec![cond, yes, no],
            _ => Vec::new(),
        }
    }

    /// All that `roots` are worked out from, themselves among them.
    fn reached(&self, roots: &[Id]) -> Vec<Id> {
        let mut seen: Vec<Id> = Vec::new();
        let mut left = roots.to_vec();
        while let Some(n) = left.pop() {
            if !seen.contains(&n) {
                seen.push(n);
                left.extend(self.parts(n));
            }
        }
        seen
    }

    fn reads(&self, n: Id, v: VReg) -> bool {
        self.reached(&[n]).iter().any(|&n| self.nodes[n] == Node::Carried(v))
    }

    /// `end`, what `v` is left with, as what it had and a share put to it.
    fn total(&mut self, v: VReg, end: Id) -> Option<Total> {
        let cut = self.cut(end, v);
        if cut.is_some_and(|c| !self.left_as(end, v, c)) {
            return None;
        }
        let bytes = cut.map_or(8, |c| mem_size_bytes(c.0));
        [BinaryOp::Add, BinaryOp::BitOr, BinaryOp::BitXor, BinaryOp::BitAnd].into_iter().find_map(|op| {
            let share = self.share(end, v, op, bytes)?;
            Some(Total { variable: v, op, share, cut })
        })
    }

    /// The type that the way from `n` to what `v` had is cut to last.
    fn cut(&self, n: Id, v: VReg) -> Option<(MemSize, bool)> {
        match self.nodes[n] {
            Node::Cut { size, signed, .. } => Some((size, signed)),
            Node::Choice { yes, no, .. } => [yes, no].into_iter().filter(|&n| self.reads(n, v)).find_map(|n| self.cut(n, v)),
            _ => None,
        }
    }

    /// Whether each way to `n` ends with that cut, or leaves `v` as it was.
    fn left_as(&self, n: Id, v: VReg, cut: (MemSize, bool)) -> bool {
        match self.nodes[n] {
            Node::Cut { size, signed, .. } => (size, signed) == cut,
            Node::Choice { yes, no, .. } => self.left_as(yes, v, cut) && self.left_as(no, v, cut),
            Node::Carried(c) => c == v,
            _ => false,
        }
    }

    fn share(&mut self, n: Id, v: VReg, op: BinaryOp, bytes: i64) -> Option<Id> {
        match self.nodes[n] {
            Node::Carried(c) if c == v => Some(add_node(&mut self.nodes, Node::Sum(Sum::number(if op == BinaryOp::BitAnd { -1 } else { 0 })))),
            Node::Bin { op: o, l, r, ty: IrTy::I64, signed } if o == op || op == BinaryOp::Add && o == BinaryOp::Sub => {
                let (mine, other) = match (self.reads(l, v), self.reads(r, v)) {
                    (true, false) => (l, r),
                    (false, true) if o != BinaryOp::Sub => (r, l),
                    _ => return None,
                };
                let mine = self.share(mine, v, op, bytes)?;
                Some(whole_op(&mut self.nodes, o, mine, other, signed))
            }
            Node::Cut { x, size, .. } if mem_size_bytes(size) >= bytes => self.share(x, v, op, bytes),
            Node::Choice { cond, yes, no } if !self.reads(cond, v) => {
                let (yes, no) = (self.share(yes, v, op, bytes)?, self.share(no, v, op, bytes)?);
                Some(choice(&mut self.nodes, cond, yes, no))
            }
            _ => None,
        }
    }

    /// How many turns one after another write no place that another of them reads or writes, and which
    /// places to ask about, known by names that say nothing of each other.
    fn beside(&self, private: &HashSet<SlotId>, slot_of: &HashMap<VReg, SlotId>, given: &dyn Fn(VReg) -> bool, l: &Loop) -> (i64, Vec<(usize, usize)>) {
        let whole = |p: &Place| l.start.zip(l.turns).map(|(start, turns)| p.span(start, turns));
        let elsewhere = |a: &Place, b: &Place| {
            let hidden = |p: Option<Base>| matches!(p, Some(Base::Slot(s)) if private.contains(&s));
            let object = |p: &Place| {
                p.at.object().or_else(|| p.at.terms.iter().find_map(|t| if let Base::Value(v) = t.0 { slot_of.get(&v).map(|&s| Base::Slot(s)) } else { None }))
            };
            // What the function was given was made before its frame was, so it leads to nothing in it.
            let from_outside = |p: &Place| p.at.terms.iter().all(|t| matches!(t.0, Base::Value(v) if given(v)));
            match (object(a), object(b)) {
                (Some(x), Some(y)) => x != y,
                (Some(Base::Slot(_)), None) if from_outside(b) => true,
                (None, Some(Base::Slot(_))) if from_outside(a) => true,
                (x, y) => hidden(x) || hidden(y),
            }
        };
        let mut asks: Vec<(usize, usize)> = Vec::new();
        let mut most = i64::MAX;
        for &(at, _) in &self.writes {
            let w = &self.places[at];
            for (k, p) in self.places.iter().enumerate().filter(|x| x.0 != at) {
                if w.at.terms != p.at.terms {
                    if !elsewhere(w, p) && !asks.contains(&(k, at)) {
                        asks.push((at, k));
                    }
                    continue;
                }
                let past = |from: i64, to: i64| to.wrapping_sub(from) as u64 as i128;
                let never = whole(w).zip(whole(p)).is_some_and(|((a, long), (b, other))| past(a, b) >= long && past(b, a) >= other);
                // What is only read, and by an earlier turn than writes it, is read by an earlier row, or by
                // the same one, which reads before it writes.
                let far = if w.at.turn == p.at.turn { p.at.off.wrapping_sub(w.at.off).saturating_mul(w.at.turn.signum()) } else { 0 };
                let ahead = far >= mem_size_bytes(p.size) && !self.writes.iter().any(|w| w.0 == k);
                if !never && !ahead {
                    // Two turns so far apart that one row never has both are in the order they were.
                    most = most.min(far.saturating_abs() / w.at.turn.abs());
                }
            }
        }
        if asks.len() > MOST_PAIRS { (0, asks) } else { (most, asks) }
    }

    /// The least and the most a whole number can be, as a register has it, with a sign.
    fn range(&self, n: Id) -> (i128, i128) {
        const ALL: (i128, i128) = (i64::MIN as i128, i64::MAX as i128);
        let within = |r: (i128, i128)| if r.0 >= ALL.0 && r.1 <= ALL.1 { r } else { ALL };
        match self.nodes[n] {
            Node::Sum(ref s) => {
                let mut r = (s.off as i128, s.off as i128);
                let mut add = |(a, b): (i128, i128), by: i64| {
                    let (a, b) = (a * by as i128, b * by as i128);
                    r = (r.0.saturating_add(a.min(b)), r.1.saturating_add(a.max(b)));
                };
                for t in &s.terms {
                    let Some(&limits) = (if let Base::Value(v) = t.0 { self.limits.get(&v) } else { None }) else { return ALL };
                    add(limits, t.1);
                }
                if s.turn != 0 {
                    add(self.counts, s.turn);
                }
                within(r)
            }
            Node::Loaded { place, signed } => held(self.places[place].size, signed),
            Node::Cut { x, size, signed } => {
                let (all, x) = (held(size, signed), self.range(x));
                if x.0 >= all.0 && x.1 <= all.1 { x } else { all }
            }
            Node::Bin { op, .. } if compares(op) => (0, 1),
            Node::Bin { op, l, r, ty: IrTy::I64, .. } => {
                let ((a, b), (c, d)) = (self.range(l), self.range(r));
                match op {
                    BinaryOp::Add => within((a + c, b + d)),
                    BinaryOp::Sub => within((a - d, b - c)),
                    BinaryOp::Mul => {
                        let all = [a * c, a * d, b * c, b * d];
                        within((*all.iter().min().expect("four"), *all.iter().max().expect("four")))
                    }
                    BinaryOp::BitAnd if a >= 0 && c >= 0 => (0, b.min(d)),
                    BinaryOp::BitAnd if a >= 0 => (0, b),
                    BinaryOp::BitAnd if c >= 0 => (0, d),
                    BinaryOp::BitOr | BinaryOp::BitXor if a >= 0 && c >= 0 => (0, (1i128 << (128 - (b | d).leading_zeros())) - 1),
                    // As many bits below the sign as the longer of the two has.
                    BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor => {
                        let bits = 128 - [a, b, c, d].iter().fold(0, |all, &x| all | if x < 0 { !x } else { x }).leading_zeros();
                        (-(1i128 << bits), (1i128 << bits) - 1)
                    }
                    _ => ALL,
                }
            }
            Node::Shift { up: true, x, by, .. } => {
                let (a, b) = self.range(x);
                within((a << by, b << by))
            }
            Node::Shift { x, by, signed, .. } => {
                let (a, b) = self.range(x);
                if signed || a >= 0 { (a >> by, b >> by) } else if by > 0 { (0, u64::MAX as i128 >> by) } else { ALL }
            }
            Node::Un { op: UnaryOp::Neg, x, ty: IrTy::I64 } => {
                let (a, b) = self.range(x);
                within((-b, -a))
            }
            Node::Un { op: UnaryOp::Not, .. } => (0, 1),
            Node::ToWhole { size, signed, .. } => held(size, signed),
            Node::Choice { yes, no, .. } => {
                let ((a, b), (c, d)) = (self.range(yes), self.range(no));
                (a.min(c), b.max(d))
            }
            _ => ALL,
        }
    }

    /// `n`, or what is cut to make it, where the lowest `bytes` bytes of that are the same.
    fn uncut(&mut self, mut n: Id, bytes: usize) -> Id {
        loop {
            n = match self.nodes[n] {
                Node::Cut { x, size, signed } => {
                    let (all, r) = (held(size, signed), self.range(x));
                    if bytes > mem_size_bytes(size) as usize && (r.0 < all.0 || r.1 > all.1) {
                        return n;
                    }
                    x
                }
                Node::Sum(Sum { ref terms, turn: 0, off: 0 }) => {
                    let &[(Base::Value(v), 1)] = &terms[..] else { return n };
                    let Some(&((of, ..), _)) = self.cuts.iter().find(|c| c.1 == v && bytes <= mem_size_bytes(c.0.1) as usize) else { return n };
                    add_node(&mut self.nodes, Node::Sum(Sum { terms: vec![(Base::Value(of), 1)], ..Sum::default() }))
                }
                _ => return n,
            }
        }
    }

    /// Whether it is yes or no.
    fn is_answer(&self, n: Id) -> bool {
        match self.nodes[n] {
            Node::Bin { op, .. } if compares(op) => true,
            Node::Bin { op: BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor, l, r, ty: IrTy::I64, .. } => self.is_answer(l) && self.is_answer(r),
            Node::Choice { yes, no, .. } => self.is_answer(yes) && self.is_answer(no),
            Node::Sum(ref s) => matches!(s.constant(), Some(0 | 1)),
            Node::Un { op: UnaryOp::Not, .. } => true,
            _ => false,
        }
    }

    /// Write the loop as rows, with the most lanes there are instructions for, if that is less to do.
    fn write(mut self, f: &mut IrFn, l: &Loop) -> bool {
        let Some((start, turns)) = l.start.zip(l.turns).filter(|_| self.apart.is_empty()) else { return false };
        let most = self.side_by_side;
        [32, 16, 8, 4].into_iter().filter(|&n| turns % n == 0 && n <= most).any(|n| {
            let names = f.vreg_types.len();
            let done = self.write_by(f, l, (start, turns), n as usize).is_some();
            if !done {
                f.vreg_types.truncate(names);
            }
            done
        })
    }

    /// How much a turn does, in instructions.
    fn work(&self) -> usize {
        let mut roots: Vec<Id> = self.writes.iter().map(|w| w.1).collect();
        roots.extend(self.totals.iter().map(|t| t.share));
        self.reached(&roots).iter().filter(|&&n| !matches!(self.nodes[n], Node::Sum(Sum { turn: 0, .. }) | Node::Real { .. } | Node::Held { .. })).count() + self.writes.len() + self.totals.len()
    }

    fn write_by(&mut self, f: &mut IrFn, l: &Loop, (start, turns): (i64, i64), n: usize) -> Option<()> {
        let each: Vec<Share> = (0..self.totals.len()).map(|k| self.shared(k, Some(turns), n)).collect();
        let groups = turns / n as i64;
        let work = self.work();

        let mut rows = Rows { turn: self, f, n, once: Vec::new(), now: Vec::new(), same: Vec::new(), held: Vec::new(), made: Vec::new(), placed: Vec::new(), going: Vec::new(), begun: Vec::new(), taken_in: 0, start: Some(start), at: At::Turn(start) };
        // One row's worth, to see that it can be done and what it comes to.
        rows.group(&each)?;
        let one = code_len(&rows.now);
        let together = each.iter().filter(|s| matches!(s, Share::Lanes(_))).count() * TOGETHER;
        if (one * groups as usize + code_len(&rows.once) + together) * 3 > work * turns as usize * 2 {
            return None;
        }
        let straight = one * groups as usize <= STRAIGHT;
        rows.start_again();

        let after = rows.f.blocks.len();
        let mut ends: Vec<Instr> = Vec::new();
        let mut turns_block: Option<(Vec<Instr>, VReg)> = None;
        let mut now: Vec<Instr> = Vec::new();
        let mut totals: Vec<VReg> = Vec::new();
        if straight {
            for g in 0..groups {
                rows.at = At::Turn(start + g * n as i64);
                let shares = rows.group(&each)?;
                now.append(&mut rows.now);
                rows.made.clear();
                rows.placed.clear();
                if g == 0 {
                    totals = shares;
                    continue;
                }
                for (k, share) in shares.into_iter().enumerate() {
                    let (op, ty) = each[k].put(rows.turn.totals[k].op, n);
                    let dst = new_value(rows.f, ty);
                    now.push(Instr::BinOp { dst, op, lhs: totals[k], rhs: share, ty, signed: true });
                    totals[k] = dst;
                }
            }
        } else {
            let count = new_value(rows.f, IrTy::I64);
            rows.at = At::Count(count);
            let first = rows.constant(start);
            now.push(Instr::Copy { dst: count, src: first });
            totals = rows.nothing_yet(&each, &mut now);
            turns_block = Some((rows.rows_turn(&each, &totals, count)?, count));
            now.append(&mut rows.begun);
        }
        rows.put_to_totals(&each, &totals, Many::Known(turns), &mut ends);
        if rows.turn.count_after {
            let last = new_value(rows.f, IrTy::I64);
            ends.push(Instr::ConstInt { dst: last, val: start + turns });
            ends.push(Instr::Copy { dst: l.count, src: last });
        }
        // Where the statement in it starts, for who asks what line a place is of.
        let mark = rows.f.blocks[l.body].instrs.iter().find(|i| matches!(i, Instr::Pos { .. })).cloned();
        let mut before: Vec<Instr> = mark.into_iter().collect();
        before.append(&mut rows.once);
        before.append(&mut now);
        let f = rows.f;
        match turns_block {
            None => {
                before.append(&mut ends);
                f.blocks.push(BasicBlock { id: after, instrs: before, term: Terminator::Jump(l.exit) });
            }
            Some((turn, count)) => {
                let (limit, more) = (new_value(f, IrTy::I64), new_value(f, IrTy::I64));
                before.push(Instr::ConstInt { dst: limit, val: start + turns });
                let test = Instr::BinOp { dst: more, op: BinaryOp::Lt, lhs: count, rhs: limit, ty: IrTy::I64, signed: true };
                let (header, body, end) = (after + 1, after + 2, after + 3);
                f.blocks.push(BasicBlock { id: after, instrs: before, term: Terminator::Jump(header) });
                f.blocks.push(BasicBlock { id: header, instrs: vec![test], term: Terminator::Branch { cond: more, then_bb: body, else_bb: end } });
                f.blocks.push(BasicBlock { id: body, instrs: turn, term: Terminator::Jump(header) });
                f.blocks.push(BasicBlock { id: end, instrs: ends, term: Terminator::Jump(l.exit) });
            }
        }
        // The loop as it was is left unreached, for the clean-up to take.
        f.blocks[l.header].term = Terminator::Jump(after);
        Some(())
    }

    /// A loop of rows to go before the loop, which does the turns that are left, if that is less to do.
    fn write_first(mut self, f: &mut IrFn, l: &Loop) -> Option<Vec<BasicBlock>> {
        let most = self.side_by_side.min(l.turns.unwrap_or(i64::MAX));
        [32, 16, 8, 4].into_iter().filter(|&n| n <= most).find_map(|n| {
            let names = f.vreg_types.len();
            let done = self.write_first_by(f, l, n as usize);
            if done.is_none() {
                f.vreg_types.truncate(names);
            }
            done
        })
    }

    fn write_first_by(&mut self, f: &mut IrFn, l: &Loop, n: usize) -> Option<Vec<BasicBlock>> {
        let each: Vec<Share> = (0..self.totals.len()).map(|k| self.shared(k, l.turns, n)).collect();
        let work = self.work();
        let mut rows = Rows { turn: self, f, n, once: Vec::new(), now: Vec::new(), same: Vec::new(), held: Vec::new(), made: Vec::new(), placed: Vec::new(), going: Vec::new(), begun: Vec::new(), taken_in: 0, start: l.start, at: At::Count(l.count) };
        let mut nothing = Vec::new();
        let totals = rows.nothing_yet(&each, &mut nothing);
        let turn = rows.rows_turn(&each, &totals, l.count)?;
        // (Both step the count and ask about it.)
        if (code_len(&turn) - rows.taken_in) * 3 > (work + 2) * n * 2 {
            return None;
        }

        // Whether there is a turn at all, for what is left is a number without a sign from there on. (From
        // nothing up to less than nothing is a multiple of `n` that is less than nothing too.)
        let mut asks: Vec<Instr> = Vec::new();
        let limit = match l.end {
            Some(val) => {
                let dst = new_value(rows.f, IrTy::I64);
                asks.push(Instr::ConstInt { dst, val });
                dst
            }
            None => l.limit,
        };
        let below = |f: &mut IrFn, lhs: VReg, rhs: VReg, out: &mut Vec<Instr>| {
            let dst = new_value(f, IrTy::I64);
            out.push(Instr::BinOp { dst, op: BinaryOp::Lt, lhs, rhs, ty: IrTy::I64, signed: true });
            dst
        };
        let mut blocks: Vec<BasicBlock> = Vec::new();
        let asked_first = (l.start != Some(0)) as usize;
        let ask_apart = !rows.turn.apart.is_empty() as usize;
        let header = l.header + asked_first + ask_apart + 4;
        if asked_first == 1 {
            let some = below(rows.f, l.count, limit, &mut asks);
            blocks.push(BasicBlock { id: l.header, instrs: std::mem::take(&mut asks), term: Terminator::Branch { cond: some, then_bb: l.header + 1, else_bb: header } });
        }
        // As many turns as rows do, and the count then.
        let id = l.header + asked_first;
        let mut left = limit;
        if asked_first == 1 {
            left = new_value(rows.f, IrTy::I64);
            asks.push(Instr::BinOp { dst: left, op: BinaryOp::Sub, lhs: limit, rhs: l.count, ty: IrTy::I64, signed: true });
        }
        let [whole, many] = [0; 2].map(|_| new_value(rows.f, IrTy::I64));
        asks.push(Instr::ConstInt { dst: whole, val: -(n as i64) });
        asks.push(Instr::BinOp { dst: many, op: BinaryOp::BitAnd, lhs: left, rhs: whole, ty: IrTy::I64, signed: true });
        let mut stop = many;
        if asked_first == 1 {
            stop = new_value(rows.f, IrTy::I64);
            asks.push(Instr::BinOp { dst: stop, op: BinaryOp::Add, lhs: l.count, rhs: many, ty: IrTy::I64, signed: true });
        }
        let some = below(rows.f, l.count, stop, &mut asks);
        blocks.push(BasicBlock { id, instrs: asks, term: Terminator::Branch { cond: some, then_bb: id + 1, else_bb: header } });

        let mark = rows.f.blocks[l.body].instrs.iter().find(|i| matches!(i, Instr::Pos { .. })).cloned();
        let mut before: Vec<Instr> = mark.into_iter().collect();
        let apart = rows.apart(l.count, many);
        before.append(&mut rows.once);
        let mut id = id;
        if let Some(apart) = apart {
            id += 1;
            blocks.push(BasicBlock { id, instrs: std::mem::take(&mut before), term: Terminator::Branch { cond: apart, then_bb: id + 1, else_bb: header } });
        }
        before.append(&mut nothing);
        before.append(&mut rows.begun);
        blocks.push(BasicBlock { id: id + 1, instrs: before, term: Terminator::Jump(id + 2) });
        let mut turn = turn;
        let more = below(rows.f, l.count, stop, &mut turn);
        blocks.push(BasicBlock { id: id + 2, instrs: turn, term: Terminator::Branch { cond: more, then_bb: id + 2, else_bb: id + 3 } });
        let mut ends = Vec::new();
        rows.put_to_totals(&each, &totals, Many::Value(many), &mut ends);
        blocks.push(BasicBlock { id: id + 3, instrs: ends, term: Terminator::Jump(header) });
        Some(blocks)
    }

    /// How the turns' shares of total number `k` are added up.
    fn shared(&self, k: usize, turns: Option<i64>, n: usize) -> Share {
        let Total { op, share, cut, .. } = self.totals[k];
        let zero = |n: Id| matches!(&self.nodes[n], Node::Sum(s) if s.constant() == Some(0));
        if op == BinaryOp::Add {
            if self.is_answer(share) {
                return Share::Count { of: share, each: 1, none: 0 };
            }
            match self.nodes[share] {
                Node::Bin { op: BinaryOp::Sub, l, r, .. } if zero(l) && self.is_answer(r) => return Share::Count { of: r, each: -1, none: 0 },
                Node::Choice { cond, yes, no } => {
                    let number = |n: Id| if let Node::Sum(s) = &self.nodes[n] { s.constant() } else { None };
                    if let (Some(yes), Some(no)) = (number(yes), number(no)) {
                        return Share::Count { of: cond, each: yes.wrapping_sub(no), none: no };
                    }
                }
                _ => {}
            }
        }
        // The narrowest lanes that hold the whole of it, or all of it that is kept.
        let (least, most) = self.range(share);
        let most = least.abs().max(most.abs()).saturating_mul(if op == BinaryOp::Add { turns.map_or(i128::MAX, i128::from) } else { 1 });
        let kept = cut.map_or(8, |c| mem_size_bytes(c.0) as usize);
        let narrow = [2usize, 4].into_iter().find(|&w| w < kept && most < 1 << (8 * w - 1) && w * n >= 16);
        Share::Lanes(narrow.unwrap_or(kept))
    }
}

/// How the shares of a total are added up: in lanes so many bytes wide, or by counting the answers that
/// are yes, each of which gives so much, and each that is no.
#[derive(Clone, Copy)]
enum Share {
    Lanes(usize),
    Count { of: Id, each: i64, none: i64 },
}

impl Share {
    /// What puts one row's share to those before, and as what.
    fn put(&self, op: BinaryOp, n: usize) -> (BinaryOp, IrTy) {
        match *self {
            Share::Lanes(w) => (op, IrTy::Wide { of: signed_kind(w), n: n as u8 }),
            Share::Count { .. } => (BinaryOp::Add, IrTy::I64),
        }
    }
}

/// Whether all that `v` is given outside the blocks `inside` is a number of the type `cut`.
fn cut_before(f: &IrFn, inside: &HashSet<BlockId>, shape: &Shape, v: VReg, cut: (MemSize, bool)) -> bool {
    let all = held(cut.0, cut.1);
    let is = |i: &Instr| match *i {
        Instr::ConstInt { val, .. } => (all.0..=all.1).contains(&(val as i128)),
        Instr::Trunc { size, signed, .. } | Instr::Load { size, signed, .. } => (size, signed) == cut,
        _ => false,
    };
    !shape.params.contains(&v)
        && shape.written(v).iter().filter(|w| !inside.contains(&w.1)).all(|&(_, b, k)| match f.blocks[b].instrs[k] {
            Instr::Copy { src, .. } => matches!(shape.made(f, src), Some(Some(i)) if is(i)),
            ref i => is(i),
        })
}

fn signed_kind(bytes: usize) -> Kind {
    match bytes {
        1 => Kind::I8,
        2 => Kind::I16,
        4 => Kind::I32,
        _ => Kind::I64,
    }
}

fn unsigned_kind(bytes: usize) -> Kind {
    match bytes {
        1 => Kind::U8,
        2 => Kind::U16,
        4 => Kind::U32,
        _ => Kind::U64,
    }
}

fn holds(kind: Kind, r: (i128, i128)) -> bool {
    let bits = 8 * kind.bytes() as u32;
    let (least, most) = if kind.is_signed() { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) } else { (0, (1i128 << bits) - 1) };
    r.0 >= least && r.1 <= most
}

/// `v * by`, worked out at the end of `out`.
fn times(f: &mut IrFn, v: VReg, by: i64, out: &mut Vec<Instr>) -> VReg {
    if by == 1 {
        return v;
    }
    let (dst, rhs) = (new_value(f, IrTy::I64), new_value(f, IrTy::I64));
    out.push(Instr::ConstInt { dst: rhs, val: by });
    out.push(Instr::BinOp { dst, op: BinaryOp::Mul, lhs: v, rhs, ty: IrTy::I64, signed: true });
    dst
}

/// `v + by`, worked out at the end of `out`.
fn add_number(f: &mut IrFn, v: VReg, by: i64, out: &mut Vec<Instr>) -> VReg {
    if by == 0 {
        return v;
    }
    let dst = new_value(f, IrTy::I64);
    if i32::try_from(by).is_ok() {
        out.push(Instr::AddImm { dst, src: v, imm: by });
    } else {
        let rhs = new_value(f, IrTy::I64);
        out.push(Instr::ConstInt { dst: rhs, val: by });
        out.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: v, rhs, ty: IrTy::I64, signed: true });
    }
    dst
}

/// How many turns there are: a number that is known, or what a value says.
#[derive(Clone, Copy)]
enum Many {
    Known(i64),
    Value(VReg),
}

/// Which turn a row begins with: one that is known, or what a count says.
#[derive(Clone, Copy)]
enum At {
    Turn(i64),
    Count(VReg),
}

/// One row's worth of turns being written.
struct Rows<'t> {
    turn: &'t mut Turn,
    f: &'t mut IrFn,
    n: usize,
    /// What is done once, before all of them, and what each row's worth does.
    once: Vec<Instr>,
    now: Vec<Instr>,
    /// Sums worked out before, and rows of one number.
    same: Vec<(Sum, VReg)>,
    held: Vec<((Id, Kind), VReg)>,
    made: Vec<((Id, Kind), VReg)>,
    /// Where the rows of places are, for these turns.
    placed: Vec<(usize, VReg)>,
    /// The rows that go up with the count, and what begins them, done where the count begins.
    going: Vec<Going>,
    begun: Vec<Instr>,
    /// How many instructions only work out an address that a load or a store takes in.
    taken_in: usize,
    /// The first turn, where it is known.
    start: Option<i64>,
    at: At,
}

/// A row of what `sum` comes to in the turns from the one that is done on; from turn `first` on where they are
/// written one after another.
struct Going {
    sum: Sum,
    kind: Kind,
    first: i64,
    row: VReg,
    /// What is added to it where they are a loop.
    step: Option<VReg>,
}

impl Rows<'_> {
    fn start_again(&mut self) {
        self.once.clear();
        self.now.clear();
        self.same.clear();
        self.held.clear();
        self.made.clear();
        self.placed.clear();
        self.going.clear();
        self.begun.clear();
        self.taken_in = 0;
    }

    fn ty(&self, of: Kind) -> IrTy {
        IrTy::Wide { of, n: self.n as u8 }
    }

    fn fits(&self, bytes: usize) -> bool {
        bytes * self.n <= 32
    }

    fn math(&mut self, op: MathOp, args: [VReg; 3], ty: IrTy) -> VReg {
        let dst = new_value(self.f, ty);
        self.now.push(Instr::Math { dst, op, args, ty });
        dst
    }

    fn whole_number(&mut self, op: BinaryOp, lhs: VReg, rhs: VReg) -> VReg {
        let dst = new_value(self.f, IrTy::I64);
        self.now.push(Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed: true });
        dst
    }

    /// A number known before the loop.
    fn constant(&mut self, val: i64) -> VReg {
        self.sum(&Sum::number(val))
    }

    /// The sum `s`, in which the count has no part, worked out before.
    fn sum(&mut self, s: &Sum) -> VReg {
        if let Some(had) = self.same.iter().find(|h| h.0 == *s) {
            return had.1;
        }
        let mut total: Option<VReg> = None;
        for &(b, by) in &s.terms {
            let mut v = match b {
                Base::Value(v) => v,
                Base::Slot(slot) => {
                    let dst = new_value(self.f, IrTy::I64);
                    self.once.push(Instr::SlotAddr { dst, slot });
                    dst
                }
                Base::Global(global_id) => {
                    let dst = new_value(self.f, IrTy::I64);
                    self.once.push(Instr::GlobalAddr { dst, global_id });
                    dst
                }
            };
            if by != 1 {
                let (times, dst) = (self.constant(by), new_value(self.f, IrTy::I64));
                self.once.push(Instr::BinOp { dst, op: BinaryOp::Mul, lhs: v, rhs: times, ty: IrTy::I64, signed: true });
                v = dst;
            }
            total = Some(match total {
                None => v,
                Some(t) => {
                    let dst = new_value(self.f, IrTy::I64);
                    self.once.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: t, rhs: v, ty: IrTy::I64, signed: true });
                    dst
                }
            });
        }
        let v = match total {
            None => {
                let dst = new_value(self.f, IrTy::I64);
                self.once.push(Instr::ConstInt { dst, val: s.off });
                dst
            }
            Some(t) => add_number(self.f, t, s.off, &mut self.once),
        };
        self.same.push((s.clone(), v));
        v
    }

    /// Where the row of place `p` is.
    fn address(&mut self, p: usize) -> VReg {
        // (In a loop each load and store takes the working out in, or as many as should share it:
        // `opt::share_addresses`.)
        if let (Some(had), At::Turn(_)) = (self.placed.iter().find(|x| x.0 == p), self.at) {
            return had.1;
        }
        let at = self.turn.places[p].at.clone();
        let base = self.sum(&Sum { terms: at.terms, turn: 0, off: 0 });
        // Of a row that goes down, the last turn's item is the first there. (An address goes round.)
        let off = if at.turn < 0 { at.off.wrapping_add(at.turn.wrapping_mul(self.n as i64 - 1)) } else { at.off };
        let (from, off) = match self.at {
            At::Turn(k) => (base, off.wrapping_add(at.turn.wrapping_mul(k))),
            At::Count(count) => {
                let shift = at.turn.trailing_zeros() as u8;
                let mut by = count;
                if shift > 0 {
                    by = new_value(self.f, IrTy::I64);
                    self.now.push(Instr::ShlImm { dst: by, src: count, shift });
                }
                if shift <= 3 && at.turn > 0 {
                    self.taken_in += 1 + (shift > 0) as usize + (off != 0) as usize;
                }
                (self.whole_number(if at.turn < 0 { BinaryOp::Sub } else { BinaryOp::Add }, base, by), off)
            }
        };
        let to = add_number(self.f, from, off, &mut self.now);
        self.placed.push((p, to));
        to
    }

    /// Whether the places that are asked about lie so that `many` turns from `count` on may be done a row at
    /// a time, worked out before.
    fn apart(&mut self, count: VReg, many: VReg) -> Option<VReg> {
        let mut all: Option<VReg> = None;
        for (w, p) in self.turn.apart.clone() {
            let written = self.turn.writes.iter().any(|x| x.0 == p);
            let late = self.turn.places[p].read_late;
            let [(to, step, size), (from, by, long)] = [w, p].map(|x| {
                let Place { at, size, .. } = &self.turn.places[x];
                (Sum { turn: 0, ..at.clone() }, at.turn, mem_size_bytes(*size))
            });
            let [to, from] = [to, from].map(|s| self.sum(&s));
            let is = if step == by && step > 0 {
                // How far after the one the other is written: by less than a row, a turn would read, in its
                // own row, what one before it wrote. Where both are written, or the turn reads what it may
                // have written itself, nor may it be as little before.
                let far = self.once_whole(BinaryOp::Sub, to, from);
                let row = self.n as i64 * size;
                let (more, least) = if written { (row - 1, 2 * row - 1) } else if late { (size - 1, row + size - 1) } else { (-1, row - 1) };
                let far = add_number(self.f, far, more, &mut self.once);
                let least = self.constant(least);
                self.once_asks(BinaryOp::Ge, far, least)
            } else {
                // One ends before the other begins.
                let mut ends = |start: VReg, step: i64, size: i64| {
                    let mut turns = |of: VReg| {
                        let by = self.constant(step);
                        self.once_whole(BinaryOp::Mul, of, by)
                    };
                    if step == 0 {
                        return (start, add_number(self.f, start, size, &mut self.once));
                    }
                    let (before, all) = (turns(count), turns(many));
                    let first = self.once_whole(BinaryOp::Add, start, before);
                    let past = self.once_whole(BinaryOp::Add, first, all);
                    if step < 0 {
                        return (add_number(self.f, past, size, &mut self.once), add_number(self.f, first, size, &mut self.once));
                    }
                    (first, past)
                };
                let ((a, b), (c, d)) = (ends(to, step, size), ends(from, by, long));
                let (one, other) = (self.once_asks(BinaryOp::Le, b, c), self.once_asks(BinaryOp::Le, d, a));
                self.once_whole(BinaryOp::BitOr, one, other)
            };
            all = Some(all.map_or(is, |all| self.once_whole(BinaryOp::BitAnd, all, is)));
        }
        all
    }

    fn once_whole(&mut self, op: BinaryOp, lhs: VReg, rhs: VReg) -> VReg {
        let dst = new_value(self.f, IrTy::I64);
        self.once.push(Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed: true });
        dst
    }

    /// Of numbers without a sign.
    fn once_asks(&mut self, op: BinaryOp, lhs: VReg, rhs: VReg) -> VReg {
        let dst = new_value(self.f, IrTy::I64);
        self.once.push(Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed: false });
        dst
    }

    /// All of what the turns of a row do: what each total gets of it.
    fn group(&mut self, each: &[Share]) -> Option<Vec<VReg>> {
        let mut puts = Vec::new();
        for k in 0..self.turn.writes.len() {
            let (p, x) = self.turn.writes[k];
            let size = self.turn.places[p].size;
            let (val, kind) = match size {
                MemSize::F32 | MemSize::F64 => {
                    let single = size == MemSize::F32;
                    (self.real(x, single)?, if single { Kind::F32 } else { Kind::F64 })
                }
                _ => {
                    let bytes = mem_size_bytes(size) as usize;
                    (self.whole(x, bytes)?, signed_kind(bytes))
                }
            };
            puts.push((p, val, kind));
        }
        let mut shares = Vec::new();
        for (k, s) in each.iter().enumerate() {
            shares.push(match *s {
                Share::Lanes(w) => self.whole(self.turn.totals[k].share, w)?,
                Share::Count { of, .. } => {
                    let bits = self.bits(of)?;
                    let dst = new_value(self.f, IrTy::I64);
                    self.now.push(Instr::Math { dst, op: MathOp::Popcnt, args: [bits; 3], ty: IrTy::I64 });
                    dst
                }
            });
        }
        // All that is read has been, before anything is written.
        for (p, mut val, kind) in puts {
            if self.turn.places[p].down() {
                val = self.math(MathOp::Turned, [val; 3], self.ty(kind));
            }
            let addr = self.address(p);
            self.now.push(Instr::Store { addr, val, size: self.ty(kind).row_size() });
        }
        Some(shares)
    }

    /// A value for each total to be added up in, with nothing in it yet.
    fn nothing_yet(&mut self, each: &[Share], out: &mut Vec<Instr>) -> Vec<VReg> {
        let mut totals = Vec::new();
        for (k, s) in each.iter().enumerate() {
            let (op, ty) = s.put(self.turn.totals[k].op, self.n);
            let none = self.constant(if op == BinaryOp::BitAnd { -1 } else { 0 });
            let mut from = none;
            if ty != IrTy::I64 {
                from = new_value(self.f, ty);
                out.push(Instr::Splat { dst: from, src: none, ty });
            }
            let total = new_value(self.f, ty);
            out.push(Instr::Copy { dst: total, src: from });
            totals.push(total);
        }
        totals
    }

    /// What a turn of the loop of rows does, its count stepped at the end.
    fn rows_turn(&mut self, each: &[Share], totals: &[VReg], count: VReg) -> Option<Vec<Instr>> {
        let shares = self.group(each)?;
        let mut turn = std::mem::take(&mut self.now);
        for (k, share) in shares.into_iter().enumerate() {
            let (op, ty) = each[k].put(self.turn.totals[k].op, self.n);
            let dst = new_value(self.f, ty);
            turn.push(Instr::BinOp { dst, op, lhs: totals[k], rhs: share, ty, signed: true });
            turn.push(Instr::Copy { dst: totals[k], src: dst });
        }
        for k in 0..self.going.len() {
            let Going { kind, row, step, .. } = self.going[k];
            let (ty, dst) = (self.ty(kind), new_value(self.f, self.ty(kind)));
            turn.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: row, rhs: step?, ty, signed: true });
            turn.push(Instr::Copy { dst: row, src: dst });
        }
        let next = new_value(self.f, IrTy::I64);
        turn.push(Instr::AddImm { dst: next, src: count, imm: self.n as i64 });
        turn.push(Instr::Copy { dst: count, src: next });
        Some(turn)
    }

    /// Put what the turns came to, `many` of them, to the variables the totals are of.
    fn put_to_totals(&mut self, each: &[Share], totals: &[VReg], many: Many, ends: &mut Vec<Instr>) {
        for (k, s) in each.iter().enumerate() {
            let t = &self.turn.totals[k];
            let (variable, op, cut) = (t.variable, t.op, t.cut);
            let share = self.together(s, op, totals[k], many, ends);
            let mut dst = new_value(self.f, IrTy::I64);
            ends.push(Instr::BinOp { dst, op, lhs: variable, rhs: share, ty: IrTy::I64, signed: true });
            if let Some((size, signed)) = cut {
                let src = std::mem::replace(&mut dst, new_value(self.f, IrTy::I64));
                ends.push(Instr::Trunc { dst, src, size, signed });
            }
            ends.push(Instr::Copy { dst: variable, src: dst });
        }
    }

    /// The lanes of a total put together: a number.
    fn together(&mut self, s: &Share, op: BinaryOp, total: VReg, turns: Many, out: &mut Vec<Instr>) -> VReg {
        let bytes = match *s {
            Share::Count { each, none, .. } => {
                let v = times(self.f, total, each, out);
                return match turns {
                    Many::Known(turns) => add_number(self.f, v, none.wrapping_mul(turns), out),
                    Many::Value(_) if none == 0 => v,
                    Many::Value(turns) => {
                        let (rhs, dst) = (times(self.f, turns, none, out), new_value(self.f, IrTy::I64));
                        out.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: v, rhs, ty: IrTy::I64, signed: true });
                        dst
                    }
                };
            }
            Share::Lanes(bytes) => bytes,
        };
        let (of, mut n, mut row) = (signed_kind(bytes), self.n, total);
        while n * bytes > 16 {
            let ty = IrTy::Wide { of, n: n as u8 };
            n /= 2;
            let half = IrTy::Wide { of, n: n as u8 };
            let [a, b] = [0, 1].map(|k| {
                let dst = new_value(self.f, half);
                out.push(Instr::Math { dst, op: MathOp::Half(k), args: [row; 3], ty });
                dst
            });
            row = new_value(self.f, half);
            out.push(Instr::BinOp { dst: row, op, lhs: a, rhs: b, ty: half, signed: true });
        }
        let ty = IrTy::Wide { of, n: n as u8 };
        let mut sum: Option<VReg> = None;
        for i in 0..n as u8 {
            let one = new_value(self.f, IrTy::I64);
            out.push(Instr::Math { dst: one, op: MathOp::Item(i), args: [row; 3], ty });
            sum = Some(match sum {
                None => one,
                Some(s) => {
                    let dst = new_value(self.f, IrTy::I64);
                    out.push(Instr::BinOp { dst, op, lhs: s, rhs: one, ty: IrTy::I64, signed: true });
                    dst
                }
            });
        }
        let sum = sum.expect("a row has lanes");
        if bytes == 8 {
            return sum;
        }
        // Of an item only the bits it has in the row are anything.
        let dst = new_value(self.f, IrTy::I64);
        out.push(Instr::Trunc { dst, src: sum, size: of.one().0, signed: true });
        dst
    }

    /// `v`, the same bits, as numbers of another kind as wide or wider.
    fn made_as(&mut self, v: VReg, kind: Kind) -> VReg {
        let ty = self.ty(kind);
        if self.f.vreg_types[v] == ty {
            return v;
        }
        // One number in every lane is that whatever the lanes are said to be of, and is made before.
        if let Some(&Instr::Splat { src, .. }) = self.once.iter().find(|i| matches!(i, Instr::Splat { dst, .. } if *dst == v))
            && matches!((self.f.vreg_types[v], ty), (IrTy::Wide { n, .. }, IrTy::Wide { n: lanes, .. }) if n == lanes)
        {
            let dst = new_value(self.f, ty);
            self.once.push(Instr::Splat { dst, src, ty });
            return dst;
        }
        self.math(MathOp::Extend, [v; 3], ty)
    }

    /// The number that `s` is for every turn, in every lane.
    fn same_in_all(&mut self, s: Sum, kind: Kind) -> VReg {
        let one = self.sum(&s);
        let x = add_node(&mut self.turn.nodes, Node::Sum(s));
        self.had(x, kind).unwrap_or_else(|| self.everywhere(x, one, kind))
    }

    /// What `s`, which goes up with the count, comes to in each turn.
    fn going(&mut self, s: &Sum, kind: Kind) -> VReg {
        let ty = self.ty(kind);
        if let Some(had) = self.going.iter().find(|g| g.kind == kind && g.sum.turn == s.turn) {
            let (row, mut more) = (had.row, s.plus(&had.sum, -1));
            if let At::Turn(k) = self.at {
                more.off = more.off.wrapping_add(s.turn.wrapping_mul(k.wrapping_sub(had.first)));
            }
            if more.constant() == Some(0) {
                return row;
            }
            let (more, dst) = (self.same_in_all(more, kind), new_value(self.f, ty));
            self.now.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: row, rhs: more, ty, signed: true });
            return dst;
        }
        let (start, count) = match self.at {
            At::Turn(k) => (Some(k), None),
            At::Count(count) => (self.start, Some(count)),
        };
        // What the first turn has, and what each has more: in the numbers themselves where all of it is known.
        let mut first = Sum { turn: 0, ..s.clone() };
        match (start, count) {
            (Some(k), _) => first.off = first.off.wrapping_add(s.turn.wrapping_mul(k)),
            (None, count) => first = first.plus(&Sum { terms: vec![(Base::Value(count.expect("it is one of the two")), 1)], ..Sum::default() }, s.turn),
        }
        let known = first.constant();
        let mut words = vec![0u64; (kind.bytes() * self.n).div_ceil(8)];
        for k in 0..self.n {
            let (at, number) = (k * kind.bytes(), s.turn.wrapping_mul(k as i64).wrapping_add(known.unwrap_or(0)) as u64);
            words[at / 8] |= (number & u64::MAX >> (64 - 8 * kind.bytes())) << (8 * (at % 8));
        }
        let mut parts: Vec<VReg> = words.iter().map(|&w| self.constant(w as i64)).collect();
        let mut op = MathOp::Word;
        while op == MathOp::Word || parts.len() > 1 {
            let whole = parts.len() / 2;
            if parts.len() > 1 {
                op = MathOp::Join;
            }
            let ty = IrTy::Wide { of: kind, n: (self.n / whole.max(1)) as u8 };
            parts = parts
                .chunks(2)
                .map(|two| {
                    let dst = new_value(self.f, ty);
                    self.once.push(Instr::Math { dst, op, args: [two[0], two[two.len() - 1], two[0]], ty });
                    dst
                })
                .collect();
            if op == MathOp::Word {
                break;
            }
        }
        let mut row = parts[0];
        if known.is_none() {
            let (all, dst) = (self.same_in_all(first, kind), new_value(self.f, ty));
            self.once.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: row, rhs: all, ty, signed: true });
            row = dst;
        }
        let mut step = None;
        if count.is_some() {
            let dst = new_value(self.f, ty);
            self.begun.push(Instr::Copy { dst, src: row });
            row = dst;
            step = Some(self.same_in_all(Sum::number(s.turn.wrapping_mul(self.n as i64)), kind));
        }
        self.going.push(Going { sum: s.clone(), kind, first: start.unwrap_or(0), row, step });
        row
    }

    /// The sum that `l op r` is, of which only the lowest `bytes` bytes are asked for.
    fn a_sum(&mut self, op: BinaryOp, l: Id, r: Id, signed: bool, bytes: usize) -> Option<Id> {
        let (a, b) = (self.turn.uncut(l, bytes), self.turn.uncut(r, bytes));
        if (a, b) == (l, r) || [a, b].iter().any(|&x| !matches!(self.turn.nodes[x], Node::Sum(_))) {
            return None;
        }
        let of = whole_op(&mut self.turn.nodes, op, a, b, signed);
        matches!(self.turn.nodes[of], Node::Sum(_)).then_some(of)
    }

    /// The low eight bytes of each product of `l` and `r`: there is an instruction for the halves of them.
    fn product(&mut self, l: Id, r: Id) -> Option<VReg> {
        let ty = self.ty(Kind::I64);
        let (a, b) = (self.whole(l, 8)?, self.whole(r, 8)?);
        let (x, y) = (self.turn.range(l), self.turn.range(r));
        for signed in [false, true] {
            let half = if signed { Kind::I32 } else { Kind::U32 };
            if holds(half, x) && holds(half, y) {
                return Some(self.math(MathOp::LowHalves(signed), [a, b, a], ty));
            }
        }
        // One that has a sign and 32 bits by one that is any number: the low half of that taken with a sign, and
        // what is above it one more where the low half was taken as less than nothing.
        for (one, any, x, y) in [(a, b, x, r), (b, a, y, l)] {
            if !holds(Kind::I32, x) {
                continue;
            }
            let round = 1i64 << 31;
            let above = match self.turn.nodes[y].clone() {
                Node::Sum(s) if s.turn == 0 => {
                    let (from, shifted, dst) = (self.sum(&s.plus(&Sum::number(round), 1)), new_value(self.f, IrTy::I64), new_value(self.f, ty));
                    self.once.push(Instr::ShrImm { dst: shifted, src: from, shift: 32, signed: false });
                    self.once.push(Instr::Splat { dst, src: shifted, ty });
                    dst
                }
                _ => {
                    let round = self.same_in_all(Sum::number(round), Kind::I64);
                    let up = self.row_of(BinaryOp::Add, any, round, ty);
                    self.math(MathOp::DownBy(32), [up; 3], self.ty(Kind::U64))
                }
            };
            let low = self.math(MathOp::LowHalves(true), [one, any, one], ty);
            let above = self.math(MathOp::LowHalves(false), [one, above, one], ty);
            let above = self.math(MathOp::UpBy(32), [above; 3], ty);
            return Some(self.row_of(BinaryOp::Add, low, above, ty));
        }
        // The high half of each by the low half of the other lies in the product's high half; two high halves
        // lie past it.
        let mut above: Option<VReg> = None;
        for (x, high, low) in [(l, a, b), (r, b, a)] {
            if holds(Kind::U32, self.turn.range(x)) {
                continue;
            }
            let high = match self.turn.nodes[x].clone() {
                Node::Sum(s) if s.turn == 0 => {
                    let (one, shifted) = (self.sum(&s), new_value(self.f, IrTy::I64));
                    self.once.push(Instr::ShrImm { dst: shifted, src: one, shift: 32, signed: false });
                    let dst = new_value(self.f, ty);
                    self.once.push(Instr::Splat { dst, src: shifted, ty });
                    dst
                }
                _ => self.math(MathOp::DownBy(32), [high; 3], self.ty(Kind::U64)),
            };
            let part = self.math(MathOp::LowHalves(false), [high, low, high], ty);
            above = Some(match above {
                None => part,
                Some(other) => self.row_of(BinaryOp::Add, other, part, ty),
            });
            // A number by itself.
            if l == r {
                above = above.map(|v| self.math(MathOp::UpBy(1), [v; 3], ty));
                break;
            }
        }
        let low = self.math(MathOp::LowHalves(false), [a, b, a], ty);
        let Some(above) = above else { return Some(low) };
        let above = self.math(MathOp::UpBy(32), [above; 3], ty);
        Some(self.row_of(BinaryOp::Add, low, above, ty))
    }

    fn row_of(&mut self, op: BinaryOp, lhs: VReg, rhs: VReg, ty: IrTy) -> VReg {
        let dst = new_value(self.f, ty);
        self.now.push(Instr::BinOp { dst, op, lhs, rhs, ty, signed: true });
        dst
    }

    /// The number `src`, worked out before, in every lane.
    fn everywhere(&mut self, x: Id, src: VReg, kind: Kind) -> VReg {
        let ty = self.ty(kind);
        let dst = new_value(self.f, ty);
        self.once.push(Instr::Splat { dst, src, ty });
        self.held.push(((x, kind), dst));
        dst
    }

    fn had(&self, x: Id, kind: Kind) -> Option<VReg> {
        self.made.iter().chain(&self.held).find(|m| m.0 == (x, kind)).map(|m| m.1)
    }

    /// The row place `p` had when its turns began, or the number every turn reads there in every lane.
    fn loaded(&mut self, x: Id, p: usize, kind: Kind) -> VReg {
        let (size, ty) = (self.turn.places[p].size, self.ty(kind));
        if self.turn.places[p].at.turn == 0 {
            let addr = self.sum(&self.turn.places[p].at.clone());
            let one = new_value(self.f, kind.one().1);
            self.once.push(Instr::Load { dst: one, addr, size, signed: kind.is_signed() });
            return self.everywhere(x, one, kind);
        }
        let addr = self.address(p);
        let dst = new_value(self.f, ty);
        self.now.push(Instr::Load { dst, addr, size: ty.row_size(), signed: false });
        if self.turn.places[p].down() {
            return self.math(MathOp::Turned, [dst; 3], ty);
        }
        dst
    }

    /// The lowest `bytes` bytes of the whole number `x`, a row of numbers with a sign.
    fn whole(&mut self, x: Id, bytes: usize) -> Option<VReg> {
        let kind = signed_kind(bytes);
        if !self.fits(bytes) {
            return None;
        }
        if let Some(v) = self.had(x, kind) {
            return Some(v);
        }
        let row = self.ty(kind);
        let same = self.turn.uncut(x, bytes);
        if same != x {
            return self.whole(same, bytes);
        }
        let v = match self.turn.nodes[x].clone() {
            Node::Sum(s) if s.turn == 0 => {
                let one = self.sum(&s);
                return Some(self.everywhere(x, one, kind));
            }
            Node::Sum(s) => self.going(&s, kind),
            Node::Loaded { place, signed } => {
                let size = mem_size_bytes(self.turn.places[place].size) as usize;
                if size > bytes {
                    return None;
                }
                let held = if signed { signed_kind(size) } else { unsigned_kind(size) };
                let v = self.loaded(x, place, if size == bytes { kind } else { held });
                if size == bytes { v } else { self.math(MathOp::Extend, [v; 3], row) }
            }
            Node::Bin { op, .. } if compares(op) => {
                let [is, is_not] = [1, 0].map(|n| add_node(&mut self.turn.nodes, Node::Sum(Sum::number(n))));
                let (yes, no) = (self.whole(is, bytes)?, self.whole(is_not, bytes)?);
                self.choose(x, yes, no, bytes, row)?
            }
            Node::Bin { op: op @ (BinaryOp::Shl | BinaryOp::Shr), l, r, signed, .. } => {
                let Node::Sum(by) = self.turn.nodes[r].clone() else { return None };
                if by.turn != 0 || bytes < 2 {
                    return None;
                }
                let by = self.sum(&by);
                let low = self.constant(63);
                let amount = self.whole_number(BinaryOp::BitAnd, by, low);
                if op == BinaryOp::Shl {
                    let v = self.whole(l, bytes)?;
                    self.math(MathOp::Up, [v, amount, v], row)
                } else {
                    let (v, kind) = self.moved_down(l, bytes, signed)?;
                    self.math(MathOp::Down, [v, amount, v], self.ty(kind))
                }
            }
            // Of sums cut to these lanes it is one too: `i as i32 * 3`.
            Node::Bin { op: op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul), l, r, signed, .. } if self.a_sum(op, l, r, signed, bytes).is_some() => {
                let sum = self.a_sum(op, l, r, signed, bytes)?;
                return self.whole(sum, bytes);
            }
            Node::Bin { op: BinaryOp::Mul, l, r, .. } if bytes == 8 => self.product(l, r)?,
            Node::Bin { op, l, r, .. } => {
                match op {
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor => {}
                    BinaryOp::Mul => {}
                    _ => return None,
                }
                let (lhs, rhs) = (self.whole(l, bytes)?, self.whole(r, bytes)?);
                let dst = new_value(self.f, row);
                self.now.push(Instr::BinOp { dst, op, lhs, rhs, ty: row, signed: true });
                dst
            }
            Node::Shift { up: true, x, by, .. } if bytes >= 2 => {
                let v = self.whole(x, bytes)?;
                self.math(MathOp::UpBy(by), [v; 3], row)
            }
            Node::Shift { up: false, x, by, signed } if bytes >= 2 => {
                let (v, kind) = self.moved_down(x, bytes, signed)?;
                self.math(MathOp::DownBy(by), [v; 3], self.ty(kind))
            }
            Node::Un { op: UnaryOp::Neg, x, .. } => {
                let v = self.whole(x, bytes)?;
                self.math(MathOp::Negate, [v; 3], row)
            }
            Node::Un { op: UnaryOp::BitNot, x, .. } => {
                let v = self.whole(x, bytes)?;
                self.math(MathOp::Flip, [v; 3], row)
            }
            Node::Cut { x: of, size, signed } => {
                let size = mem_size_bytes(size) as usize;
                let held = if signed { signed_kind(size) } else { unsigned_kind(size) };
                let v = self.whole(of, size)?;
                let v = self.made_as(v, held);
                self.math(MathOp::Extend, [v; 3], row)
            }
            Node::ToWhole { x, size: MemSize::B4, signed: true } if bytes >= 4 => {
                let v = self.real(x, true)?;
                let v = self.math(MathOp::Whole, [v; 3], self.ty(Kind::I32));
                self.made_as(v, kind)
            }
            Node::Choice { cond, yes, no } => {
                if let Some(v) = self.least_or_greatest(cond, yes, no, bytes) {
                    v
                } else {
                    let (yes, no) = (self.whole(yes, bytes)?, self.whole(no, bytes)?);
                    self.choose(cond, yes, no, bytes, row)?
                }
            }
            _ => return None,
        };
        let v = self.made_as(v, kind);
        self.made.push(((x, kind), v));
        Some(v)
    }

    /// `x` in lanes that hold it whole, to be moved down, and of what kind they are.
    fn moved_down(&mut self, x: Id, bytes: usize, signed: bool) -> Option<(VReg, Kind)> {
        let r = self.turn.range(x);
        let kind = if holds(unsigned_kind(bytes), r) || !signed && bytes == 8 {
            unsigned_kind(bytes)
        } else if signed && bytes < 8 && holds(signed_kind(bytes), r) {
            signed_kind(bytes)
        } else {
            return None;
        };
        let v = self.whole(x, bytes)?;
        Some((self.made_as(v, kind), kind))
    }

    /// `x` as numbers of `kind`, which hold it whole.
    fn exact(&mut self, x: Id, kind: Kind) -> Option<VReg> {
        if let Some(v) = self.had(x, kind) {
            return Some(v);
        }
        let v = match self.turn.nodes[x] {
            // Read as what it is.
            Node::Loaded { place, .. } if self.fits(kind.bytes()) && mem_size_bytes(self.turn.places[place].size) as usize == kind.bytes() => self.loaded(x, place, kind),
            _ => {
                let v = self.whole(x, kind.bytes())?;
                self.made_as(v, kind)
            }
        };
        self.made.push(((x, kind), v));
        Some(v)
    }

    /// `if a < b { a } else { b }` of whole numbers, which there is one instruction for.
    fn least_or_greatest(&mut self, cond: Id, yes: Id, no: Id, bytes: usize) -> Option<VReg> {
        let Node::Bin { op, l, r, ty: IrTy::I64, signed } = self.turn.nodes[cond] else { return None };
        let below = matches!(op, BinaryOp::Lt | BinaryOp::Le);
        if !below && !matches!(op, BinaryOp::Gt | BinaryOp::Ge) || bytes == 8 {
            return None;
        }
        let [a, b, c, d] = [yes, no, l, r].map(|x| self.turn.uncut(x, bytes));
        let least = match (a, b) {
            _ if (a, b) == (c, d) => below,
            _ if (a, b) == (d, c) => !below,
            _ => return None,
        };
        let kind = self.kind_for(l, r, op, signed, bytes)?;
        let (a, b) = (self.exact(l, kind)?, self.exact(r, kind)?);
        Some(self.math(if least { MathOp::Min } else { MathOp::Max }, [a, b, a], self.ty(kind)))
    }

    /// Lanes `bytes` wide in which `l` and `r` are compared as they are whole.
    fn kind_for(&self, l: Id, r: Id, op: BinaryOp, signed: bool, bytes: usize) -> Option<Kind> {
        let (a, b) = (self.turn.range(l), self.turn.range(r));
        let signless = matches!(op, BinaryOp::Eq | BinaryOp::Ne) || a.0 >= 0 && b.0 >= 0;
        if (signed || signless)
            && let Some(kind) = [signed_kind(bytes), unsigned_kind(bytes)].into_iter().find(|&k| holds(k, a) && holds(k, b))
        {
            return Some(kind);
        }
        (!signed && bytes == 8).then_some(Kind::U64)
    }

    /// The two sides of a comparison, in lanes of `bytes` where that is given.
    fn sides(&mut self, cond: Id, bytes: Option<usize>) -> Option<(BinaryOp, VReg, VReg, Kind)> {
        let Node::Bin { op, l, r, ty, signed } = self.turn.nodes[cond] else { return None };
        if !compares(op) {
            return None;
        }
        if let Some(single) = single(ty) {
            let kind = if single { Kind::F32 } else { Kind::F64 };
            if bytes.is_some_and(|b| b != kind.bytes()) {
                return None;
            }
            return Some((op, self.real(l, single)?, self.real(r, single)?, kind));
        }
        let widths: &[usize] = match bytes {
            Some(1) => &[1],
            Some(2) => &[2],
            Some(4) => &[4],
            Some(_) => &[8],
            None => &[1, 2, 4, 8],
        };
        widths.iter().find_map(|&w| {
            let kind = self.kind_for(l, r, op, signed, w).filter(|_| self.fits(w))?;
            Some((op, self.exact(l, kind)?, self.exact(r, kind)?, kind))
        })
    }

    /// `x` asked whether it is not 0, as a comparison.
    fn asked(&mut self, x: Id) -> Id {
        let none = add_node(&mut self.turn.nodes, Node::Sum(Sum::number(0)));
        add_node(&mut self.turn.nodes, Node::Bin { op: BinaryOp::Ne, l: x, r: none, ty: IrTy::I64, signed: true })
    }

    /// Lane by lane `yes` where `cond` holds and `no` where not, in lanes `bytes` wide.
    fn choose(&mut self, cond: Id, yes: VReg, no: VReg, bytes: usize, row: IrTy) -> Option<VReg> {
        if yes == no {
            return Some(yes);
        }
        match self.turn.nodes[cond].clone() {
            Node::Sum(s) if s.constant().is_some() => Some(if s.constant() == Some(0) { no } else { yes }),
            Node::Bin { op, .. } if compares(op) => {
                let (op, l, r, _) = self.sides(cond, Some(bytes))?;
                let dst = new_value(self.f, row);
                self.now.push(Instr::WideSelect { dst, op, args: [l, r, yes, no], ty: row });
                Some(dst)
            }
            Node::Bin { op: BinaryOp::BitAnd, l, r, .. } if self.turn.is_answer(cond) => {
                let both = self.choose(r, yes, no, bytes, row)?;
                self.choose(l, both, no, bytes, row)
            }
            Node::Bin { op: BinaryOp::BitOr, l, r, .. } if self.turn.is_answer(cond) => {
                let other = self.choose(r, yes, no, bytes, row)?;
                self.choose(l, yes, other, bytes, row)
            }
            Node::Un { op: UnaryOp::Not, x, .. } => self.choose(x, no, yes, bytes, row),
            Node::Choice { cond, yes: a, no: b } => {
                let (a, b) = (self.choose(a, yes, no, bytes, row)?, self.choose(b, yes, no, bytes, row)?);
                self.choose(cond, a, b, bytes, row)
            }
            Node::Sum(_) | Node::Carried(_) => None,
            _ => {
                let cond = self.asked(cond);
                self.choose(cond, yes, no, bytes, row)
            }
        }
    }

    /// The answers of `x`, a bit for each lane.
    fn bits(&mut self, x: Id) -> Option<VReg> {
        let all = (1i64 << self.n) - 1;
        Some(match self.turn.nodes[x].clone() {
            Node::Sum(s) => {
                let is = s.constant()? != 0;
                self.constant(if is { all } else { 0 })
            }
            Node::Bin { op, .. } if compares(op) => {
                let (op, lhs, rhs, kind) = self.sides(x, None)?;
                let dst = new_value(self.f, IrTy::I64);
                self.now.push(Instr::WideMask { dst, op, lhs, rhs, ty: self.ty(kind) });
                if kind.bytes() * self.n >= 16 {
                    return Some(dst);
                }
                // The rest of the register is anything.
                let all = self.constant(all);
                self.whole_number(BinaryOp::BitAnd, dst, all)
            }
            Node::Bin { op: op @ (BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor), l, r, .. } if self.turn.is_answer(x) => {
                let (l, r) = (self.bits(l)?, self.bits(r)?);
                self.whole_number(op, l, r)
            }
            Node::Un { op: UnaryOp::Not, x, .. } => {
                let (v, all) = (self.bits(x)?, self.constant(all));
                self.whole_number(BinaryOp::BitXor, v, all)
            }
            Node::Choice { cond, yes, no } if self.turn.is_answer(x) => {
                let number = |t: &Turn, n: Id| if let Node::Sum(s) = &t.nodes[n] { s.constant() } else { None };
                let (known_yes, known_no) = (number(self.turn, yes), number(self.turn, no));
                let c = self.bits(cond)?;
                let not = |r: &mut Self| {
                    let all = r.constant(all);
                    r.whole_number(BinaryOp::BitXor, c, all)
                };
                match (known_yes, known_no) {
                    (_, Some(0)) => {
                        let yes = self.bits(yes)?;
                        self.whole_number(BinaryOp::BitAnd, c, yes)
                    }
                    (Some(1), _) => {
                        let no = self.bits(no)?;
                        self.whole_number(BinaryOp::BitOr, c, no)
                    }
                    (Some(0), _) => {
                        let (not, no) = (not(self), self.bits(no)?);
                        self.whole_number(BinaryOp::BitAnd, not, no)
                    }
                    _ => {
                        let (not, yes, no) = (not(self), self.bits(yes)?, self.bits(no)?);
                        let (a, b) = (self.whole_number(BinaryOp::BitAnd, c, yes), self.whole_number(BinaryOp::BitAnd, not, no));
                        self.whole_number(BinaryOp::BitOr, a, b)
                    }
                }
            }
            Node::Carried(_) => return None,
            _ => {
                let x = self.asked(x);
                return self.bits(x);
            }
        })
    }

    /// The float `x`, a row of them.
    fn real(&mut self, x: Id, single: bool) -> Option<VReg> {
        let kind = if single { Kind::F32 } else { Kind::F64 };
        if !self.fits(kind.bytes()) {
            return None;
        }
        if let Some(v) = self.had(x, kind) {
            return Some(v);
        }
        let row = self.ty(kind);
        let v = match self.turn.nodes[x].clone() {
            Node::Real { bits, single: s } if s == single => {
                let one = new_value(self.f, kind.one().1);
                self.once.push(Instr::ConstFloat { dst: one, val: f64::from_bits(bits) });
                return Some(self.everywhere(x, one, kind));
            }
            Node::Held { value, single: s } if s == single => return Some(self.everywhere(x, value, kind)),
            Node::Loaded { place, .. } if self.turn.places[place].size == kind.one().0 => self.loaded(x, place, kind),
            Node::Bin { op: op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div), l, r, ty, .. } if ty == kind.one().1 => {
                let (lhs, rhs) = (self.real(l, single)?, self.real(r, single)?);
                let dst = new_value(self.f, row);
                self.now.push(Instr::BinOp { dst, op, lhs, rhs, ty: row, signed: true });
                dst
            }
            Node::Un { op: UnaryOp::Neg, x, .. } => {
                let v = self.real(x, single)?;
                self.math(MathOp::Negate, [v; 3], row)
            }
            Node::Math { op, args, ty } if ty == kind.one().1 => {
                if !matches!(op, MathOp::Sqrt | MathOp::Abs | MathOp::CopySign | MathOp::Floor | MathOp::Ceil | MathOp::Trunc | MathOp::Even | MathOp::Fma | MathOp::Min | MathOp::Max) {
                    return None;
                }
                let args = [self.real(args[0], single)?, self.real(args[1], single)?, self.real(args[2], single)?];
                self.math(op, args, row)
            }
            Node::ToFloat { x, signed, single: s } if s == single => {
                let r = self.turn.range(x);
                if !signed && r.0 < 0 {
                    return None;
                }
                let kinds = [Kind::U8, Kind::I8, Kind::U16, Kind::I16, Kind::I32];
                let (v, kind) = kinds.into_iter().find_map(|k| holds(k, r).then(|| self.exact(x, k)).flatten().map(|v| (v, k)))?;
                self.math(MathOp::Spread(kind.one().0, kind.is_signed()), [v; 3], row)
            }
            Node::Widened(x) if !single => {
                let v = self.real(x, true)?;
                self.math(MathOp::Widen, [v; 3], row)
            }
            Node::Choice { cond, yes, no } => {
                let (yes, no) = (self.real(yes, single)?, self.real(no, single)?);
                self.choose(cond, yes, no, kind.bytes(), row)?
            }
            _ => return None,
        };
        self.made.push(((x, kind), v));
        Some(v)
    }
}
