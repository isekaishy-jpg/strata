//! What is asked of an answer.
//!
//! A comparison function answers with a number below 0, 0 or one above it, and whoever called it asks
//! one thing of that number: `cmp(a, b) < 0`. Written in, that is two tests, a number made of them, and
//! a third test of the number. Three rules make it the one test it is, each of use elsewhere too:
//!
//! - what is asked of a value that is 1 or 0 is that value, its opposite, or settled (`of_a_truth`);
//! - what is asked where several ways meet, of a number each way has settled, is answered on each way
//!   (`on_the_way`);
//! - two tests of the same two numbers are one, where a comparison does the same (`ask_once`).

use crate::ast::{BinaryOp, UnaryOp};
use crate::choices::is_comparison;
use crate::codegen::emit::{count_uses, for_each_use};
use crate::few::Few;
use crate::ir::{BlockId, Instr, IrFn, IrTy, Terminator, VReg};
use crate::opt::{count_defs, fold_int_binop, instr_def_any, reachable_preds_and_doms, DomTree};
use crate::quick::{HashMap, HashSet};

/// What an operation on a value that is 1 or 0 comes to, the other being a constant, where that is
/// something plainer: `t & 1` is `t`, and a comparison is 1, 0, `t` or its opposite. What is asked of a
/// comparison function's answer comes to this once the function is written in: `cmp(a, b) < 0` asks it
/// of `a > b` where `a < b` was not so.
///
/// `truths` says of each whether it comes of comparisons alone. One that does not is a bit of a number, for
/// which `(x & 1) == 0` is the shortest there is: the processor asks it without making the number.
pub(crate) fn of_a_truth(ins: &Instr, truths: &HashMap<VReg, bool>, consts: &HashMap<VReg, i64>) -> Option<Instr> {
    let Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed } = *ins else { return None };
    if !is_comparison(op) && op != BinaryOp::BitAnd {
        return None;
    }
    let (truth, with, answers) = match (consts.get(&lhs), consts.get(&rhs)) {
        (None, Some(&c)) => (lhs, c, [0, 1].map(|t| fold_int_binop(op, t, c, signed))),
        (Some(&c), None) => (rhs, c, [0, 1].map(|t| fold_int_binop(op, c, t, signed))),
        _ => return None,
    };
    let compared = *truths.get(&truth)?;
    if !compared && with == 0 && matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
        return None;
    }
    match answers {
        [Some(a), Some(b)] if a == b => Some(Instr::ConstInt { dst, val: a }),
        [Some(0), Some(1)] => Some(Instr::Copy { dst, src: truth }),
        [Some(1), Some(0)] => Some(Instr::UnOp { dst, op: UnaryOp::Not, src: truth, ty: IrTy::I64 }),
        _ => None,
    }
}

/// How far back from where ways meet a number is looked for, in blocks.
const BACK: usize = 4;

/// A comparison with a constant, of a number that every way to its block has settled well enough to
/// answer it, is answered on each of those ways: `(cmp(a, b) < 0) as i64` becomes 1 where `a < b` and 0
/// where not, which is then the test itself. The first block of a loop is left as it is, since what
/// unrolls loops knows them by their test.
pub(crate) fn on_the_way(f: &mut IrFn) -> bool {
    let mut defs = count_defs(f);
    f.params.iter().for_each(|&(p, _)| defs[p] += 1);
    let mut constant: HashMap<VReg, i64> = HashMap::default();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::ConstInt { dst, val } = *ins
            && defs[dst] == 1
        {
            constant.insert(dst, val);
        }
    }
    let mut found: Vec<(BlockId, VReg, VReg, Asks)> = Vec::new();
    for (m, b) in f.blocks.iter().enumerate().skip(1) {
        for (k, ins) in b.instrs.iter().enumerate() {
            let Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed } = *ins else { continue };
            if !is_comparison(op) || defs[dst] != 1 {
                continue;
            }
            let (v, with, turned) = match (constant.get(&lhs), constant.get(&rhs)) {
                (None, Some(&c)) => (lhs, c, false),
                (Some(&c), None) => (rhs, c, true),
                _ => continue,
            };
            let Before::Not(v) = before(&b.instrs[..k], v, &constant) else { continue };
            if defs[v] > 1 {
                found.push((m, dst, v, Asks { op, with, turned, signed }));
            }
        }
    }
    if found.is_empty() {
        return false;
    }
    let (preds, tree) = reachable_preds_and_doms(f);
    let mut changed = false;
    for (m, dst, v, asks) in found {
        let Some(k) = f.blocks[m].instrs.iter().position(|i| instr_def_any(i) == Some(dst)) else { continue };
        let mut read = false;
        f.blocks[m].instrs[..k].iter().for_each(|i| for_each_use(i, |u| read |= u == dst));
        if read {
            continue;
        }
        let ways = Ways { f, preds: &preds, tree: &tree, constant: &constant };
        let Some(answers) = ways.settled(m, v, &asks, BACK) else { continue };
        if let [(at, val)] = answers[..]
            && at == m
        {
            f.blocks[m].instrs[k] = Instr::ConstInt { dst, val };
        } else {
            f.blocks[m].instrs.remove(k);
            for (at, val) in answers {
                f.blocks[at].instrs.push(Instr::ConstInt { dst, val });
            }
        }
        changed = true;
    }
    changed
}

