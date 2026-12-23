//! Loops that look for something, four turns to a question: `loop i < n { if p[i] == x { break }  i += 1 }`
//! asks of each turn whether there is another and whether to leave. Where four are left, the first is asked
//! once for all of them. A loop that is worked as rows (`turns.rs`) is not one of these, since it has no way
//! out but its end.
//!
//! What is written goes before the loop, which does what is left:
//!
//! ```text
//! ask:    last = limit - 3 * step; if last < limit go four else go loop    (it may go past the type's end)
//! four:   if count < last go turn 1 else go loop
//! turn 1: ...; if found go out 1 else go turn 2      turn 2, 3, 4: the same, and back to four
//! out 1:  count = the count of turn 1; go to where the loop goes when it has found it
//! ```

use crate::ast::BinaryOp;
use crate::codegen::emit::{for_each_term_use, for_each_use};
use crate::few::Few;
use crate::ir::*;
use crate::joined::{Before, OUTSIDE};
use crate::opt::{code_len, count_defs, instr_def_any, reachable_preds_and_doms, remap_def_and_slot, remap_uses};
use crate::quick::HashMap;
use crate::wide::new_value;

/// The turns asked about at once.
const TURNS: i64 = 4;
/// The most instructions of a turn, its question and its step among them, and how far one steps at most.
const MOST: usize = 16;
const FARTHEST: i64 = 4096;

/// What the loop is made of.
struct Search {
    header: BlockId,
    /// The block that asks whether to leave, and the one that steps on.
    body: BlockId,
    step: BlockId,
    /// Where it goes when it leaves, and whether the answer has to hold for that.
    out: BlockId,
    leaves_if: bool,
    count: VReg,
    by: i64,
    limit: VReg,
    op: BinaryOp,
    /// What is asked about, worked out from the count.
    asked: VReg,
}

/// Write four turns to a question for each loop of `f` that looks for something: whether there was any.
pub(crate) fn open_searches(f: &mut IrFn) -> bool {
    let asks = |b: &BasicBlock| matches!(b.term, Terminator::Branch { .. });
    if f.blocks.iter().filter(|b| asks(b)).count() < 2 {
        return false;
    }
    let (preds, doms) = reachable_preds_and_doms(f);
    let defs = count_defs(f);
    let mut found: Vec<Search> = (0..f.blocks.len()).filter_map(|h| search_at(f, h, &preds, &defs, &|a, b| doms.dominates(a, b))).collect();
    if found.is_empty() {
        return false;
    }
    // A loop that goes on from where another came to does what that left, which is little.
    let steps = steps(f);
    found.retain(|s| steps.get(&s.count).is_none_or(|at| at.iter().all(|&b| doms.dominates(s.header, b))));
    let found = not_read_after(f, found);
    if found.is_empty() {
        return false;
    }
    let kept = keep_answers(f, &found, &defs);
    let before = found.iter().zip(&kept).map(|(s, kept)| Before { header: s.header, inside: vec![s.body, s.step], blocks: write(f, s, &defs, kept) }).collect();
    // The loop as it was writes them as well, each when it is made: nothing comes between a comparison and
    // the branch that asks it.
    for (s, kept) in found.iter().zip(&kept) {
        let body = &mut f.blocks[s.body].instrs;
        for &(v, var) in kept {
            let at = body.iter().position(|i| instr_def_any(i) == Some(v)).expect("the body makes it");
            body.insert(at + 1, Instr::Copy { dst: var, src: v });
        }
    }
    crate::joined::put_before(f, before);
    true
}

/// The blocks in which each variable is made more by a number.
fn steps(f: &IrFn) -> HashMap<VReg, Few> {
    let mut steps: HashMap<VReg, Few> = HashMap::default();
    for b in &f.blocks {
        let mut more: HashMap<VReg, VReg> = HashMap::default();
        for i in &b.instrs {
            match *i {
                Instr::AddImm { dst, src, .. } => {
                    more.insert(dst, src);
                }
                Instr::Copy { dst, src } if more.get(&src) == Some(&dst) => steps.entry(dst).or_default().push(b.id),
                _ => {}
            }
        }
    }
    steps
}

/// Those of which nothing after the loop reads what its question works out, which has no one turn.
fn not_read_after(f: &IrFn, mut found: Vec<Search>) -> Vec<Search> {
    let mut made: HashMap<VReg, BlockId> = HashMap::default();
    for s in &found {
        made.extend(f.blocks[s.header].instrs.iter().filter_map(instr_def_any).map(|d| (d, s.header)));
    }
    let own: HashMap<BlockId, BlockId> = found.iter().flat_map(|s| [s.header, s.body, s.step].map(|b| (b, s.header))).collect();
    let mut read: Vec<BlockId> = Vec::new();
    for b in &f.blocks {
        let mut note = |v: VReg| read.extend(made.get(&v).filter(|&h| own.get(&b.id) != Some(h)));
        b.instrs.iter().for_each(|i| for_each_use(i, &mut note));
        for_each_term_use(&b.term, &mut note);
    }
    found.retain(|s| !read.contains(&s.header));
    found
}

