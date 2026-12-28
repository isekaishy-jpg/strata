//! A loop over records that counts only to find them goes by their addresses instead.
//!
//! `loop i in 0..n { sum += a[i].x }` multiplies `i` by the size of a record every turn, where that is
//! not one the processor multiplies by in an address. Here the address is stepped from one record to
//! the next, and the loop ends where it comes to the end of the last: the count is gone, and the start
//! of each array and the number of turns are not needed inside.
//!
//! The question whether there is a turn at all is asked before the loop as it was written. From there
//! on the number of turns is a number without a sign, and an address that is stepped that many times
//! is at the end then and not before: to be there sooner it would have to go round all numbers of 64 bits
//! (`ROUND`).

use crate::quick::{HashMap, HashSet};

use crate::ast::BinaryOp;
use crate::codegen::emit::{for_each_term_use, for_each_use};
use crate::few::Few;
use crate::ir::{BlockId, Instr, IrFn, IrTy, Terminator, VReg};
use crate::opt::{DomTree, count_defs, instr_def_any, reachable_preds_and_doms};

/// The most addresses stepped in one loop.
const MOST: usize = 4;

/// The most times 2 goes into a size. Steps of 2^k come back to where they began after 2^(64-k), and what
/// looks like an address may be a number that nothing is read by: `i << 30` is the same again after 2^34
/// turns, which are some seconds (BUG 903). 2^56 turns are half a year.
const ROUND: u32 = 8;

/// A loop that counts for nothing else.
struct Counted {
    before: BlockId,
    body: BlockId,
    after: BlockId,
    /// The block that goes back to the question, with the count stepped in it.
    last: BlockId,
    /// Where the question was asked: `count < limit`.
    test: Instr,
    count: VReg,
    limit: VReg,
    size: i64,
    /// What each address is worked out from, and the values that are such an address.
    starts: Vec<(VReg, Vec<VReg>)>,
    /// What is gone with the count: its steps and its multiples.
    gone: HashSet<VReg>,
}

/// Step the addresses of each such loop of `f`: whether there was any.
pub(crate) fn step_addresses(f: &mut IrFn) -> bool {
    let mut any = false;
    let mut tried: HashSet<BlockId> = HashSet::default();
    loop {
        let (preds, doms) = reachable_preds_and_doms(f);
        let found = (1..f.blocks.len()).filter(|h| doms.reachable(*h) && !tried.contains(h)).find_map(|h| {
            let mut inside: Vec<BlockId> = vec![h];
            let mut left: Vec<BlockId> = preds[h].iter().copied().filter(|&p| doms.dominates(h, p)).collect();
            while let Some(b) = left.pop() {
                if !inside.contains(&b) {
                    inside.push(b);
                    left.extend(&preds[b]);
                }
            }
            (inside.len() > 1).then(|| counted(f, h, &inside, &preds, &doms)).flatten().map(|c| (h, c))
        });
        let Some((h, c)) = found else { return any };
        tried.insert(h);
        step(f, h, c);
        any = true;
    }
}