/// A comparison of a number with a constant, which is on the left where they are `turned` round.
struct Asks {
    op: BinaryOp,
    with: i64,
    turned: bool,
    signed: bool,
}

impl Asks {
    fn of(&self, v: i64) -> Option<i64> {
        let (a, b) = if self.turned { (self.with, v) } else { (v, self.with) };
        fold_int_binop(self.op, a, b, self.signed)
    }
}

/// What a value is where some instructions end.
enum Before {
    /// This, or a 1 or a 0.
    Is(i64),
    Truth,
    /// What this one was before them, which they do not write.
    Not(VReg),
    Unknown,
}

fn before(code: &[Instr], mut v: VReg, constant: &HashMap<VReg, i64>) -> Before {
    if let Some(&c) = constant.get(&v) {
        return Before::Is(c);
    }
    for ins in code.iter().rev().filter(|i| instr_def_any(i).is_some()) {
        if instr_def_any(ins) != Some(v) {
            continue;
        }
        match *ins {
            Instr::ConstInt { val, .. } => return Before::Is(val),
            Instr::Copy { src, .. } => match constant.get(&src) {
                Some(&c) => return Before::Is(c),
                None => v = src,
            },
            Instr::BinOp { op, ty: IrTy::I64 | IrTy::F32 | IrTy::F64, .. } if is_comparison(op) => return Before::Truth,
            Instr::BinOp { op: BinaryOp::BitAnd, lhs, rhs, ty: IrTy::I64, .. } if [lhs, rhs].iter().any(|v| constant.get(v) == Some(&1)) => {
                return Before::Truth;
            }
            Instr::UnOp { op: UnaryOp::Not, ty: IrTy::I64, .. } => return Before::Truth,
            _ => return Before::Unknown,
        }
    }
    Before::Not(v)
}

struct Ways<'a> {
    f: &'a IrFn,
    preds: &'a [Few],
    tree: &'a DomTree,
    constant: &'a HashMap<VReg, i64>,
}

impl Ways<'_> {
    /// Where what is asked of `v`, as it is where block `m` starts, can be answered and with what: in
    /// `m` itself if every way there answers alike, or at the ends of blocks that lead there alone.
    fn settled(&self, m: BlockId, v: VReg, asks: &Asks, back: usize) -> Option<Vec<(BlockId, i64)>> {
        let preds = &self.preds[m];
        if back == 0 || m == 0 || preds.is_empty() || preds.iter().any(|&p| self.tree.dominates(m, p)) {
            return None;
        }
        let mut answers: Vec<(BlockId, i64)> = Vec::new();
        let mut seen: HashSet<BlockId> = HashSet::default();
        for &p in preds.iter().filter(|&&p| seen.insert(p)) {
            match before(&self.f.blocks[p].instrs, v, self.constant) {
                Before::Is(c) => answers.push((p, asks.of(c)?)),
                Before::Truth => answers.push((p, asks.of(0).filter(|_| asks.of(0) == asks.of(1))?)),
                Before::Not(v) => answers.extend(self.settled(p, v, asks, back - 1)?),
                Before::Unknown => return None,
            }
        }
        if answers.iter().all(|&(_, a)| a == answers[0].1) {
            return Some(vec![(m, answers[0].1)]);
        }
        preds.iter().all(|&p| matches!(self.f.blocks[p].term, Terminator::Jump(_))).then_some(answers)
    }
}

/// How two numbers may stand to each other: less, equal, greater, or not comparable (a NaN).
const LESS: u8 = 1;
const EQUAL: u8 = 2;
const GREATER: u8 = 4;
const APART: u8 = 8;

/// The comparisons, and the ways two numbers may stand for which each holds.
const HOLDS_FOR: [(BinaryOp, u8); 6] = [
    (BinaryOp::Lt, LESS),
    (BinaryOp::Le, LESS | EQUAL),
    (BinaryOp::Gt, GREATER),
    (BinaryOp::Ge, GREATER | EQUAL),
    (BinaryOp::Eq, EQUAL),
    (BinaryOp::Ne, LESS | GREATER | APART),
];

/// Whether going to `a` is going to `b`: they are one block, or each only sets the same constants and
/// goes on to the same place or returns the same.
fn same_place(f: &IrFn, a: BlockId, b: BlockId) -> bool {
    let on = match (&f.blocks[a].term, &f.blocks[b].term) {
        (Terminator::Jump(x), Terminator::Jump(y)) => x == y,
        (Terminator::Ret(x), Terminator::Ret(y)) => x == y,
        _ => false,
    };
    let code = |b: BlockId| f.blocks[b].instrs.iter().filter(|i| !i.is_mark());
    a == b || (on && code(a).all(|i| matches!(i, Instr::ConstInt { .. })) && code(a).eq(code(b)))
}