/// What a turn works out and what comes after its loop reads, as the place of what was found, becomes a
/// variable each turn can write: its two names, for each loop.
fn keep_answers(f: &mut IrFn, found: &[Search], defs: &[usize]) -> Vec<Vec<(VReg, VReg)>> {
    let mut loop_of: HashMap<BlockId, usize> = HashMap::default();
    let mut made: HashMap<VReg, usize> = HashMap::default();
    for (k, s) in found.iter().enumerate() {
        loop_of.extend([s.header, s.body, s.step].map(|b| (b, k)));
        made.extend(f.blocks[s.body].instrs.iter().filter_map(instr_def_any).filter(|&d| defs[d] == 1).map(|d| (d, k)));
    }
    let mut kept: Vec<Vec<(VReg, VReg)>> = vec![Vec::new(); found.len()];
    let mut names: HashMap<VReg, VReg> = HashMap::default();
    for b in 0..f.blocks.len() {
        let mut read = Few::<4>::new();
        let mut note = |v: VReg| {
            if made.get(&v).is_some_and(|k| loop_of.get(&b) != Some(k)) {
                read.push(v);
            }
        };
        f.blocks[b].instrs.iter().for_each(|i| for_each_use(i, &mut note));
        for_each_term_use(&f.blocks[b].term, &mut note);
        for &v in &read {
            names.entry(v).or_insert_with(|| {
                let var = new_value(f, f.vreg_types[v]);
                kept[made[&v]].push((v, var));
                var
            });
        }
        if !read.is_empty() {
            let k = loop_of.get(&b).copied();
            let name = |v: VReg| names.get(&v).copied().filter(|_| k.is_none() || made.get(&v).copied() != k).unwrap_or(v);
            let b = &mut f.blocks[b];
            b.instrs.iter_mut().for_each(|i| remap_uses(i, &name));
            match &mut b.term {
                Terminator::Branch { cond: v, .. } | Terminator::Ret(Some((v, _))) => *v = name(*v),
                _ => {}
            }
        }
    }
    kept
}

fn search_at(f: &IrFn, h: BlockId, preds: &[Few], defs: &[usize], over: &dyn Fn(BlockId, BlockId) -> bool) -> Option<Search> {
    let Terminator::Branch { cond, then_bb: body, else_bb: exit } = f.blocks[h].term else { return None };
    let Terminator::Branch { then_bb, else_bb, .. } = f.blocks[body].term else { return None };
    let back = |b: BlockId| matches!(f.blocks[b].term, Terminator::Jump(t) if t == h) && preds[b][..] == [body];
    let (step, out, leaves_if) = if back(else_bb) { (else_bb, then_bb, true) } else { (then_bb, else_bb, false) };
    let own = [h, body, step];
    if !back(step) || own.contains(&out) || own.contains(&exit) || body == h || preds[body][..] != [h] || preds[h].len() != 2 {
        return None;
    }
    // Come to from one place, which is no part of it.
    if preds[h].iter().any(|&p| p != step && over(h, p)) {
        return None;
    }
    let all = || own.iter().flat_map(|&b| &f.blocks[b].instrs);
    let once = |v: VReg| defs[v] == 1;
    let kept = |v: VReg| !all().any(|i| instr_def_any(i) == Some(v));
    let made = |v: VReg| all().find(|i| instr_def_any(i) == Some(v) && once(v));
    let &Instr::BinOp { op: op @ (BinaryOp::Lt | BinaryOp::Le), lhs: asked, rhs: limit, ty: IrTy::I64, signed: true, .. } = made(cond)? else { return None };
    let count = match made(asked) {
        Some(&Instr::AddImm { src, .. }) => src,
        None => asked,
        _ => return None,
    };
    if once(count) || !kept(limit) || own.iter().map(|&b| code_len(&f.blocks[b].instrs)).sum::<usize>() > MOST {
        return None;
    }
    // Stepped in one place, by the same each turn.
    let mut steps = all().filter(|i| instr_def_any(i) == Some(count));
    let &Instr::Copy { src, .. } = steps.next()? else { return None };
    let &Instr::AddImm { src: from, imm: by, .. } = made(src)? else { return None };
    if steps.next().is_some() || from != count || !(1..=FARTHEST).contains(&by) || !f.blocks[step].instrs.iter().any(|i| instr_def_any(i) == Some(count)) {
        return None;
    }
    let calls = |i: &Instr| matches!(i, Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. });
    if all().any(calls) || !all().any(|i| matches!(i, Instr::Load { .. })) {
        return None;
    }
    // What else is carried from turn to turn is written by copies alone, as the count is.
    if !all().all(|i| matches!(i, Instr::Copy { .. }) || instr_def_any(i).is_none_or(once)) {
        return None;
    }
    Some(Search { header: h, body, step, out, leaves_if, count, by, limit, op, asked })
}