/// The loop headed by `h` of the blocks `inside`, if its count is for nothing but addresses.
fn counted(f: &IrFn, h: BlockId, inside: &[BlockId], preds: &[Few], doms: &DomTree) -> Option<Counted> {
    let Terminator::Branch { cond, then_bb: body, else_bb: after } = f.blocks[h].term else { return None };
    if !inside.contains(&body) || body == h || inside.contains(&after) {
        return None;
    }
    let &[a, b] = &preds[h][..] else { return None };
    let (before, last) = if inside.contains(&a) { (b, a) } else { (a, b) };
    let goes = |b: BlockId| matches!(f.blocks[b].term, Terminator::Jump(t) if t == h);
    if inside.contains(&before) || !inside.contains(&last) || last == h || !goes(before) || !goes(last) {
        return None;
    }
    let mut asks = f.blocks[h].instrs.iter().filter(|i| !i.is_mark());
    let test = asks.next()?.clone();
    let Instr::BinOp { dst, op: BinaryOp::Lt, lhs: count, rhs: limit, ty: IrTy::I64, .. } = test else { return None };
    if dst != cond || asks.next().is_some() {
        return None;
    }
    let defs = count_defs(f);
    if defs[dst] != 1 || defs[count] != 2 {
        return None;
    }
    // Each time the loop is come to, the count has been set since it was last left. One that goes on from
    // where it was, as a place in a list does that two loops go through together, is read again by the
    // question itself (BUG 697).
    let sets = |b: BlockId| f.blocks[b].instrs.iter().any(|i| instr_def_any(i) == Some(count));
    let mut ways = vec![before];
    let mut at = 0;
    while at < ways.len() {
        let b = ways[at];
        at += 1;
        if sets(b) {
            continue;
        }
        for &p in &preds[b] {
            if inside.contains(&p) {
                return None;
            }
            if !ways.contains(&p) {
                ways.push(p);
            }
        }
    }
    let within = || inside.iter().flat_map(|&b| &f.blocks[b].instrs);
    let made: HashMap<VReg, &Instr> = within().filter_map(|i| instr_def_any(i).map(|d| (d, i))).collect();
    // The count is stepped by 1 in the last block, at once or by way of a copy.
    let mut gone: HashSet<VReg> = HashSet::from_iter([count]);
    let stepped = match *made.get(&count)? {
        Instr::AddImm { src, imm: 1, .. } if *src == count => true,
        Instr::Copy { src, .. } => {
            gone.insert(*src);
            defs[*src] == 1 && matches!(made.get(src), Some(Instr::AddImm { src, imm: 1, .. }) if *src == count)
        }
        _ => false,
    };
    if !stepped || made.contains_key(&limit) || !f.blocks[last].instrs.iter().any(|i| instr_def_any(i) == Some(count)) {
        return None;
    }
    // Its multiples, all by one size that an address cannot multiply by.
    let mut size = None;
    let mut multiples: HashSet<VReg> = HashSet::default();
    for i in within() {
        let (dst, by) = match *i {
            Instr::MulImm { dst, src, imm } if src == count && imm > 0 && imm.trailing_zeros() <= ROUND => (dst, imm as i64),
            Instr::ShlImm { dst, src, shift } if src == count && (4..=ROUND).contains(&(shift as u32)) => (dst, 1 << shift),
            _ => continue,
        };
        if defs[dst] != 1 || matches!(by, 1 | 2 | 4 | 8) || size.is_some_and(|s| s != by) {
            return None;
        }
        size = Some(by);
        multiples.insert(dst);
    }
    let size = size?;
    let mut starts: Vec<(VReg, Vec<VReg>)> = Vec::new();
    for i in within() {
        let Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } = *i else { continue };
        // (A sum of the count itself is a use of it like any other.)
        let start = match (multiples.contains(&lhs), multiples.contains(&rhs)) {
            (true, false) => rhs,
            (false, true) => lhs,
            _ => continue,
        };
        if defs[dst] != 1 || made.contains_key(&start) {
            return None;
        }
        match starts.iter_mut().find(|s| s.0 == start) {
            Some(s) => s.1.push(dst),
            None => starts.push((start, vec![dst])),
        }
    }
    gone.extend(&multiples);
    let addresses: HashSet<VReg> = starts.iter().flat_map(|s| s.1.iter().copied()).collect();
    if starts.is_empty() || starts.len() > MOST {
        return None;
    }
    // Nothing else reads what is gone, the question apart, and nothing after the loop an address. Nor is
    // an address read before it is worked out, as one kept from the turn before.
    let places = || f.blocks.iter().flat_map(|b| b.instrs.iter().enumerate().map(move |(at, i)| ((b.id, at), i)));
    let worked_out: HashMap<VReg, (BlockId, usize)> = places().filter_map(|(at, i)| instr_def_any(i).filter(|d| addresses.contains(d) || multiples.contains(d)).map(|d| (d, at))).collect();
    let is_there = |at: (BlockId, usize), u: VReg| worked_out.get(&u).is_none_or(|&made| if made.0 == at.0 { made.1 < at.1 } else { doms.dominates(made.0, at.0) });
    let mut only = true;
    for b in &f.blocks {
        let within = inside.contains(&b.id);
        for (at, i) in b.instrs.iter().enumerate() {
            let own = within && instr_def_any(i).is_some_and(|d| gone.contains(&d) || addresses.contains(&d) || d == dst);
            for_each_use(i, |u| only &= u != dst && (own || !gone.contains(&u)) && (within || !addresses.contains(&u)) && is_there((b.id, at), u));
        }
        for_each_term_use(&b.term, |u| only &= !(gone.contains(&u) || addresses.contains(&u) && !within || u == dst && b.id != h) && is_there((b.id, b.instrs.len()), u));
    }
    // The addresses are stepped at the end of the last block: none is worked out in it from a count that
    // has been stepped (BUG 486).
    let end = &f.blocks[last].instrs;
    let steps = end.iter().position(|i| instr_def_any(i) == Some(count))?;
    only &= !end[steps..].iter().any(|i| instr_def_any(i).is_some_and(|d| multiples.contains(&d)));
    only.then_some(Counted { before, body, after, last, test, count, limit, size, starts, gone })
}