/// Two tests of the same two numbers, one after the other, that send each way they may stand to one of
/// two places, are one test where a comparison does the same. A comparison function asks `a < b` and
/// then `a > b`; of its answer, `cmp(a, b) > 0` wants only the second.
///
/// The second test's block holds nothing but the test, whose answer nothing else reads. `left` is how
/// many more may be made one: tests that go round in a ring would be for ever.
pub(crate) fn ask_once(f: &mut IrFn, left: &mut usize) -> bool {
    /// The numbers compared, whether as signed, their type, and the ways for which the test holds.
    type Asked = (VReg, VReg, bool, IrTy, u8);
    fn asked(ins: &Instr) -> Option<(VReg, Asked)> {
        let Instr::BinOp { dst, op, lhs, rhs, ty: ty @ (IrTy::I64 | IrTy::F32 | IrTy::F64), signed } = *ins else { return None };
        let holds = HOLDS_FOR.iter().find(|&&(o, _)| o == op)?.1;
        Some((dst, (lhs, rhs, signed, ty, holds)))
    }
    let second: Vec<Option<(Asked, BlockId, BlockId)>> = f
        .blocks
        .iter()
        .map(|b| {
            let Terminator::Branch { cond, then_bb, else_bb } = b.term else { return None };
            let mut code = b.instrs.iter().filter(|i| !i.is_mark());
            let (dst, test) = asked(code.next()?)?;
            (dst == cond && then_bb != else_bb && code.next().is_none()).then_some((test, then_bb, else_bb))
        })
        .collect();
    if *left == 0 || second.iter().all(Option::is_none) {
        return false;
    }
    let reads = count_uses(f);
    let mut changed = false;
    for p in 0..f.blocks.len() {
        let Terminator::Branch { cond, then_bb, else_bb } = f.blocks[p].term else { continue };
        // Both ways alike are no test.
        if same_place(f, then_bb, else_bb) {
            f.blocks[p].term = Terminator::Jump(then_bb);
            changed = true;
            continue;
        }
        let Some(at) = f.blocks[p].instrs.iter().rposition(|i| instr_def_any(i) == Some(cond)) else { continue };
        let Some((_, (a, b, signed, ty, first))) = asked(&f.blocks[p].instrs[at]) else { continue };
        if f.blocks[p].instrs[at..].iter().any(|i| instr_def_any(i).is_some_and(|d| d == a || d == b)) {
            continue;
        }
        let all = if ty == IrTy::I64 { LESS | EQUAL | GREATER } else { LESS | EQUAL | GREATER | APART };
        for (q, x, comes) in [(then_bb, else_bb, first), (else_bb, then_bb, all & !first)] {
            let Some(((c, d, s, t, holds), yes, no)) = second[q] else { continue };
            let Terminator::Branch { cond: again, .. } = f.blocks[q].term else { continue };
            // A test made one in this round has an answer of its own, not counted yet: the next round's.
            if q == p || q == x || t != ty || reads.get(again) != Some(&1) {
                continue;
            }
            // The same two numbers the other way round stand the other way round.
            let holds = if (c, d) == (a, b) {
                holds
            } else if (c, d) == (b, a) {
                (holds & (EQUAL | APART)) | if holds & LESS != 0 { GREATER } else { 0 } | if holds & GREATER != 0 { LESS } else { 0 }
            } else {
                continue;
            };
            // Whether numbers are equal does not ask if they are signed.
            let ordered = |ways: u8| (ways & LESS == 0) != (ways & GREATER == 0);
            if ty == IrTy::I64 && s != signed && ordered(holds) && ordered(first) {
                continue;
            }
            let signed = if ordered(first) { signed } else { s };
            // The ways that lead to the place the first test does not lead to.
            let (y, to_y) = if same_place(f, yes, x) {
                (no, comes & !holds)
            } else if same_place(f, no, x) {
                (yes, comes & holds)
            } else {
                continue;
            };
            let one = |ways: u8| HOLDS_FOR.iter().find(|&&(_, h)| h & all == ways).map(|&(op, _)| op);
            let (op, then_bb, else_bb) = match (one(to_y), one(all & !to_y)) {
                (Some(op), _) => (op, y, x),
                (_, Some(op)) => (op, x, y),
                _ => continue,
            };
            let dst = f.vreg_types.len();
            f.vreg_types.push(IrTy::I64);
            f.blocks[p].instrs.push(Instr::BinOp { dst, op, lhs: a, rhs: b, ty, signed });
            f.blocks[p].term = Terminator::Branch { cond: dst, then_bb, else_bb };
            changed = true;
            *left -= 1;
            break;
        }
        if *left == 0 {
            break;
        }
    }
    changed
}
