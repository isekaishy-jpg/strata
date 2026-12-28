//! Loops worked as rows: `loop k in 0..8 { b.x[k] += b.v[k] * dt }` does what `b.x += b.v * dt` does, and
//! becomes the operations on rows (`IrTy::Wide`) that is lowered to.
//!
//! One turn is worked out as an expression first (`Turn`): of the count, of what no turn changes, and of
//! what memory held when the turn began. An `if` is a choice between two such expressions, whatever its
//! blocks. The turns may then be done side by side where none needs what another gave, but for a total of
//! whole numbers, which may be added in any order (SPEC.md), and where no place written is another that is
//! read or written (`Turn::beside`); of two that may be one, that is asked before the loop. Each lane does what
//! its turn did, to the bit: a sum of floats is left alone, and so is what the processor has no
//! instruction for. The least and the greatest of floats may be taken in any order but where one is no number,
//! or a comparison would take either of two zeros: the loop is then done again a turn at a time, which it can be, as
//! it writes nothing.
//!
//! What is read or written on one way through a turn alone keeps the condition for it, and is read or written by an
//! instruction that touches no other lane (`Instr::LoadWhere`, `StoreWhere`). There is one for four and eight bytes, so
//! narrower items under an `if` go a turn at a time: written back as it was, a neighbour could undo what another
//! thread wrote. Memory nobody has touched makes the processor stop at such an instruction even where no lane is
//! wanted, so that a row that wants none goes to a place in the frame (`Rows::address_where`).
//!
//! `xs[2 * i]` and `xs[2 * i + 1]` are lanes of one row of wider numbers, or of two rows shuffled together. What is
//! kept within limits, halved after a sum, or cut from a product is matched as it is made narrow, where
//! small numbers have an instruction for it.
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
    ToWhole { x: Id, size: MemSize, signed: bool, single: bool },
    /// An `f32` as an `f64`, and the other way.
    Widened(Id),
    Narrowed(Id),
    /// Of the numbers side by side at `place` the first of each two, or the second, as `Rows::of_pair` has them on the way.
    Side { place: usize, second: bool },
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
    /// When a turn reads it, a yes or no: nothing where none does.
    when: Option<Id>,
    /// It is read in the lanes alone whose turns read it: in the others it may not be there.
    masked: bool,
    /// One of two numbers side by side that a turn's step is as long as: the place of the first, and whether it is
    /// the second. Or one of a few, which are read and written as one number: another place then (`Turn::grouped`).
    pair: Option<(usize, bool)>,
    gone: bool,
}

/// What a write of some lanes alone costs, in instructions: one to Intel's processors, and to AMD's before
/// their fifth Zen some twelve cycles.
const SOME_LANES: usize = 12;

impl Place {
    /// There is an instruction that reads or writes some lanes of a row there alone.
    fn lane_by_lane(&self) -> bool {
        self.at.turn == mem_size_bytes(self.size) && self.at.turn >= 4
    }

    /// Where the bytes that `turns` turns from `start` on touch begin, past `at.terms`, and how many lie from
    /// there to their end. An address goes round at 64 bits, and so does where they begin.
    fn span(&self, start: i64, turns: i64) -> (i64, i128) {
        let lowest = if self.down() { start.wrapping_add(turns).wrapping_sub(1) } else { start };
        let long = self.at.turn.unsigned_abs() as i128 * (turns as i128 - 1) + self.long() as i128;
        (self.at.off.wrapping_add(self.at.turn.wrapping_mul(lowest)), long)
    }

    /// How many bytes a turn has there: of two side by side both.
    fn long(&self) -> i64 {
        if self.pair.is_some() { self.at.turn } else { mem_size_bytes(self.size) }
    }

    /// There is something else between its items.
    fn apart(&self) -> bool {
        self.at.turn.abs() > mem_size_bytes(self.size)
    }

    /// The turns go down through its items.
    fn down(&self) -> bool {
        self.at.turn < 0
    }
}

/// What a way through a turn comes to.
#[derive(Clone)]
struct State {
    /// Whether a turn comes this way at all.
    on: Id,
    values: HashMap<VReg, Id>,
    /// What each place written holds, and whether it is written whichever way is gone.
    written: Vec<(usize, Id, bool)>,
    touched: Vec<usize>,
    read: Vec<usize>,
}

/// What puts the turns' shares of a variable together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    Op(BinaryOp),
    /// The least of whole numbers or the greatest, taken with a sign or without.
    End { least: bool, signed: bool },
    /// Of floats, by `math.min` and `math.max`; or by a comparison that `x op variable` is.
    Real { least: bool, single: bool },
    Asked { op: BinaryOp, single: bool },
}

/// How the turns' shares of a variable are put together.
struct Total {
    variable: VReg,
    by: By,
    share: Id,
    /// The type it is cut to at each turn.
    cut: Option<(MemSize, bool)>,
}