fn step(f: &mut IrFn, h: BlockId, c: Counted) {
    let set = f.blocks.iter().flat_map(|b| &b.instrs).find(|i| instr_def_any(i) == Some(c.count) && !matches!(i, Instr::AddImm { .. } | Instr::Copy { .. }));
    let known = match set {
        Some(&Instr::ConstInt { val, .. }) => Some(val),
        _ => None,
    };
    let mut fresh = || {
        f.vreg_types.push(IrTy::I64);
        f.vreg_types.len() - 1
    };
    let size = i32::try_from(c.size).expect("a size of less than 2^31");
    // Before the loop: whether there is a turn, the first address of each kind, and the end.
    let turn = fresh();
    let mut asks = c.test.clone();
    let (first, all) = (fresh(), fresh());
    let mut into = vec![Instr::MulImm { dst: all, src: c.limit, imm: size }];
    // Most counts begin at a number that is known, and most of those at 0.
    let begins = known.filter(|k| k.checked_mul(c.size).is_some());
    match begins {
        Some(val) => {
            let from = fresh();
            into.push(Instr::ConstInt { dst: from, val });
            // The other way round, a comparison has its constant written into it.
            if let Instr::BinOp { op, lhs, rhs, .. } = &mut asks {
                (*op, *lhs, *rhs) = (BinaryOp::Gt, c.limit, from);
            }
        }
        None => into.push(Instr::MulImm { dst: first, src: c.count, imm: size }),
    }
    if let Instr::BinOp { dst, .. } = &mut asks {
        *dst = turn;
    }
    let add = |dst, lhs, rhs| Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, signed: false };
    let mut steps = Vec::new();
    let mut instead: HashMap<VReg, VReg> = HashMap::default();
    let end = fresh();
    for (k, (start, addresses)) in c.starts.iter().enumerate() {
        let (made, at, next) = (fresh(), fresh(), fresh());
        into.push(match begins {
            Some(0) => Instr::Copy { dst: made, src: *start },
            Some(val) => Instr::AddImm { dst: made, src: *start, imm: val * c.size },
            None => add(made, *start, first),
        });
        into.push(Instr::Copy { dst: at, src: made });
        if k == 0 {
            into.push(add(end, *start, all));
        }
        steps.push(Instr::AddImm { dst: next, src: at, imm: c.size });
        steps.push(Instr::Copy { dst: at, src: next });
        instead.extend(addresses.iter().map(|&a| (a, at)));
        if k == 0 {
            // `at` of the first is the one asked about.
            instead.insert(usize::MAX, at);
        }
    }
    into.push(asks);
    let asked = instead.remove(&usize::MAX).expect("there is a first");
    let more = fresh();
    steps.push(Instr::BinOp { dst: more, op: BinaryOp::Ne, lhs: asked, rhs: end, ty: IrTy::I64, signed: false });

    let dropped = |i: &Instr| instr_def_any(i).is_some_and(|d| c.gone.contains(&d) || instead.contains_key(&d));
    let (before, _) = reachable_preds_and_doms(f);
    let mut left = vec![c.last];
    let mut inside: HashSet<BlockId> = HashSet::from_iter([h]);
    while let Some(b) = left.pop() {
        if inside.insert(b) {
            left.extend(&before[b]);
        }
    }
    for &b in &inside {
        f.blocks[b].instrs.retain(|i| !dropped(i));
        for i in &mut f.blocks[b].instrs {
            crate::opt::remap_uses(i, &|v| instead.get(&v).copied().unwrap_or(v));
        }
        if let Terminator::Branch { cond, .. } = &mut f.blocks[b].term {
            *cond = instead.get(cond).copied().unwrap_or(*cond);
        }
    }
    f.blocks[c.before].instrs.extend(into);
    f.blocks[c.before].term = Terminator::Branch { cond: turn, then_bb: c.body, else_bb: c.after };
    f.blocks[c.last].instrs.extend(steps);
    f.blocks[c.last].term = Terminator::Branch { cond: more, then_bb: c.body, else_bb: c.after };
    f.blocks[h].instrs.clear();
    f.blocks[h].term = Terminator::None;
}
