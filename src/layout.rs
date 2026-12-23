//! What comes after what in a function.
//!
//! - `end_at_stops`: nothing comes after a call that does not return.
//! - `join_blocks`: two blocks that are always run together are one.
//! - `go_to_stops`: a function that calls nothing else needs no frame for that.
//! - `lay_out`: the blocks in the order they are written in: each after those that come to it, a loop's
//!   together, and what stops the program after everything else.

use crate::few::Few;
use crate::quick::{BTreeSet, HashMap};

use crate::choices::ways_on;
use crate::inline::Stops;
use crate::ir::{BasicBlock, BlockId, Instr, IrFn, IrProgram, IrTy, TailTarget, Terminator};
use crate::types::FnId;
use crate::opt::{reachable_preds_and_doms, reverse_postorder};

/// Cut every block off after a call that ends the program, or of a function that always does. What was
/// to be read further on is then not kept over the calls that say why the program stops.
pub(crate) fn end_at_stops(prog: &mut IrProgram, stops: &Stops) {
    let mut never_returns = vec![false; prog.functions.len()];
    loop {
        let mut changed = false;
        for f in &mut prog.functions {
            let mut cut = false;
            for b in &mut f.blocks {
                let stop = b.instrs.iter().position(|i| stops.is_one(i) || matches!(i, Instr::Call { fn_id, .. } if never_returns[*fn_id]));
                if let Some(at) = stop
                    && !(at + 1 == b.instrs.len() && matches!(b.term, Terminator::None))
                {
                    b.instrs.truncate(at + 1);
                    b.term = Terminator::None;
                    cut = true;
                }
            }
            if cut {
                crate::opt::empty_unreachable_blocks(f);
            }
            if !never_returns[f.id] && !f.blocks.is_empty() && !f.blocks.iter().any(|b| matches!(b.term, Terminator::Ret(_))) {
                never_returns[f.id] = true;
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// Make one block of two where the one always goes to the other and nothing else does: what is left of
/// an `if` whose choice is made with no branch.
pub(crate) fn join_blocks(f: &mut IrFn) {
    let place: HashMap<BlockId, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let mut into = vec![0; f.blocks.len()];
    into[0] = 1;
    for b in &f.blocks {
        for t in ways_on(&b.term) {
            into[place[&t]] += 1;
        }
    }
    for at in 0..f.blocks.len() {
        while let Terminator::Jump(to) = f.blocks[at].term
            && let to = place[&to]
            && to != at
            && into[to] == 1
        {
            let next = &mut f.blocks[to];
            let (instrs, term) = (std::mem::take(&mut next.instrs), std::mem::replace(&mut next.term, Terminator::None));
            into[to] = 0;
            f.blocks[at].instrs.extend(instrs);
            f.blocks[at].term = term;
        }
    }
}

/// Go to the function that stops the program where it is the only thing `f` calls: with nothing of
/// its own in the frame `f` then needs none. It is not among the calls either, so `panicked`, which
/// writes them, is told of it.
pub(crate) fn go_to_stops(f: &mut IrFn, stops: &[FnId], panicked: Option<FnId>) {
    let stays = |i: &Instr| match i {
        Instr::Call { fn_id, .. } => !stops.contains(fn_id),
        Instr::CallExtern { .. } | Instr::CallIndirect { .. } | Instr::SlotAddr { .. } => true,
        _ => false,
    };
    if f.params.len() > 4 || f.blocks.iter().flat_map(|b| &b.instrs).any(stays) {
        return;
    }
    for b in f.blocks.iter_mut().filter(|b| matches!(b.term, Terminator::None)) {
        if let Some(Instr::Call { .. }) = b.instrs.last()
            && let Some(Instr::Call { fn_id, mut args, .. }) = b.instrs.pop()
        {
            if Some(fn_id) == panicked {
                let from = f.vreg_types.len();
                f.vreg_types.push(IrTy::I64);
                b.instrs.push(Instr::FnAddr { dst: from, fn_id: f.id });
                args[3].0 = from;
            }
            b.term = Terminator::TailCall { target: TailTarget::Direct(fn_id), args };
        }
    }
}

/// Whether a block is the last thing the program does.
fn stops(b: &BasicBlock, all: &[FnId]) -> bool {
    match b.term {
        Terminator::None => !b.instrs.is_empty(),
        Terminator::TailCall { target: TailTarget::Direct(to), .. } => all.contains(&to),
        _ => false,
    }
}

/// Put the blocks of `f` in the order they are to be written in, and number them by it.
pub(crate) fn lay_out(f: &mut IrFn, all_stops: &[FnId]) {
    let n = f.blocks.len();
    if n < 3 {
        return;
    }
    f.blocks.sort_by_key(|b| b.id);
    let next: Vec<Few> = f.blocks.iter().map(|b| ways_on(&b.term)).collect();
    let (before, doms) = reachable_preds_and_doms(f);
    // The loops each block is in, from the one round all the others inward.
    let mut inside: Vec<Vec<BlockId>> = vec![Vec::new(); n];
    for head in reverse_postorder(f) {
        let mut left: Vec<BlockId> = before[head].iter().copied().filter(|&b| doms.dominates(head, b)).collect();
        if left.is_empty() {
            continue;
        }
        inside[head].push(head);
        while let Some(b) = left.pop() {
            if inside[b].last() != Some(&head) {
                inside[b].push(head);
                left.extend(&before[b]);
            }
        }
    }
    // What can only end in a stop.
    let mut ends: Vec<bool> = f.blocks.iter().map(|b| stops(b, all_stops)).collect();
    loop {
        let mut changed = false;
        for b in (0..n).rev() {
            if !ends[b] && !next[b].is_empty() && next[b].iter().all(|&t| ends[t]) {
                ends[b] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut to_come: Vec<usize> = (0..n).map(|b| before[b].iter().filter(|&&p| !doms.dominates(b, p)).count()).collect();
    let mut order: Vec<BlockId> = Vec::with_capacity(n);
    let mut placed = vec![false; n];
    // The blocks that may come next, those that end in a stop apart: under each loop they are in, by
    // its head, and all of them under `ANY`. Loops lie one in another, so a head stands for the loops
    // round it too.
    const ANY: BlockId = usize::MAX;
    let mut ready: HashMap<(bool, BlockId), BTreeSet<BlockId>> = HashMap::default();
    let within = |b: BlockId| inside[b].iter().copied().chain([ANY]);
    let is_ready = |ready: &mut HashMap<(bool, BlockId), BTreeSet<BlockId>>, b: BlockId| {
        for head in within(b) {
            ready.entry((ends[b], head)).or_default().insert(b);
        }
    };
    is_ready(&mut ready, 0);
    loop {
        let last = order.last().copied();
        // In the innermost loop that has begun and is not done; then one that does not stop the
        // program; then where the last one goes with no question; then the first made.
        let round = last.map_or(&[][..], |l| &inside[l][..]);
        let nearest = [false, true].into_iter().flat_map(|ends| round.iter().rev().copied().chain([ANY]).map(move |head| (ends, head)));
        let best = nearest.filter_map(|key| ready.get(&key)).find(|of| !of.is_empty()).and_then(|of| match last.map(|l| &next[l][..]) {
            Some(&[only]) if of.contains(&only) => Some(only),
            _ => of.first().copied(),
        });
        // Where blocks go round with no one of them first, the first made is.
        let Some(b) = best.or_else(|| (0..n).find(|&b| !placed[b] && doms.reachable(b))) else { break };
        for head in within(b) {
            if let Some(of) = ready.get_mut(&(ends[b], head)) {
                of.remove(&b);
            }
        }
        placed[b] = true;
        order.push(b);
        for &t in &next[b] {
            if placed[t] || doms.dominates(t, b) {
                continue;
            }
            to_come[t] = to_come[t].saturating_sub(1);
            if to_come[t] == 0 {
                is_ready(&mut ready, t);
            }
        }
    }
    let mut number = vec![usize::MAX; n];
    for (i, &b) in order.iter().enumerate() {
        number[b] = i;
    }
    let mut blocks: Vec<Option<BasicBlock>> = std::mem::take(&mut f.blocks).into_iter().map(Some).collect();
    f.blocks = order.iter().map(|&b| blocks[b].take().expect("each block has one place")).collect();
    for (i, b) in f.blocks.iter_mut().enumerate() {
        b.id = i;
        match &mut b.term {
            Terminator::Jump(t) => *t = number[*t],
            Terminator::Branch { then_bb, else_bb, .. } => {
                *then_bb = number[*then_bb];
                *else_bb = number[*else_bb];
            }
            Terminator::Switch { targets, default, .. } => {
                for t in targets.iter_mut().chain([default]) {
                    *t = number[*t];
                }
            }
            Terminator::None | Terminator::Ret(_) | Terminator::TailCall { .. } => {}
        }
    }
}