struct Turn {
    nodes: Vec<Node>,
    places: Vec<Place>,
    /// What is written where, and by which turns, where not by all.
    writes: Vec<(usize, Id, Option<Id>)>,
    totals: Vec<Total>,
    /// What a turn does, in instructions.
    work: usize,
    /// A row reads past what its last turn has: some turn has to be left after it.
    short: bool,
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
    /// What `range` has found, by node.
    ranges: std::cell::RefCell<Vec<Option<(i128, i128)>>>,
    /// And `is_answer`.
    answers: std::cell::RefCell<HashMap<Id, bool>>,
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
    if let Node::Sum(s) = &nodes[cond]
        && let Some(is) = s.constant()
    {
        return if is != 0 { yes } else { no };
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

    /// Whether `x` is what it was where `v` was made of it, before the loop: nothing writes it on any way from there
    /// to the end of the loop.
    fn same_since(&self, x: VReg, v: VReg) -> bool {
        let writes = self.shape.written(x);
        let &[(_, from, at)] = self.shape.written(v) else { return false };
        if self.own.contains(&x) || writes.iter().any(|w| w.1 == from && w.2 > at) {
            return false;
        }
        let mut ways = vec![self.header];
        let mut next = 0;
        while let Some(&b) = ways.get(next) {
            next += 1;
            if b == from {
                continue;
            }
            if writes.iter().any(|w| w.1 == b) {
                return false;
            }
            for p in &self.shape.preds[b] {
                if !self.inside.contains(p) && !ways.contains(p) {
                    ways.push(*p);
                }
            }
        }
        true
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
                self.limits.insert(v, held(size, signed));
                // One that is written again may be another by the time the loop reads it (BUG 902).
                if !self.same_since(src, v) {
                    return itself(v);
                }
                let first = self.cuts.iter().find(|c| c.0 == cut).map(|c| c.1);
                if first.is_none() {
                    self.cuts.push((cut, v));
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

    /// Turns that come by `s` read place `p`, which no turn did before on this way.
    fn read(&mut self, s: &mut State, p: usize) {
        if s.read.contains(&p) {
            return;
        }
        s.read.push(p);
        let [yes, no] = [1, 0].map(|n| self.add(Node::Sum(Sum::number(n))));
        let before = self.places[p].when.unwrap_or(no);
        self.places[p].when = Some(choice(&mut self.nodes, before, yes, s.on));
    }

    fn place(&mut self, s: &mut State, at: Id, size: MemSize) -> Option<usize> {
        let Node::Sum(at) = &self.nodes[at] else { return None };
        let long = mem_size_bytes(size);
        if matches!(size, MemSize::Row { .. }) || at.turn != 0 && at.turn.abs() != long && !matches!(at.turn, 2 | 4 | 8 | 16 if at.turn > long) || at.terms.is_empty() {
            return None;
        }
        let k = self.places.iter().position(|p| p.at == *at && p.size == size).unwrap_or_else(|| {
            self.places.push(Place { at: at.clone(), size, always: false, read_late: false, when: None, masked: false, pair: None, gone: false });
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
                let [is, is_not] = [1, 0].map(|n| self.add(Node::Sum(Sum::number(n))));
                let on = [choice(&mut self.nodes, cond, s.on, is_not), {
                    let not = choice(&mut self.nodes, cond, is_not, is);
                    choice(&mut self.nodes, not, s.on, is_not)
                }];
                let mut ways = [then_bb, else_bb].into_iter().zip(on).map(|(t, on)| {
                    let s = State { on, ..s.clone() };
                    if t == self.header { Some(s) } else if self.inside.contains(&t) { self.walk(t, s, on_way) } else { None }
                });
                let (yes, no) = (ways.next()??, ways.next()??);
                drop(ways);
                on_way.pop();
                Some(self.either(cond, s.on, yes, no))
            }
            _ => None,
        }
    }

    /// Two ways that meet again.
    fn either(&mut self, cond: Id, on: Id, yes: State, no: State) -> State {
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
        let both = |yes: Vec<usize>, no: &[usize]| yes.into_iter().filter(|p| no.contains(p)).collect();
        State { on, values, written, touched: both(yes.touched, &no.touched), read: both(yes.read, &no.read) }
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

    /// What `x` puts in place of `old`, and when it is something else.
    fn where_new(&mut self, x: Id, old: Id) -> Option<(Id, Id)> {
        fn go(r: &mut Reader, x: Id, old: Id, had: &mut HashMap<Id, (Option<Id>, Id)>) -> (Option<Id>, Id) {
            if let Some(&had) = had.get(&x) {
                return had;
            }
            let [is, is_not] = [1, 0].map(|n| r.add(Node::Sum(Sum::number(n))));
            let out = match r.nodes[x] {
                _ if x == old => (None, is_not),
                Node::Choice { cond, yes, no } => {
                    let ((a, when), (b, or)) = (go(r, yes, old, had), go(r, no, old, had));
                    let new = match (a, b) {
                        (Some(a), Some(b)) => Some(choice(&mut r.nodes, cond, a, b)),
                        (a, b) => a.or(b),
                    };
                    (new, choice(&mut r.nodes, cond, when, or))
                }
                _ => (Some(x), is),
            };
            had.insert(x, out);
            out
        }
        let (new, when) = go(self, x, old, &mut HashMap::default());
        new.map(|new| (new, when))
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
            Instr::FloatToInt { dst, src, size, signed } => {
                let x = self.value(s, src);
                (dst, self.add(Node::ToWhole { x, size, signed, single: self.f.vreg_types[src] == IrTy::F32 }))
            }
            Instr::FloatCast { dst, src, to_f32: true } => {
                let x = self.value(s, src);
                (dst, self.add(Node::Narrowed(x)))
            }
            Instr::FloatCast { dst, src, to_f32: false } => {
                let x = self.value(s, src);
                (dst, self.add(Node::Widened(x)))
            }
            Instr::Load { dst, addr, size, signed } => {
                let at = self.value(s, addr);
                let place = self.place(s, at, size)?;
                let float = matches!(size, MemSize::F32 | MemSize::F64);
                let had = s.written.iter().find(|w| w.0 == place).copied();
                // (What only some turns have written is read by the others.)
                if had.is_none_or(|w| !w.2) {
                    self.places[place].read_late |= !s.written.is_empty();
                    self.read(s, place);
                }
                match had {
                    // What this turn put there itself, as wide as the place.
                    Some((_, x, _)) if float || size == MemSize::B8 => (dst, x),
                    Some((_, x, _)) => (dst, self.add(Node::Cut { x, size, signed })),
                    None => (dst, self.add(Node::Loaded { place, signed: signed && !float })),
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
/// place in one. And which values are an address in which slot, wherever they were written.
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
                Instr::Load { .. } | Instr::WideLoad { .. } | Instr::LoadWhere { .. } | Instr::MemZero { .. } => continue,
                Instr::MemCopy { over: false, .. } => continue,
                Instr::Store { addr, val, .. } | Instr::WideStore { addr, val, .. } | Instr::StoreWhere { addr, val, .. } => {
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
                if !matches!(*i, Instr::Store { addr, .. } | Instr::WideStore { addr, .. } | Instr::StoreWhere { addr, .. } if addr == u)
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
    // One written at several places may lead to another slot from each, or have been given to the function.
    let mut sure = of.clone();
    f.params.iter().for_each(|p| _ = sure.remove(&p.0));
    loop {
        let known = sure.len();
        for i in f.blocks.iter().flat_map(|b| &b.instrs) {
            let Some(dst) = instr_def_any(i).filter(|d| sure.contains_key(d)) else { continue };
            let slot = match *i {
                Instr::SlotAddr { slot, .. } => Some(slot),
                Instr::AddImm { src, .. } | Instr::Copy { src, .. } => sure.get(&src).copied(),
                Instr::BinOp { lhs, rhs, .. } => of.get_key_value(&lhs).or(of.get_key_value(&rhs)).and_then(|x| sure.get(x.0)).copied(),
                _ => None,
            };
            if slot != sure.get(&dst).copied() {
                sure.remove(&dst);
            }
        }
        if sure.len() == known {
            break;
        }
    }
    (private, sure)
}

impl Turn {
    fn of(f: &IrFn, l: &Loop, shape: &Shape) -> Option<Turn> {
        let within = || l.blocks.iter().flat_map(|&b| &f.blocks[b].instrs);
        let own: HashSet<VReg> = within().filter_map(instr_def_any).collect();
        let mut r = Reader { f, shape, count: l.count, header: l.header, inside: l.blocks.iter().copied().collect(), own, nodes: Vec::new(), places: Vec::new(), limits: HashMap::default(), cuts: Vec::new(), walked: 0 };
        let first = r.add(Node::Sum(Sum { turn: 1, ..Sum::default() }));
        let on = r.add(Node::Sum(Sum::number(1)));
        let begins = State { on, values: HashMap::from_iter([(r.count, first)]), written: Vec::new(), touched: Vec::new(), read: Vec::new() };
        let ends = r.walk(l.body, begins, &mut Vec::new())?;
        if r.nodes[*ends.values.get(&l.count)?] != Node::Sum(Sum { turn: 1, off: 1, ..Sum::default() }) {
            return None;
        }
        for &p in &ends.touched {
            r.places[p].always = true;
        }
        let (private, slot_of) = shape.slots.get_or_init(|| private_slots(f));
        // Only sometimes written: the old value written again has to be nobody's to see, or nothing is.
        let mut writes: Vec<(usize, Id, Option<Id>)> = Vec::new();
        for &(p, x, always) in &ends.written {
            let own = matches!(r.places[p].at.object(), Some(Base::Slot(s)) if private.contains(&s));
            if always || own {
                writes.push((p, x, None));
                continue;
            }
            if !r.places[p].lane_by_lane() {
                return None;
            }
            let old = r.add(Node::Loaded { place: p, signed: false });
            let (new, when) = r.where_new(x, old)?;
            writes.push((p, new, Some(when)));
        }
        // Only sometimes read: the memory may not be there the other times.
        let in_frame = |p: &Place| match (&p.at.terms[..], l.start.zip(l.turns)) {
            (&[(Base::Slot(s), 1)], Some((start, turns))) => {
                let (from, long) = p.span(start, turns);
                from >= 0 && from as i128 + long <= f.slots.iter().find(|x| x.id == s).map_or(0, |x| x.size as i128)
            }
            _ => false,
        };
        for p in 0..r.places.len() {
            if r.places[p].always || in_frame(&r.places[p]) && !r.places[p].apart() {
                continue;
            }
            // (One that is only written is in lanes that say so, or is the frame's.)
            if r.places[p].when.is_some() {
                if !r.places[p].lane_by_lane() {
                    return None;
                }
                r.places[p].masked = true;
                // Its old value is 0 in the lanes that are not read, and not to be written again there.
                for w in writes.iter_mut().filter(|w| w.0 == p && w.2.is_none()) {
                    let old = r.add(Node::Loaded { place: p, signed: false });
                    let (new, when) = r.where_new(w.1, old)?;
                    (w.1, w.2) = (new, Some(when));
                }
            } else if writes.iter().any(|w| w.0 == p && w.2.is_none()) {
                return None;
            }
        }
        // What is read somewhere else than in the loop.
        let mut here: HashMap<VReg, usize> = HashMap::default();
        for b in l.blocks.iter().chain([&l.header]).map(|&b| &f.blocks[b]) {
            b.instrs.iter().for_each(|i| for_each_use(i, |u| *here.entry(u).or_default() += 1));
            for_each_term_use(&b.term, |u| *here.entry(u).or_default() += 1);
        }
        let after = |v: VReg| shape.uses[v] > here.get(&v).copied().unwrap_or(0);
        let counts = (l.start.unwrap_or(i64::MIN) as i128, l.end.unwrap_or(i64::MAX) as i128 - 1);
        let mut t = Turn { counts, nodes: r.nodes, places: r.places, limits: r.limits, cuts: r.cuts, ranges: Default::default(), answers: Default::default(), writes, totals: Vec::new(), count_after: after(l.count), side_by_side: 0, apart: Vec::new(), work: 0, short: false };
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
        if !t.grounded() {
            return None;
        }
        t.work = t.work();
        t.grouped()?;
        let roots = t.roots();
        let seen = t.reached(&roots);
        if seen.iter().any(|&n| matches!(t.nodes[n], Node::Carried(_))) || roots.is_empty() {
            return None;
        }
        let given = |v: VReg| shape.made(f, v) == Some(None);
        (t.side_by_side, t.apart) = t.beside(private, slot_of, &given, l);
        (t.side_by_side >= FEWEST).then_some(t)
    }

    /// Take the numbers of a few side by side that each turn has, as `a[4 * i]` to `a[4 * i + 3]` are, together: up
    /// to eight bytes of them as one whole number, which they are taken out of and put together to, and two of four
    /// bytes or eight as they are, which rows have instructions for.
    fn grouped(&mut self) -> Option<()> {
        let mut left: Vec<usize> = (0..self.places.len()).filter(|&p| self.places[p].apart()).collect();
        while let Some(&one) = left.first() {
            let Sum { terms, turn, .. } = self.places[one].at.clone();
            let like: Vec<usize> = left.iter().copied().filter(|&p| self.places[p].at.terms == terms && self.places[p].at.turn == turn).collect();
            let from = like.iter().map(|&p| self.places[p].at.off).min()?;
            // Where each is in what a turn has.
            let past = |t: &Turn, p: usize| t.places[p].at.off.wrapping_sub(from);
            let these: Vec<usize> = like.into_iter().filter(|&p| (0..=turn - mem_size_bytes(self.places[p].size)).contains(&past(self, p))).collect();
            left.retain(|p| !these.contains(p));
            if these.iter().any(|&p| !self.places[p].always || self.places[p].masked) {
                return None;
            }
            let mine: Vec<usize> = (0..self.writes.len()).filter(|&k| these.contains(&self.writes[k].0)).collect();
            // What is written has to be all of it.
            let written: i64 = mine.iter().map(|&k| mem_size_bytes(self.places[self.writes[k].0].size)).sum();
            let over = mine.iter().any(|&k| mine.iter().any(|&j| {
                let [(a, long), (b, _)] = [k, j].map(|k| (past(self, self.writes[k].0), mem_size_bytes(self.places[self.writes[k].0].size)));
                k != j && b >= a && b < a + long
            }));
            if !mine.is_empty() && (written != turn || over) || mine.iter().any(|&k| self.writes[k].2.is_some()) {
                return None;
            }
            // Nor may a turn read what it has written there as something else: as an `f32`, or half of it.
            let has = |p: usize| (past(self, p), past(self, p) + mem_size_bytes(self.places[p].size));
            if these.iter().filter(|&&p| self.places[p].read_late).any(|&p| {
                let (from, to) = has(p);
                mine.iter().map(|&k| self.writes[k].0).any(|w| w != p && has(w).0 < to && from < has(w).1)
            }) {
                return None;
            }
            // A row would read past the last of them.
            self.short |= mine.is_empty() && these.iter().all(|&p| past(self, p) + mem_size_bytes(self.places[p].size) < turn);
            if turn >= 8 && these.iter().all(|&p| mem_size_bytes(self.places[p].size) * 2 == turn && past(self, p) * 2 % turn == 0) {
                // (One that is written stands for them, where any is.)
                let written = mine.iter().map(|&k| self.writes[k].0);
                let first = written.chain(these.iter().copied()).find(|&p| past(self, p) == 0)?;
                let late = these.iter().any(|&p| self.places[p].read_late);
                for &p in &these {
                    self.places[p].pair = Some((first, past(self, p) > 0));
                    self.places[p].read_late = late;
                }
                continue;
            }
            if turn > 8 || these.iter().any(|&p| matches!(self.places[p].size, MemSize::F32 | MemSize::F64)) {
                return None;
            }
            let size = match turn {
                2 => MemSize::B2,
                4 => MemSize::B4,
                _ => MemSize::B8,
            };
            let place = self.places.len();
            let when = these.iter().find_map(|&p| self.places[p].when);
            let read_late = these.iter().any(|&p| self.places[p].read_late);
            self.places.push(Place { at: Sum { terms, turn, off: from }, size, always: true, read_late, when, masked: false, pair: None, gone: false });
            for n in 0..self.nodes.len() {
                let Node::Loaded { place: p, signed } = self.nodes[n] else { continue };
                if !these.contains(&p) {
                    continue;
                }
                let (long, by) = (mem_size_bytes(self.places[p].size), 8 * past(self, p));
                let top = by / 8 + long == turn;
                let all = add_node(&mut self.nodes, Node::Loaded { place, signed: signed && top });
                let x = if by == 0 { all } else { add_node(&mut self.nodes, Node::Shift { up: false, x: all, by: by as u8, signed: signed && top }) };
                self.nodes[n] = if top && (turn < 8 || signed) { self.nodes[x].clone() } else { Node::Cut { x, size: self.places[p].size, signed } };
            }
            self.ranges.take();
            self.answers.take();
            if !mine.is_empty() {
                let mut all: Option<Id> = None;
                for &k in &mine {
                    let (p, x, _) = self.writes[k];
                    let (long, by) = (mem_size_bytes(self.places[p].size), 8 * past(self, p));
                    let mut x = x;
                    if by / 8 + long < turn {
                        let (all, r) = (held(self.places[p].size, false), self.range(x));
                        if !holds_all(all, r) {
                            x = add_node(&mut self.nodes, Node::Cut { x, size: self.places[p].size, signed: false });
                        }
                    }
                    if by > 0 {
                        x = add_node(&mut self.nodes, Node::Shift { up: true, x, by: by as u8, signed: true });
                    }
                    all = Some(all.map_or(x, |all| whole_op(&mut self.nodes, BinaryOp::BitOr, all, x, true)));
                }
                self.writes.retain(|w| !these.contains(&w.0));
                self.writes.push((place, all?, None));
            }
            for &p in &these {
                self.places[p].gone = true;
            }
        }
        Some(())
    }

    /// What the loop is for: all it writes, and when, and its totals.
    fn roots(&self) -> Vec<Id> {
        let mut roots: Vec<Id> = self.writes.iter().flat_map(|w| [Some(w.1), w.2]).flatten().collect();
        roots.extend(self.totals.iter().map(|t| t.share));
        roots
    }

    /// Whether nothing is read only when it is itself what says so.
    fn grounded(&self) -> bool {
        // 0 for one not come to, 1 for one on the way, 2 for one that is done.
        fn down(t: &Turn, n: Id, at: &mut [u8]) -> bool {
            match at[n] {
                1 => return false,
                2 => return true,
                _ => at[n] = 1,
            }
            let fine = t.parts(n).into_iter().all(|p| down(t, p, at));
            at[n] = 2;
            fine
        }
        let mut at = vec![0; self.nodes.len()];
        self.roots().into_iter().all(|n| down(self, n, &mut at))
    }

    fn parts(&self, n: Id) -> Vec<Id> {
        match self.nodes[n] {
            Node::Loaded { place, .. } if self.places[place].masked => self.places[place].when.into_iter().collect(),
            Node::Bin { l, r, .. } => vec![l, r],
            Node::Shift { x, .. } | Node::Un { x, .. } | Node::Cut { x, .. } | Node::ToFloat { x, .. } | Node::ToWhole { x, .. } | Node::Widened(x) | Node::Narrowed(x) => vec![x],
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
        let by_op = [BinaryOp::Add, BinaryOp::BitOr, BinaryOp::BitXor, BinaryOp::BitAnd].into_iter().find_map(|op| {
            let share = self.share(end, v, op, bytes)?;
            Some(Total { variable: v, by: By::Op(op), share, cut })
        });
        if by_op.is_some() {
            return by_op;
        }
        [true, false].into_iter().find_map(|least| {
            let mut signed = None;
            let share = self.end_share(end, v, least, cut, &mut signed)??;
            // Cut, it is the number it was.
            let (all, r) = (cut.map(|c| held(c.0, c.1)), self.range(share));
            if all.is_some_and(|all| r.0 < all.0 || r.1 > all.1) {
                return None;
            }
            Some(Total { variable: v, by: By::End { least, signed: signed? }, share, cut })
        })
        .or_else(|| self.real_total(end, v))
    }

    /// The share of `n` in the least of what `v` had and the shares, or in the greatest: nothing where it
    /// leaves `v` as it was.
    fn end_share(&mut self, n: Id, v: VReg, least: bool, cut: Option<(MemSize, bool)>, signed: &mut Option<bool>) -> Option<Option<Id>> {
        match self.nodes[n] {
            Node::Carried(c) if c == v => Some(None),
            Node::Cut { x, size, signed: s } if cut == Some((size, s)) => self.end_share(x, v, least, cut, signed),
            Node::Choice { cond, yes, no } if !self.reads(cond, v) => {
                let (a, b) = (self.end_share(yes, v, least, cut, signed)?, self.end_share(no, v, least, cut, signed)?);
                // Those that have none have the number that changes nothing.
                let all = cut.map_or(if signed.unwrap_or(true) { (i64::MIN as i128, i64::MAX as i128) } else { (0, u64::MAX as i128) }, |c| held(c.0, c.1));
                let none = add_node(&mut self.nodes, Node::Sum(Sum::number(if least { all.1 } else { all.0 } as i64)));
                Some(Some(choice(&mut self.nodes, cond, a.unwrap_or(none), b.unwrap_or(none))))
            }
            Node::Choice { cond, yes, no } => {
                let Node::Bin { op, l, r, ty: IrTy::I64, signed: s } = self.nodes[cond] else { return None };
                let below = matches!(op, BinaryOp::Lt | BinaryOp::Le);
                if !below && !matches!(op, BinaryOp::Gt | BinaryOp::Ge) {
                    return None;
                }
                // (Cut to what it is anyway.)
                let plain = |t: &Turn, mut n: Id| {
                    while let Node::Cut { x, size, signed } = t.nodes[n] {
                        let (all, r) = (held(size, signed), t.range(x));
                        if cut != Some((size, signed)) && (r.0 < all.0 || r.1 > all.1) {
                            break;
                        }
                        n = x;
                    }
                    n
                };
                let [a, b, c, d] = [yes, no, l, r].map(|n| plain(self, n));
                let is_least = match (a, b) {
                    _ if (a, b) == (c, d) => below,
                    _ if (a, b) == (d, c) => !below,
                    _ => return None,
                };
                if is_least != least || signed.is_some_and(|had| had != s) {
                    return None;
                }
                // (Numbers with a sign compared as if they had none: the least of their type is not the least so.)
                if cut.is_some_and(|c| c.1 && !s) {
                    return None;
                }
                *signed = Some(s);
                let mut each = [None; 2];
                for (k, n) in [l, r].into_iter().enumerate() {
                    each[k] = if self.reads(n, v) { self.end_share(n, v, least, cut, signed)? } else { Some(n) };
                }
                Some(match each {
                    [Some(x), Some(y)] => {
                        let cond = add_node(&mut self.nodes, Node::Bin { op: if least { BinaryOp::Lt } else { BinaryOp::Gt }, l: x, r: y, ty: IrTy::I64, signed: s });
                        Some(choice(&mut self.nodes, cond, x, y))
                    }
                    [x, y] => x.or(y),
                })
            }
            _ => None,
        }
    }

    /// The same of floats, which `v` is the least or the greatest of.
    fn real_total(&mut self, end: Id, v: VReg) -> Option<Total> {
        let (by, share) = match self.nodes[end] {
            Node::Math { op: op @ (MathOp::Min | MathOp::Max), args: [a, b, _], ty } => {
                let share = match (self.nodes[a] == Node::Carried(v), self.nodes[b] == Node::Carried(v)) {
                    (true, false) => b,
                    (false, true) => a,
                    _ => return None,
                };
                (By::Real { least: op == MathOp::Min, single: single(ty)? }, share)
            }
            Node::Choice { cond, yes, no } if self.nodes[no] == Node::Carried(v) => {
                let Node::Bin { op, l, r, ty, .. } = self.nodes[cond] else { return None };
                let op = match op {
                    _ if (l, r) == (yes, no) => op,
                    BinaryOp::Lt if (l, r) == (no, yes) => BinaryOp::Gt,
                    BinaryOp::Le if (l, r) == (no, yes) => BinaryOp::Ge,
                    BinaryOp::Gt if (l, r) == (no, yes) => BinaryOp::Lt,
                    BinaryOp::Ge if (l, r) == (no, yes) => BinaryOp::Le,
                    _ => return None,
                };
                if !matches!(op, BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge) {
                    return None;
                }
                (By::Asked { op, single: single(ty)? }, yes)
            }
            _ => return None,
        };
        (!self.reads(share, v)).then_some(Total { variable: v, by, share, cut: None })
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
        // (Of two side by side the first stands for both.)
        let own = |k: usize| !self.places[k].gone && self.places[k].pair.is_none_or(|p| p.0 == k);
        for &(at, ..) in self.writes.iter().filter(|w| own(w.0)) {
            let w = &self.places[at];
            for (k, p) in self.places.iter().enumerate().filter(|x| x.0 != at && own(x.0)) {
                if w.at.terms != p.at.terms {
                    if !elsewhere(w, p) && !asks.contains(&(k, at)) {
                        // (More are not asked about: a long turn has as many as the square of its places.)
                        if asks.len() == MOST_PAIRS {
                            return (0, asks);
                        }
                        asks.push((at, k));
                    }
                    continue;
                }
                let past = |from: i64, to: i64| to.wrapping_sub(from) as u64 as i128;
                let never = whole(w).zip(whole(p)).is_some_and(|((a, long), (b, other))| past(a, b) >= long && past(b, a) >= other);
                // What is only read, and by an earlier turn than writes it, is read by an earlier row, or by
                // the same one, which reads before it writes.
                let far = if w.at.turn == p.at.turn { p.at.off.wrapping_sub(w.at.off).saturating_mul(w.at.turn.signum()) } else { 0 };
                let ahead = far >= p.long() && !self.writes.iter().any(|w| w.0 == k);
                if !never && !ahead {
                    // Two turns so far apart that one row never has both are in the order they were.
                    most = most.min(far.saturating_abs() / w.at.turn.abs());
                }
            }
        }
        (most, asks)
    }

    /// The least and the most a whole number can be, as a register has it, with a sign.
    fn range(&self, n: Id) -> (i128, i128) {
        if let Some(&Some(r)) = self.ranges.borrow().get(n) {
            return r;
        }
        // Asked once of each: what is read twice at every step would be asked twice as often at each.
        let r = self.range_of(n);
        let mut ranges = self.ranges.borrow_mut();
        if ranges.len() <= n {
            ranges.resize(self.nodes.len(), None);
        }
        ranges[n] = Some(r);
        r
    }

    fn range_of(&self, n: Id) -> (i128, i128) {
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
        if let Some(&is) = self.answers.borrow().get(&n) {
            return is;
        }
        // Asked once of each, as in `range`.
        let is = self.answers_yes_or_no(n);
        self.answers.borrow_mut().insert(n, is);
        is
    }

    fn answers_yes_or_no(&self, n: Id) -> bool {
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
        let Some((start, turns)) = l.start.zip(l.turns).filter(|_| self.apart.is_empty() && !self.short) else { return false };
        let most = self.side_by_side;
        [32, 16, 8, 4].into_iter().filter(|&n| turns % n == 0 && n <= most).any(|n| {
            let (names, slots) = (f.vreg_types.len(), f.slots.len());
            let done = self.write_by(f, l, (start, turns), n as usize).is_some();
            if !done {
                f.vreg_types.truncate(names);
                f.slots.truncate(slots);
            }
            done
        })
    }

    /// How much a turn does, in instructions.
    fn work(&self) -> usize {
        let roots = self.roots();
        self.reached(&roots).iter().filter(|&&n| !matches!(self.nodes[n], Node::Sum(Sum { turn: 0, .. }) | Node::Real { .. } | Node::Held { .. })).count() + self.writes.len() + self.totals.len()
    }

    fn write_by(&mut self, f: &mut IrFn, l: &Loop, (start, turns): (i64, i64), n: usize) -> Option<()> {
        // (It may have to be done again a turn at a time.)
        if self.totals.iter().any(|t| matches!(t.by, By::Real { .. } | By::Asked { .. })) {
            return None;
        }
        let each: Vec<Share> = (0..self.totals.len()).map(|k| self.shared(k, Some(turns), n)).collect();
        let groups = turns / n as i64;
        let work = self.work;

        let mut rows = Rows { turn: self, f, n, once: Vec::new(), now: Vec::new(), same: Vec::new(), held: Vec::new(), made: Vec::new(), placed: Vec::new(), going: Vec::new(), begun: Vec::new(), refused: Vec::new(), known: Vec::new(), spare: [None; 2], firm: false, taken_in: 0, start: Some(start), at: At::Turn(start) };
        // One row's worth, to see that it can be done and what it comes to.
        rows.group(&each)?;
        let one = cost(&rows.now);
        let together = each.iter().filter(|s| !matches!(s, Share::Count { .. })).count() * TOGETHER;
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
                    totals[k] = rows.put(k, &each[k], totals[k], share, &mut now);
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
            let (names, slots) = (f.vreg_types.len(), f.slots.len());
            let done = self.write_first_by(f, l, n as usize);
            if done.is_none() {
                f.vreg_types.truncate(names);
                f.slots.truncate(slots);
            }
            done
        })
    }

    fn write_first_by(&mut self, f: &mut IrFn, l: &Loop, n: usize) -> Option<Vec<BasicBlock>> {
        let each: Vec<Share> = (0..self.totals.len()).map(|k| self.shared(k, l.turns, n)).collect();
        let work = self.work;
        let mut rows = Rows { turn: self, f, n, once: Vec::new(), now: Vec::new(), same: Vec::new(), held: Vec::new(), made: Vec::new(), placed: Vec::new(), going: Vec::new(), begun: Vec::new(), refused: Vec::new(), known: Vec::new(), spare: [None; 2], firm: false, taken_in: 0, start: l.start, at: At::Count(l.count) };
        let mut nothing = Vec::new();
        let totals = rows.nothing_yet(&each, &mut nothing);
        let turn = rows.rows_turn(&each, &totals, l.count)?;
        // (Both step the count and ask about it.)
        if (cost(&turn) - rows.taken_in) * 3 > (work + 2) * n * 2 {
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
        // (Where a row reads past what it has, one turn at least is left.)
        let short = rows.turn.short;
        let asked_first = (l.start != Some(0) || short) as usize;
        let ask_apart = !rows.turn.apart.is_empty() as usize;
        // A total of floats that may be another than the turns one after another give is worked out again by them.
        let again = rows.turn.totals.iter().any(|t| matches!(t.by, By::Real { .. } | By::Asked { .. }));
        if again && !rows.turn.writes.is_empty() {
            return None;
        }
        let header = l.header + asked_first + ask_apart + 4 + 2 * again as usize;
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
        if short {
            left = add_number(rows.f, left, -1, &mut asks);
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
        let from = new_value(rows.f, IrTy::I64);
        if again {
            before.push(Instr::Copy { dst: from, src: l.count });
        }
        before.append(&mut nothing);
        before.append(&mut rows.begun);
        blocks.push(BasicBlock { id: id + 1, instrs: before, term: Terminator::Jump(id + 2) });
        let mut turn = turn;
        let more = below(rows.f, l.count, stop, &mut turn);
        blocks.push(BasicBlock { id: id + 2, instrs: turn, term: Terminator::Branch { cond: more, then_bb: id + 2, else_bb: id + 3 } });
        let mut ends = Vec::new();
        if again {
            let (asked, one) = rows.unsure(&each, &totals, &mut ends);
            blocks.push(BasicBlock { id: id + 3, instrs: std::mem::take(&mut ends), term: Terminator::Branch { cond: asked, then_bb: id + 4, else_bb: id + 5 } });
            blocks.push(BasicBlock { id: id + 4, instrs: vec![Instr::Copy { dst: l.count, src: from }], term: Terminator::Jump(header) });
            rows.known = one;
        }
        rows.put_to_totals(&each, &totals, Many::Value(many), &mut ends);
        blocks.push(BasicBlock { id: id + 3 + 2 * again as usize, instrs: ends, term: Terminator::Jump(header) });
        Some(blocks)
    }

    /// `n`, or what is cut to make it, where that is what it was anyway.
    fn plain(&self, mut n: Id) -> Id {
        while let Node::Cut { x, size, signed } = self.nodes[n]
            && holds_all(held(size, signed), self.range(x))
        {
            n = x;
        }
        n
    }

    /// Two bytes without a sign that `n` is the distance of: it is a byte, or `math.abs(a - b)`.
    fn bytes_apart(&self, n: Id) -> Option<(Id, Id)> {
        let n = self.plain(n);
        let zero = |n: Id| matches!(&self.nodes[n], Node::Sum(s) if s.constant() == Some(0));
        if holds(Kind::U8, self.range(n)) {
            return Some((n, self.nodes.iter().position(|n| matches!(n, Node::Sum(s) if s.constant() == Some(0)))?));
        }
        let Node::Choice { cond, yes, no } = self.nodes[n] else { return None };
        let Node::Bin { op, l, r, ty: IrTy::I64, signed: true } = self.nodes[cond] else { return None };
        let (less, more) = match op {
            BinaryOp::Lt | BinaryOp::Le => (yes, no),
            BinaryOp::Gt | BinaryOp::Ge => (no, yes),
            _ => return None,
        };
        let (l, less, more) = (self.plain(l), self.plain(less), self.plain(more));
        let turned = match self.nodes[less] {
            Node::Un { op: UnaryOp::Neg, x, .. } => self.plain(x) == more,
            Node::Bin { op: BinaryOp::Sub, l, r, .. } => zero(l) && self.plain(r) == more,
            _ => false,
        };
        let Node::Bin { op: BinaryOp::Sub, l: a, r: b, .. } = self.nodes[more] else { return None };
        (zero(r) && l == more && turned && [a, b].iter().all(|&x| holds(Kind::U8, self.range(x)))).then_some((a, b))
    }

    /// How the turns' shares of total number `k` are added up.
    fn shared(&self, k: usize, turns: Option<i64>, n: usize) -> Share {
        let Total { by, share, cut, .. } = self.totals[k];
        let op = match by {
            By::Op(op) => op,
            By::Real { single, .. } | By::Asked { single, .. } => return Share::Ends(if single { Kind::F32 } else { Kind::F64 }),
            By::End { signed, .. } => {
                // The narrowest that hold it, where all of a register is lanes; less than nothing it is large where
                // there is no sign.
                let r = self.range(share);
                let kinds = [Kind::I8, Kind::U8, Kind::I16, Kind::U16, Kind::I32, Kind::U32];
                let narrow = kinds.into_iter().find(|&kind| (signed || r.0 >= 0) && holds(kind, r) && kind.bytes() * n >= 16);
                return Share::Ends(narrow.unwrap_or(if signed { Kind::I64 } else { Kind::U64 }));
            }
        };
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
        if op == BinaryOp::Add && n >= 16 && let Some((l, r)) = self.bytes_apart(share) {
            return Share::Apart(l, r);
        }
        if op == BinaryOp::Add
            && n >= 8
            && let Node::Bin { op: BinaryOp::Mul, l, r, ty: IrTy::I64, .. } = self.nodes[self.plain(share)]
            && [l, r].iter().all(|&x| holds(Kind::I16, self.range(x)))
            && let Some(long) = match cut {
                Some((MemSize::B4, _)) => Some(false),
                // (All the turns together, not two alone, have to fit the lanes that they are added up in.)
                None | Some((MemSize::B8, _)) if holds(Kind::I32, (2 * least, 2 * most)) => {
                    let all = turns.map_or(i128::MAX, i128::from);
                    Some(!holds(Kind::I32, (least.min(0).saturating_mul(all), most.max(0).saturating_mul(all))))
                }
                _ => None,
            }
        {
            return Share::Pairs(l, r, long);
        }
        let most = least.abs().max(most.abs()).saturating_mul(if op == BinaryOp::Add { turns.map_or(i128::MAX, i128::from) } else { 1 });
        let kept = cut.map_or(8, |c| mem_size_bytes(c.0) as usize);
        let narrow = [2usize, 4].into_iter().find(|&w| w < kept && most < 1 << (8 * w - 1) && w * n >= 16);
        Share::Lanes(narrow.unwrap_or(kept))
    }
}

/// What `instrs` come to, as many instructions of the processor as there are where that is more.
fn cost(instrs: &[Instr]) -> usize {
    let more = |i: &Instr| match i {
        Instr::Math { op: MathOp::Narrow | MathOp::Pack, .. } => 2,
        Instr::StoreWhere { .. } => SOME_LANES,
        _ => 0,
    };
    code_len(instrs) + instrs.iter().map(more).sum::<usize>()
}

/// How the shares of a total are added up: in lanes so many bytes wide, or by counting the answers that
/// are yes, each of which gives so much, and each that is no.
#[derive(Clone, Copy)]
enum Share {
    Lanes(usize),
    /// Products of two-byte numbers added up two by two, in lanes of four bytes, or a row at a time in those and all of
    /// them in lanes of eight; and how far bytes are from each other, eight by eight, in lanes of eight.
    Pairs(Id, Id, bool),
    Apart(Id, Id),
    Count { of: Id, each: i64, none: i64 },
    /// The least or the greatest, in lanes of this kind.
    Ends(Kind),
}

impl Share {
    /// What one row's share is.
    fn ty(&self, n: usize) -> IrTy {
        match *self {
            Share::Lanes(w) => IrTy::Wide { of: signed_kind(w), n: n as u8 },
            Share::Pairs(.., false) => IrTy::Wide { of: Kind::I32, n: n as u8 / 2 },
            Share::Pairs(.., true) => IrTy::Wide { of: Kind::I64, n: 4 },
            Share::Apart(..) => IrTy::Wide { of: Kind::I64, n: n as u8 / 8 },
            Share::Ends(of) => IrTy::Wide { of, n: n as u8 },
            Share::Count { .. } => IrTy::I64,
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

fn holds_all(all: (i128, i128), r: (i128, i128)) -> bool {
    r.0 >= all.0 && r.1 <= all.1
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
    /// What cannot be worked out in lanes so wide, nor in wider ones.
    refused: Vec<(Id, usize)>,
    /// Nothing is made narrow now but the whole of what is asked for.
    firm: bool,
    /// How many instructions only work out an address that a load or a store takes in.
    taken_in: usize,
    /// Where a row goes that no turn reads, and where one that none writes.
    spare: [Option<VReg>; 2],
    /// The totals of floats, put together before.
    known: Vec<(usize, VReg)>,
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

/// Part of what `Rows` has worked out.
struct Done {
    now: Vec<Instr>,
    made: Vec<((Id, Kind), VReg)>,
    going: Vec<Going>,
    begun: Vec<Instr>,
    taken_in: usize,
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
        self.spare = [None; 2];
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

    /// Where the row at place `p` is read or written in the lanes of `mask`; where that is none of them somewhere else, that
    /// is sure to be there. Of no lane at all in memory nobody has touched yet the processor stops to look, a hundred
    /// times as long as the rest of the row takes, and each time anew.
    /// (What is written has a place of its own there: a load from where such a store went waits for it to be done.)
    fn address_where(&mut self, p: usize, mask: VReg, written: bool) -> VReg {
        let addr = self.address(p);
        if self.turn.places[p].always {
            return addr;
        }
        let ty = self.f.vreg_types[mask];
        let spare = self.spare[written as usize].unwrap_or_else(|| {
            let (id, dst) = (self.f.slots.len(), new_value(self.f, IrTy::I64));
            self.f.slots.push(StackSlot { id, size: 32, align: 8, name: None, local: None });
            self.once.push(Instr::SlotAddr { dst, slot: id });
            self.spare[written as usize] = Some(dst);
            dst
        });
        let zero = self.constant(0);
        let [lanes, any, dst] = [0; 3].map(|_| new_value(self.f, IrTy::I64));
        self.now.push(Instr::Math { dst: lanes, op: MathOp::Mask, args: [mask; 3], ty });
        self.now.push(Instr::BinOp { dst: any, op: BinaryOp::Ne, lhs: lanes, rhs: zero, ty: IrTy::I64, signed: true });
        self.now.push(Instr::Select { dst, cond: any, yes: addr, no: spare });
        dst
    }

    /// Whether the places that are asked about lie so that `many` turns from `count` on may be done a row at
    /// a time, worked out before.
    fn apart(&mut self, count: VReg, many: VReg) -> Option<VReg> {
        let mut all: Option<VReg> = None;
        for (w, p) in self.turn.apart.clone() {
            let written = self.turn.writes.iter().any(|x| x.0 == p);
            let late = self.turn.places[p].read_late;
            let [(to, step, size), (from, by, long)] = [w, p].map(|x| {
                let place = &self.turn.places[x];
                (Sum { turn: 0, ..place.at.clone() }, place.at.turn, place.long())
            });
            let [to, from] = [to, from].map(|s| self.sum(&s));
            let is = if step == by && step > 0 {
                // How far after the one the other is written: by less than a row, a turn would read, in its
                // own row, what one before it wrote. Where both are written, or the turn reads what it may
                // have written itself, nor may it be as little before.
                let far = self.once_whole(BinaryOp::Sub, to, from);
                let row = self.n as i64 * step;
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
            let (p, x, when) = self.turn.writes[k];
            let size = self.turn.places[p].size;
            let (val, kind) = match size {
                MemSize::F32 | MemSize::F64 => {
                    let single = size == MemSize::F32;
                    (self.real(x, single)?, if single { Kind::F32 } else { Kind::F64 })
                }
                _ => {
                    let bytes = mem_size_bytes(size) as usize;
                    (self.whole_root(x, bytes)?, signed_kind(bytes))
                }
            };
            let mask = match when {
                Some(when) => Some(self.mask(when, mem_size_bytes(size) as usize)?),
                None => None,
            };
            puts.push((p, val, kind, mask));
        }
        let mut shares = Vec::new();
        for (k, s) in each.iter().enumerate() {
            shares.push(match *s {
                Share::Lanes(w) => self.whole_root(self.turn.totals[k].share, w)?,
                Share::Pairs(l, r, long) => {
                    let (a, b) = (self.exact(l, Kind::I16)?, self.exact(r, Kind::I16)?);
                    let (n, ty) = (self.n as u8 / 2, s.ty(self.n));
                    let two = self.math(MathOp::Pairs, [a, b, a], IrTy::Wide { of: Kind::I32, n });
                    if !long {
                        two
                    } else if n == 4 {
                        self.math(MathOp::Extend, [two; 3], ty)
                    } else {
                        let [a, b] = [0, 1].map(|k| {
                            let dst = new_value(self.f, IrTy::Wide { of: Kind::I32, n: 4 });
                            self.now.push(Instr::Math { dst, op: MathOp::Half(k), args: [two; 3], ty: IrTy::Wide { of: Kind::I32, n } });
                            self.math(MathOp::Extend, [dst; 3], ty)
                        });
                        let dst = new_value(self.f, ty);
                        self.now.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: a, rhs: b, ty, signed: true });
                        dst
                    }
                }
                Share::Apart(l, r) => {
                    let (a, b) = (self.exact(l, Kind::U8)?, self.exact(r, Kind::U8)?);
                    self.math(MathOp::Apart, [a, b, a], s.ty(self.n))
                }
                Share::Ends(kind) if kind.is_float() => self.real(self.turn.totals[k].share, kind == Kind::F32)?,
                Share::Ends(kind) => self.exact(self.turn.totals[k].share, kind)?,
                Share::Count { of, .. } => {
                    let bits = self.bits(of, &mut HashMap::default())?;
                    let dst = new_value(self.f, IrTy::I64);
                    self.now.push(Instr::Math { dst, op: MathOp::Popcnt, args: [bits; 3], ty: IrTy::I64 });
                    dst
                }
            });
        }
        // All that is read has been, before anything is written.
        for i in 0..puts.len() {
            let (p, mut val, kind, mask) = puts[i];
            if let Some((first, second)) = self.turn.places[p].pair {
                if !second {
                    let other = puts.iter().find(|x| x.0 != p && self.turn.places[x.0].pair == Some((first, true)))?.1;
                    self.put_pair(p, [val, other]);
                }
                continue;
            }
            if self.turn.places[p].down() {
                val = self.math(MathOp::Turned, [val; 3], self.ty(kind));
            }
            let addr = if let Some(mask) = mask { self.address_where(p, mask, true) } else { self.address(p) };
            self.now.push(match mask {
                Some(mask) => Instr::StoreWhere { addr, val, mask, bytes: (kind.bytes() * self.n) as u8 },
                None => Instr::Store { addr, val, size: self.ty(kind).row_size() },
            });
        }
        Some(shares)
    }

    /// What the kinds of the numbers side by side at `p` are taken as, and a row of them.
    fn pair_kind(&self, p: usize) -> (Kind, IrTy) {
        let kind = if mem_size_bytes(self.turn.places[p].size) == 4 { Kind::F32 } else { Kind::F64 };
        (kind, self.ty(kind))
    }

    /// Two rows by turns, one number of each, to where the first's place is.
    fn put_pair(&mut self, p: usize, rows: [VReg; 2]) {
        let (kind, ty) = self.pair_kind(p);
        let [a, b] = rows.map(|v| self.made_as(v, kind));
        let mut halves = [0, 1].map(|k| self.math(MathOp::Weave(k), [a, b, a], ty));
        if ty.ymm() {
            let [a, b] = halves;
            halves = [0, 1].map(|k| self.math(MathOp::Sides(k), [a, b, a], ty));
        }
        for (k, val) in halves.into_iter().enumerate() {
            let addr = self.address_past(p, k);
            self.now.push(Instr::Store { addr, val, size: ty.row_size() });
        }
    }

    /// Where row `k` from the one of place `p` on is.
    fn address_past(&mut self, p: usize, k: usize) -> VReg {
        let addr = self.address(p);
        if k == 0 {
            return addr;
        }
        self.taken_in += 1;
        add_number(self.f, addr, (k * self.pair_kind(p).0.bytes() * self.n) as i64, &mut self.now)
    }

    /// Of two rows of numbers side by side the first of each two, or the second.
    fn of_pair(&mut self, (first, second): (usize, bool), kind: Kind) -> VReg {
        let (of, ty) = self.pair_kind(first);
        let [a, b] = [false, true].map(|second| add_node(&mut self.turn.nodes, Node::Side { place: first, second }));
        let sides = match (self.had(a, of), self.had(b, of)) {
            (Some(a), Some(b)) => [a, b],
            _ => {
                let mut rows = [0, 1].map(|k| {
                    let (addr, dst) = (self.address_past(first, k), new_value(self.f, ty));
                    self.now.push(Instr::Load { dst, addr, size: ty.row_size(), signed: false });
                    dst
                });
                if ty.ymm() {
                    let [a, b] = rows;
                    rows = [0, 1].map(|k| self.math(MathOp::Sides(k), [a, b, a], ty));
                }
                self.made.extend([((a, of), rows[0]), ((b, of), rows[1])]);
                rows
            }
        };
        let how = match (of, second) {
            (Kind::F32, false) => 0b10_00_10_00,
            (Kind::F32, true) => 0b11_01_11_01,
            (_, false) => 0,
            (_, true) => 0b1111,
        };
        let v = self.math(MathOp::Pick(how), [sides[0], sides[1], sides[0]], ty);
        self.made_as(v, kind)
    }

    /// All ones in each lane whose turn says yes to `when`, in lanes of `bytes`.
    fn mask(&mut self, when: Id, bytes: usize) -> Option<VReg> {
        let [all, none] = [-1, 0].map(|n| add_node(&mut self.turn.nodes, Node::Sum(Sum::number(n))));
        let mask = choice(&mut self.turn.nodes, when, all, none);
        self.whole(mask, bytes)
    }

    /// Two rows of shares of total `k` put together, or what there is so far and one row's.
    fn put(&mut self, k: usize, s: &Share, had: VReg, share: VReg, out: &mut Vec<Instr>) -> VReg {
        let ty = self.f.vreg_types[had];
        let dst = new_value(self.f, ty);
        let choose = |op: BinaryOp| Instr::WideSelect { dst, op, args: [share, had, share, had], ty };
        out.push(match (self.turn.totals[k].by, s) {
            (_, Share::Count { .. }) => Instr::BinOp { dst, op: BinaryOp::Add, lhs: had, rhs: share, ty, signed: true },
            (By::Op(op), _) => Instr::BinOp { dst, op, lhs: had, rhs: share, ty, signed: true },
            (By::Asked { op, .. }, _) => choose(op),
            (By::End { least, .. }, Share::Ends(Kind::I64 | Kind::U64)) => choose(if least { BinaryOp::Lt } else { BinaryOp::Gt }),
            (By::End { least, .. } | By::Real { least, .. }, _) => Instr::Math { dst, op: if least { MathOp::Min } else { MathOp::Max }, args: [had, share, had], ty },
        });
        dst
    }

    /// A value for each total to be added up in, with nothing in it yet.
    fn nothing_yet(&mut self, each: &[Share], out: &mut Vec<Instr>) -> Vec<VReg> {
        let mut totals = Vec::new();
        for (k, s) in each.iter().enumerate() {
            let ty = s.ty(self.n);
            let none = match (self.turn.totals[k].by, *s) {
                // (Any number of times the same is the same.)
                (By::Real { .. } | By::Asked { .. }, _) => self.turn.totals[k].variable,
                (By::End { least, .. }, Share::Ends(kind)) => {
                    let bits = 8 * kind.bytes() as u32;
                    let all = if kind.is_signed() { (i64::MIN >> (64 - bits), i64::MAX >> (64 - bits)) } else { (0, (u64::MAX >> (64 - bits)) as i64) };
                    self.constant(if least { all.1 } else { all.0 })
                }
                (By::Op(BinaryOp::BitAnd), _) => self.constant(-1),
                _ => self.constant(0),
            };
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
            let dst = self.put(k, &each[k], totals[k], share, &mut turn);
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

    /// Whether a total of floats may be another than the turns one after another give, and what each comes to:
    /// a NaN's bits are the first one's, and of `0.0` and `-0.0` a comparison takes what it has. The first of these there
    /// was, or the last, is what some lane has: where no two lanes have another sign it is known all the same.
    fn unsure(&mut self, each: &[Share], totals: &[VReg], out: &mut Vec<Instr>) -> (VReg, Vec<(usize, VReg)>) {
        let mut any: Option<VReg> = None;
        let mut all = Vec::new();
        for (k, s) in each.iter().enumerate() {
            let (by, variable) = (self.turn.totals[k].by, self.turn.totals[k].variable);
            let (By::Real { .. } | By::Asked { .. }) = by else { continue };
            let one = self.together(k, s, totals[k], Many::Known(0), out);
            all.push((k, one));
            let ty = self.f.vreg_types[one];
            let none = new_value(self.f, ty);
            out.push(Instr::ConstFloat { dst: none, val: 0.0 });
            // 0 or 1 where all have the same: their signs as bits, and one more.
            let mixed = if let (By::Asked { .. }, IrTy::Wide { of, n }) = (by, self.f.vreg_types[totals[k]]) {
                let row = IrTy::Wide { of: signed_kind(of.bytes()), n };
                let [bits, all] = [row, IrTy::I64].map(|ty| new_value(self.f, ty));
                out.push(Instr::Math { dst: bits, op: MathOp::Extend, args: [totals[k]; 3], ty: row });
                let signs = new_value(self.f, IrTy::I64);
                out.push(Instr::Math { dst: signs, op: MathOp::Mask, args: [bits; 3], ty: row });
                let more = add_number(self.f, signs, 1, out);
                out.push(Instr::ConstInt { dst: all, val: (1 << n) - 1 });
                let round = new_value(self.f, IrTy::I64);
                out.push(Instr::BinOp { dst: round, op: BinaryOp::BitAnd, lhs: more, rhs: all, ty: IrTy::I64, signed: true });
                let (number, dst) = (new_value(self.f, IrTy::I64), new_value(self.f, IrTy::I64));
                out.push(Instr::ConstInt { dst: number, val: 1 });
                out.push(Instr::BinOp { dst, op: BinaryOp::Gt, lhs: round, rhs: number, ty: IrTy::I64, signed: true });
                Some(dst)
            } else {
                None
            };
            let mut ask = |f: &mut IrFn, op: BinaryOp, lhs: VReg, rhs: VReg, ty: IrTy| {
                let dst = new_value(f, IrTy::I64);
                out.push(Instr::BinOp { dst, op, lhs, rhs, ty, signed: true });
                dst
            };
            let is = if let By::Asked { op, .. } = by {
                let mut zero = ask(self.f, BinaryOp::Eq, one, none, ty);
                if let Some(mixed) = mixed {
                    zero = ask(self.f, BinaryOp::BitAnd, zero, mixed, IrTy::I64);
                }
                // From one of the two on, one that has to be past it leaves it so.
                if matches!(op, BinaryOp::Lt | BinaryOp::Gt) {
                    let was = ask(self.f, BinaryOp::Ne, variable, none, ty);
                    ask(self.f, BinaryOp::BitAnd, zero, was, IrTy::I64)
                } else {
                    zero
                }
            } else {
                ask(self.f, BinaryOp::Ne, one, one, ty)
            };
            any = Some(any.map_or(is, |any| ask(self.f, BinaryOp::BitOr, any, is, IrTy::I64)));
        }
        (any.expect("there is one"), all)
    }

    /// Put what the turns came to, `many` of them, to the variables the totals are of.
    fn put_to_totals(&mut self, each: &[Share], totals: &[VReg], many: Many, ends: &mut Vec<Instr>) {
        for (k, s) in each.iter().enumerate() {
            let t = &self.turn.totals[k];
            let (variable, by, cut) = (t.variable, t.by, t.cut);
            let share = match self.known.iter().find(|x| x.0 == k) {
                Some(known) => known.1,
                None => self.together(k, s, totals[k], many, ends),
            };
            let op = match by {
                By::Op(op) => op,
                By::Real { .. } | By::Asked { .. } => {
                    ends.push(Instr::Copy { dst: variable, src: share });
                    continue;
                }
                By::End { least, signed } => {
                    let [cond, dst] = [0; 2].map(|_| new_value(self.f, IrTy::I64));
                    ends.push(Instr::BinOp { dst: cond, op: if least { BinaryOp::Lt } else { BinaryOp::Gt }, lhs: share, rhs: variable, ty: IrTy::I64, signed });
                    ends.push(Instr::Select { dst, cond, yes: share, no: variable });
                    ends.push(Instr::Copy { dst: variable, src: dst });
                    continue;
                }
            };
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
    fn together(&mut self, k: usize, s: &Share, total: VReg, turns: Many, out: &mut Vec<Instr>) -> VReg {
        let of = match *s {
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
            Share::Lanes(bytes) => signed_kind(bytes),
            Share::Ends(kind) => kind,
            Share::Pairs(.., long) => if long { Kind::I64 } else { Kind::I32 },
            Share::Apart(..) => Kind::I64,
        };
        let bytes = of.bytes();
        let IrTy::Wide { n: lanes, .. } = self.f.vreg_types[total] else { unreachable!("a row's type") };
        let (mut n, mut row) = (lanes as usize, total);
        while n * bytes > 16 {
            let ty = IrTy::Wide { of, n: n as u8 };
            n /= 2;
            let half = IrTy::Wide { of, n: n as u8 };
            let [a, b] = [0, 1].map(|k| {
                let dst = new_value(self.f, half);
                out.push(Instr::Math { dst, op: MathOp::Half(k), args: [row; 3], ty });
                dst
            });
            row = self.put(k, s, a, b, out);
        }
        // The upper half of what is left put to the lower, until there is one.
        let ty = IrTy::Wide { of, n: n as u8 };
        while n > 1 {
            n /= 2;
            let upper = new_value(self.f, ty);
            out.push(Instr::Math { dst: upper, op: MathOp::Past((n * bytes) as u8), args: [row; 3], ty });
            row = self.put(k, s, row, upper, out);
        }
        let sum = new_value(self.f, of.one().1);
        out.push(Instr::Math { dst: sum, op: MathOp::Item(0), args: [row; 3], ty });
        if bytes == 8 || of.is_float() {
            return sum;
        }
        // Of an item only the bits it has in the row are anything.
        let dst = new_value(self.f, IrTy::I64);
        out.push(Instr::Trunc { dst, src: sum, size: of.one().0, signed: of.is_signed() });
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
    fn loaded(&mut self, x: Id, p: usize, kind: Kind) -> Option<VReg> {
        let (size, ty) = (self.turn.places[p].size, self.ty(kind));
        if self.turn.places[p].at.turn == 0 {
            let addr = self.sum(&self.turn.places[p].at.clone());
            let one = new_value(self.f, kind.one().1);
            self.once.push(Instr::Load { dst: one, addr, size, signed: kind.is_signed() });
            return Some(self.everywhere(x, one, kind));
        }
        if let Some(pair) = self.turn.places[p].pair {
            return Some(self.of_pair(pair, kind));
        }
        let mask = if self.turn.places[p].masked { Some(self.mask(self.turn.places[p].when?, kind.bytes())?) } else { None };
        let addr = if let Some(mask) = mask { self.address_where(p, mask, false) } else { self.address(p) };
        let dst = new_value(self.f, ty);
        self.now.push(match mask {
            Some(mask) => Instr::LoadWhere { dst, addr, mask, bytes: (kind.bytes() * self.n) as u8 },
            None => Instr::Load { dst, addr, size: ty.row_size(), signed: false },
        });
        if self.turn.places[p].down() {
            return Some(self.math(MathOp::Turned, [dst; 3], ty));
        }
        Some(dst)
    }

    /// The lowest `bytes` bytes of the whole number `x`, a row of numbers with a sign: worked out in lanes as
    /// narrow, or in the narrowest that it can be worked out in and made narrow.
    fn whole(&mut self, x: Id, bytes: usize) -> Option<VReg> {
        if !self.fits(bytes) || self.refused.contains(&(x, bytes)) {
            return None;
        }
        let kind = signed_kind(bytes);
        for wide in [1, 2, 4, 8] {
            if wide < bytes || wide > bytes && self.firm || !self.fits(wide) {
                continue;
            }
            let v = self.or_nothing(|rows| if wide == bytes { rows.whole_in(x, bytes) } else { rows.narrowed(x, wide, kind) });
            if v.is_some() {
                return v;
            }
        }
        if !self.firm {
            self.refused.push((x, bytes));
        }
        None
    }

    /// `whole`, in the lanes that it is least to do in: all of it in some lanes and made narrow at the end may be less
    /// than each number of it made narrow.
    fn whole_root(&mut self, x: Id, bytes: usize) -> Option<VReg> {
        let from = [self.now.len(), self.made.len(), self.going.len(), self.begun.len(), self.taken_in];
        let v = self.whole(x, bytes)?;
        let narrows = |i: &&Instr| matches!(i, Instr::Math { op: MathOp::Narrow | MathOp::Pack, .. });
        if self.now[from[0]..].iter().filter(narrows).count() < 2 {
            return Some(v);
        }
        let done = self.take_off(from);
        let mut best = (cost(&done.now), bytes);
        let kind = signed_kind(bytes);
        for wide in [2, 4, 8] {
            if wide <= bytes || !self.fits(wide) {
                continue;
            }
            self.firm = true;
            let v = self.or_nothing(|rows| rows.narrowed(x, wide, kind));
            self.firm = false;
            if v.is_some() {
                let c = cost(&self.take_off(from).now);
                if c < best.0 {
                    best = (c, wide);
                }
            }
        }
        if best.1 == bytes {
            self.now.extend(done.now);
            self.made.extend(done.made);
            self.going.extend(done.going);
            self.begun.extend(done.begun);
            self.taken_in += done.taken_in;
            return Some(v);
        }
        self.firm = true;
        let v = self.narrowed(x, best.1, kind);
        self.firm = false;
        v
    }

    /// Take off what has been worked out from there on. (What is done once before the rows may stay: what nothing
    /// asks for goes.)
    fn take_off(&mut self, [now, made, going, begun, taken_in]: [usize; 5]) -> Done {
        self.placed.clear();
        let taken = self.taken_in - taken_in;
        self.taken_in = taken_in;
        Done { now: self.now.split_off(now), made: self.made.split_off(made), going: self.going.split_off(going), begun: self.begun.split_off(begun), taken_in: taken }
    }

    /// What `go` gives; where that is nothing, nothing is left of what it began.
    fn or_nothing(&mut self, go: impl FnOnce(&mut Self) -> Option<VReg>) -> Option<VReg> {
        let had = [&self.once, &self.now, &self.begun].map(Vec::len);
        let (same, held, made, placed, going, spare, taken_in) = (self.same.len(), self.held.len(), self.made.len(), self.placed.len(), self.going.len(), self.spare, self.taken_in);
        let v = go(self);
        if v.is_none() {
            for (list, len) in [&mut self.once, &mut self.now, &mut self.begun].into_iter().zip(had) {
                list.truncate(len);
            }
            self.same.truncate(same);
            self.held.truncate(held);
            self.made.truncate(made);
            self.placed.truncate(placed);
            self.going.truncate(going);
            self.spare = spare;
            self.taken_in = taken_in;
        }
        v
    }

    /// `x` worked out in lanes `wide` bytes wide and then made as narrow as `kind`.
    fn narrowed(&mut self, x: Id, wide: usize, kind: Kind) -> Option<VReg> {
        // One that is kept within what the narrow lanes hold is so kept by the instruction that makes them.
        if wide <= 4 {
            for of in [kind, unsigned_kind(kind.bytes())] {
                let kept = self.kept_within(x, of);
                if !holds(signed_kind(wide), self.turn.range(kept)) || kept == x && !holds(of, self.turn.range(x)) {
                    continue;
                }
                let v = self.whole_in(kept, wide)?;
                let v = self.math(MathOp::Pack, [v; 3], self.ty(of));
                let v = self.made_as(v, kind);
                self.made.push(((x, kind), v));
                return Some(v);
            }
        }
        let v = self.whole_in(x, wide)?;
        let v = self.math(MathOp::Narrow, [v; 3], self.ty(kind));
        self.made.push(((x, kind), v));
        Some(v)
    }

    /// `x`, or what it is the nearest to in `kind`: `math.clamp(y, -128, 127)`.
    fn kept_within(&self, x: Id, kind: Kind) -> Id {
        let bits = 8 * kind.bytes() as u32;
        let (least, most) = if kind.is_signed() { (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) } else { (0, (1i64 << bits) - 1) };
        let (n, below, above, _) = self.kept(x, kind, (least, most));
        // What is left has to need no more than was seen.
        let r = self.turn.range(n);
        if (below || r.0 >= least as i128) && (above || r.1 <= most as i128) { n } else { x }
    }

    /// What `x` is where it is from `least` to `most`, and whether it is `least` where that is below them and
    /// `most` where it is above; and whether something was cut on the way to as many bytes as `kind` has, which
    /// changes nothing from `least` to `most`.
    fn kept(&self, x: Id, kind: Kind, (least, most): (i64, i64)) -> (Id, bool, bool, bool) {
        let mut x = self.turn.plain(x);
        let mut cut = false;
        while let Node::Cut { x: of, size, .. } = self.turn.nodes[x]
            && mem_size_bytes(size) as usize == kind.bytes()
        {
            (x, cut) = (self.turn.plain(of), true);
        }
        let is = |n: Id, v: i64| matches!(&self.turn.nodes[n], Node::Sum(s) if s.constant() == Some(v));
        let whole = (x, false, false, cut);
        let Node::Choice { cond, yes, no } = self.turn.nodes[x] else { return whole };
        let Node::Bin { op, l, r, ty: IrTy::I64, signed: true } = self.turn.nodes[cond] else { return whole };
        let [l, r, yes, no] = [l, r, yes, no].map(|n| self.turn.plain(n));
        let mut lesser = match op {
            BinaryOp::Lt | BinaryOp::Le => true,
            BinaryOp::Gt | BinaryOp::Ge => false,
            _ => return whole,
        };
        let (mut of, mut end) = (l, r);
        if !is(end, least) && !is(end, most) {
            (of, end) = (r, l);
            lesser = !lesser;
        }
        let low = is(end, least);
        if !low && !is(end, most) {
            return whole;
        }
        // Below the least it is that, or above the most.
        let (other, given) = if low == lesser { (no, yes) } else { (yes, no) };
        if !is(given, if low { least } else { most }) {
            return whole;
        }
        let (n, below, above, was_cut) = self.kept(other, kind, (least, most));
        if of != n && (of != other || was_cut) {
            return whole;
        }
        (n, below || low, above || !low, cut || was_cut)
    }

    /// What there is one instruction for in lanes of one byte or two, though it is written in wider ones: half of
    /// `a + b + 1`, `a + b` and `a - b` kept within what the lanes hold, and the high half of `a * b`.
    fn small(&mut self, x: Id, bytes: usize) -> Option<VReg> {
        let number = |t: &Turn, n: Id| if let Node::Sum(s) = &t.nodes[n] { s.constant() } else { None };
        let [signed, unsigned] = [signed_kind(bytes), unsigned_kind(bytes)];
        let t = &*self.turn;
        let both = |l: Id, r: Id, kind: Kind| holds(kind, t.range(l)) && holds(kind, t.range(r));
        let (op, l, r, kind, by) = match t.nodes[x] {
            Node::Shift { up: false, x: m, by, .. } => match t.nodes[t.plain(m)] {
                Node::Bin { op: BinaryOp::Add, l: sum, r: one, ty: IrTy::I64, .. } if by == 1 && number(t, one) == Some(1) => {
                    let Node::Bin { op: BinaryOp::Add, l, r, ty: IrTy::I64, .. } = t.nodes[t.plain(sum)] else { return None };
                    both(l, r, unsigned).then_some((MathOp::Average, l, r, unsigned, 0))?
                }
                Node::Bin { op: BinaryOp::Add, l: product, r: half, ty: IrTy::I64, .. } if by == 15 && bytes == 2 && number(t, half) == Some(0x4000) => {
                    let Node::Bin { op: BinaryOp::Mul, l, r, ty: IrTy::I64, .. } = t.nodes[t.plain(product)] else { return None };
                    both(l, r, signed).then_some((MathOp::HighRound, l, r, signed, 0))?
                }
                Node::Bin { op: BinaryOp::Mul, l, r, ty: IrTy::I64, .. } if (16..32).contains(&by) && bytes == 2 => {
                    let kind = [signed, unsigned].into_iter().find(|&k| both(l, r, k))?;
                    (MathOp::High, l, r, kind, by - 16)
                }
                _ => return None,
            },
            Node::Choice { .. } => [signed, unsigned].into_iter().find_map(|kind| {
                let kept = self.kept_within(x, kind);
                match t.nodes[kept] {
                    Node::Bin { op: op @ (BinaryOp::Add | BinaryOp::Sub), l, r, ty: IrTy::I64, .. } if kept != x && both(l, r, kind) => Some((MathOp::Near(op), l, r, kind, 0)),
                    _ => None,
                }
            })?,
            _ => return None,
        };
        let (a, b) = (self.exact(l, kind)?, self.exact(r, kind)?);
        let v = self.math(op, [a, b, a], self.ty(kind));
        Some(if by > 0 { self.math(MathOp::DownBy(by), [v; 3], self.ty(kind)) } else { v })
    }

    /// The same in lanes no wider.
    fn whole_in(&mut self, x: Id, bytes: usize) -> Option<VReg> {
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
        if bytes <= 2
            && let Some(v) = self.small(x, bytes)
        {
            let v = self.made_as(v, kind);
            self.made.push(((x, kind), v));
            return Some(v);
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
                let v = self.loaded(x, place, if size == bytes { kind } else { held })?;
                if size == bytes { v } else { self.math(MathOp::Extend, [v; 3], row) }
            }
            Node::Bin { op, .. } if compares(op) => {
                let [is, is_not] = [1, 0].map(|n| add_node(&mut self.turn.nodes, Node::Sum(Sum::number(n))));
                let (yes, no) = (self.whole(is, bytes)?, self.whole(is_not, bytes)?);
                self.choose(x, yes, no, bytes, row)?
            }
            // Each by an amount of its own.
            Node::Bin { op: op @ (BinaryOp::Shl | BinaryOp::Shr), l, r, signed, .. } if !matches!(&self.turn.nodes[r], Node::Sum(s) if s.turn == 0) => {
                if bytes < 4 {
                    return None;
                }
                let (v, kind) = if op == BinaryOp::Shl { (self.whole(l, bytes)?, kind) } else { self.moved_down(l, bytes, signed)? };
                if op == BinaryOp::Shr && bytes == 8 && kind.is_signed() {
                    return None;
                }
                let mut by = self.whole(r, bytes)?;
                if !holds_all((0, 63), self.turn.range(r)) {
                    let low = self.same_in_all(Sum::number(63), signed_kind(bytes));
                    by = self.row_of(BinaryOp::BitAnd, by, low, row);
                }
                self.math(if op == BinaryOp::Shl { MathOp::Up } else { MathOp::Down }, [v, by, v], self.ty(kind))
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
            // The upper halves are of a sign and of nothing, so theirs is 0; it is half as much to do.
            Node::Bin { op: BinaryOp::Mul, l, r, .. }
                if bytes == 4 && {
                    let (a, b) = (self.turn.range(l), self.turn.range(r));
                    holds(Kind::I16, a) && holds(Kind::I16, b) && (a.0 >= 0 || b.0 >= 0)
                } =>
            {
                let (a, b) = (self.whole(l, bytes)?, self.whole(r, bytes)?);
                self.math(MathOp::Pairs, [a, b, a], row)
            }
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
                // In lanes as narrow and then made wide, or in these with what is above it taken out.
                if let Some(v) = self.or_nothing(|rows| rows.whole_in(of, size)) {
                    let v = self.made_as(v, held);
                    self.math(MathOp::Extend, [v; 3], row)
                } else if signed && bytes == 8 {
                    let v = self.whole(of, size)?;
                    let v = self.made_as(v, held);
                    self.math(MathOp::Extend, [v; 3], row)
                } else {
                    let v = self.whole(of, bytes)?;
                    if signed {
                        let by = 8 * (bytes - size) as u8;
                        let up = self.math(MathOp::UpBy(by), [v; 3], row);
                        self.math(MathOp::DownBy(by), [up; 3], row)
                    } else {
                        let low = self.same_in_all(Sum::number((1i64 << (8 * size)) - 1), kind);
                        self.row_of(BinaryOp::BitAnd, v, low, row)
                    }
                }
            }
            Node::ToWhole { x, size, signed, single } if (signed && size == MemSize::B4 || matches!(size, MemSize::B1 | MemSize::B2)) && bytes >= mem_size_bytes(size) as usize => {
                if !self.fits(4) {
                    return None;
                }
                let v = self.real(x, single)?;
                let mut v = self.math(MathOp::Whole, [v; 3], self.ty(Kind::I32));
                // (Out of range there is out of it here.)
                if size != MemSize::B4 {
                    let size = mem_size_bytes(size) as usize;
                    let to = self.ty(if signed { signed_kind(size) } else { unsigned_kind(size) });
                    v = self.math(MathOp::Pack, [v; 3], to);
                }
                self.made_as(v, kind)
            }
            Node::Choice { cond, yes, no } => {
                if self.none_else(cond, yes) && matches!(&self.turn.nodes[no], Node::Sum(s) if s.constant() == Some(0)) {
                    return self.whole(yes, bytes);
                }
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
            Node::Loaded { place, .. } if self.fits(kind.bytes()) && mem_size_bytes(self.turn.places[place].size) as usize == kind.bytes() => self.loaded(x, place, kind)?,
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

    /// `x` is read where `cond` holds alone, and is 0 in the other lanes.
    fn none_else(&self, cond: Id, x: Id) -> bool {
        matches!(self.turn.nodes[self.turn.plain(x)], Node::Loaded { place, .. } if self.turn.places[place].masked && self.turn.places[place].when == Some(cond))
    }

    /// The whole number that is in every lane of `v`, where it is known.
    fn splat_of(&self, v: VReg) -> Option<i64> {
        let src = self.once.iter().find_map(|i| if let Instr::Splat { dst, src, ty } = *i && dst == v && ty.single().is_none() { Some(src) } else { None })?;
        self.once.iter().find_map(|i| if let Instr::ConstInt { dst, val } = *i && dst == src { Some(val) } else { None })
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
                match (self.splat_of(yes), self.splat_of(no)) {
                    (Some(-1), Some(0)) => return Some(self.math(MathOp::Where(op), [l, r, l], row)),
                    (_, Some(0)) => return Some(self.math(MathOp::Keep(op), [l, r, yes], row)),
                    _ => {}
                }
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

    /// The answers of `x`, a bit for each lane; `had` are those worked out already.
    fn bits(&mut self, x: Id, had: &mut HashMap<Id, VReg>) -> Option<VReg> {
        if let Some(&v) = had.get(&x) {
            return Some(v);
        }
        let v = self.bits_of(x, had)?;
        had.insert(x, v);
        Some(v)
    }

    fn bits_of(&mut self, x: Id, had: &mut HashMap<Id, VReg>) -> Option<VReg> {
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
                let (l, r) = (self.bits(l, had)?, self.bits(r, had)?);
                self.whole_number(op, l, r)
            }
            Node::Un { op: UnaryOp::Not, x, .. } => {
                let (v, all) = (self.bits(x, had)?, self.constant(all));
                self.whole_number(BinaryOp::BitXor, v, all)
            }
            Node::Choice { cond, yes, no } if self.turn.is_answer(x) => {
                let number = |t: &Turn, n: Id| if let Node::Sum(s) = &t.nodes[n] { s.constant() } else { None };
                let (known_yes, known_no) = (number(self.turn, yes), number(self.turn, no));
                let c = self.bits(cond, had)?;
                let not = |r: &mut Self| {
                    let all = r.constant(all);
                    r.whole_number(BinaryOp::BitXor, c, all)
                };
                match (known_yes, known_no) {
                    (_, Some(0)) => {
                        let yes = self.bits(yes, had)?;
                        self.whole_number(BinaryOp::BitAnd, c, yes)
                    }
                    (Some(1), _) => {
                        let no = self.bits(no, had)?;
                        self.whole_number(BinaryOp::BitOr, c, no)
                    }
                    (Some(0), _) => {
                        let (not, no) = (not(self), self.bits(no, had)?);
                        self.whole_number(BinaryOp::BitAnd, not, no)
                    }
                    _ => {
                        let (not, yes, no) = (not(self), self.bits(yes, had)?, self.bits(no, had)?);
                        let (a, b) = (self.whole_number(BinaryOp::BitAnd, c, yes), self.whole_number(BinaryOp::BitAnd, not, no));
                        self.whole_number(BinaryOp::BitOr, a, b)
                    }
                }
            }
            Node::Carried(_) => return None,
            _ => {
                let x = self.asked(x);
                return self.bits(x, had);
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
            Node::Loaded { place, .. } if self.turn.places[place].size == kind.one().0 => self.loaded(x, place, kind)?,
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
            Node::Narrowed(x) if single => {
                let v = self.real(x, false)?;
                self.math(MathOp::Single, [v; 3], row)
            }
            Node::Widened(x) if !single => {
                let v = self.real(x, true)?;
                self.math(MathOp::Widen, [v; 3], row)
            }
            Node::Choice { cond, yes, no } => {
                if self.none_else(cond, yes) && matches!(self.turn.nodes[no], Node::Real { bits: 0, .. }) {
                    return self.real(yes, single);
                }
                let (yes, no) = (self.real(yes, single)?, self.real(no, single)?);
                self.choose(cond, yes, no, kind.bytes(), row)?
            }
            _ => return None,
        };
        self.made.push(((x, kind), v));
        Some(v)
    }
}