/// The blocks that go before the loop.
fn write(f: &mut IrFn, s: &Search, defs: &[usize], kept: &[(VReg, VReg)]) -> Vec<BasicBlock> {
    let many = TURNS as usize;
    let first = s.header;
    let (four, turn, out) = (first + 1, first + 2, first + 3 + many);
    let the_loop = out + many;
    let whole = |f: &mut IrFn| new_value(f, IrTy::I64);
    let header = f.blocks[s.header].instrs.clone();
    let (body, step) = (f.blocks[s.body].clone(), f.blocks[s.step].instrs.clone());
    let Terminator::Branch { cond: found, .. } = body.term else { unreachable!("`search_at` saw it ask") };

    let (last, more, cond) = (whole(f), whole(f), whole(f));
    let ask = vec![
        Instr::AddImm { dst: last, src: s.limit, imm: -(TURNS - 1) * s.by },
        Instr::BinOp { dst: more, op: BinaryOp::Lt, lhs: last, rhs: s.limit, ty: IrTy::I64, signed: true },
    ];
    let mut any = Vec::new();
    let mut asked = s.count;
    if let Some(&Instr::AddImm { imm, .. }) = header.iter().find(|i| instr_def_any(i) == Some(s.asked)) {
        asked = whole(f);
        any.push(Instr::AddImm { dst: asked, src: s.count, imm });
    }
    any.push(Instr::BinOp { dst: cond, op: s.op, lhs: asked, rhs: last, ty: IrTy::I64, signed: true });
    let mut blocks = vec![
        BasicBlock { id: first, instrs: ask, term: Terminator::Branch { cond: more, then_bb: four, else_bb: the_loop } },
        BasicBlock { id: four, instrs: any, term: Terminator::Branch { cond, then_bb: turn, else_bb: the_loop } },
    ];

    // Each turn begins with the step of the one before, and has names of its own for what is made once.
    let mut outs = Vec::new();
    let mut instrs = Vec::new();
    let mut count = s.count;
    for k in 0..many {
        let mut names: HashMap<VReg, VReg> = HashMap::from_iter([(s.count, count)]);
        for i in header.iter().chain(&body.instrs) {
            // (The answer of the question it need not ask is dropped with what nothing reads.)
            put(f, i, &mut names, defs, &mut instrs);
        }
        let counted = (k > 0).then_some(Instr::Copy { dst: s.count, src: count });
        let leave = counted.into_iter().chain(kept.iter().map(|&(v, var)| Instr::Copy { dst: var, src: names[&v] })).collect();
        outs.push(BasicBlock { id: out + k, instrs: leave, term: Terminator::Jump(OUTSIDE + s.out) });
        let cond = names.get(&found).copied().unwrap_or(found);
        let (then_bb, else_bb) = if s.leaves_if { (out + k, turn + k + 1) } else { (turn + k + 1, out + k) };
        blocks.push(BasicBlock { id: turn + k, instrs: std::mem::take(&mut instrs), term: Terminator::Branch { cond, then_bb, else_bb } });
        count = whole(f);
        instrs.push(Instr::AddImm { dst: count, src: s.count, imm: (k as i64 + 1) * s.by });
        for i in &step {
            if instr_def_any(i) == Some(s.count) {
                names.insert(s.count, count);
            } else {
                put(f, i, &mut names, defs, &mut instrs);
            }
        }
    }
    instrs.push(Instr::Copy { dst: s.count, src: count });
    blocks.push(BasicBlock { id: turn + many, instrs, term: Terminator::Jump(four) });
    blocks.append(&mut outs);
    blocks
}

/// `i` as this turn has it.
fn put(f: &mut IrFn, i: &Instr, names: &mut HashMap<VReg, VReg>, defs: &[usize], out: &mut Vec<Instr>) {
    let mut i = i.clone();
    remap_uses(&mut i, &|v| names.get(&v).copied().unwrap_or(v));
    if let Some(d) = instr_def_any(&i).filter(|&d| defs.get(d) == Some(&1)) {
        let own = new_value(f, f.vreg_types[d]);
        names.insert(d, own);
        remap_def_and_slot(&mut i, &|_| own, 0);
    }
    out.push(i);
}
