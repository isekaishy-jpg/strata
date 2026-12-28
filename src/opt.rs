//! Strata IR Optimization Pass:
//! 1. Constant folding & algebraic simplification (single-assignment vregs)
//! 2. Constant branch folding
//! 3. Iterative Dead Code Elimination (DCE)
//! 4. Unreachable basic block pruning
//! 5. Whole-program pruning of dead functions, unused extern imports and unreferenced
//!    module-level data (tree shaking)
//! 6. Tail calls: self tail calls become loops; other calls in tail position become `jmp`
//! 7. Constant-offset reads of module-level `let` globals become constants
//!
//! **When you change this or the emitter**, what comes after the code you made shorter or longer moves,
//! and a loop can run a fifth slower for where it now is, its own instructions being the same
//! (PERFORMANCE.md, entry 64). Run `python -I tools/measure.py kernels layouts` before and after: a time
//! marked `same code` only moved, and `placed` says how much a place can cost. `pad_before` in
//! `codegen/emit.rs` is what places loops.

use crate::quick::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::ast::{BinaryOp, UnaryOp};
use crate::builtins::Instead;
use crate::choices::{is_comparison, ways_on};
use crate::few::Few;
use crate::ir::*;
use crate::types::{ExternId, FnId, GlobalId};

pub fn optimize_program(prog: &mut IrProgram) {
    // What nothing reaches is dropped before it is optimized, not after: a program that imports a
    // large module and calls a little of it optimizes only that little. Optimizing only takes
    // calls and references away, so what is reachable now is all that can be reachable later.
    prune_unreachable(prog);
    if prog.trace_stop.is_none() {
        name_kept_functions(prog);
        crate::made_for::make(prog);
    }
    crate::inline::walk(prog);
    prune_unreachable(prog);
    let given = crate::given::give_in_registers(prog);
    let release = prog.trace_stop.is_none();
    let pure_calls: Vec<Calls> = prog.functions.iter().map(Calls::of).collect();
    let kept = if release { crate::held::kept_by(prog) } else { Vec::new() };
    let rooms = if release { crate::held::rooms(prog, &kept) } else { Vec::new() };
    each_function(prog, |f, _| {
        // Nothing holds the address of a record that comes back in registers.
        let held = release && crate::held::hold_fields(f, &kept, &rooms[f.id]);
        if given[f.id] || held {
            optimize_fn(f, true, &|id| pure_calls[id]);
        }
        // A value left with one write by this is one the local pass can follow: blocks joined last
        // of all have copies between them still.
        remove_dead_writes(f);
        let defs = count_defs(f);
        crate::once::once(f, &defs, &|id| pure_calls[id] != Calls::Acts);
        // With the copies gone, more is seen to be constant or to do nothing.
        if fold_constants(f, &defs) {
            cfg_simplify_and_jump_thread(f);
        }
        if release && (crate::turns::rows_first(f) | crate::opened::open_searches(f)) {
            let defs = count_defs(f);
            fold_constants(f, &defs);
            cfg_simplify_and_jump_thread(f);
        }
        crate::rows::put_together(f);
        dce_fn(f);
        crate::joined::drop_cuts(f);
        crate::joined::drop_unread_cuts(f);
        crate::joined::join_bytes(f);
        crate::joined::copy_loops(f);
        drop_unread_loads(f);
        dce_fn(f);
        if crate::stepped::step_addresses(f) {
            let defs = count_defs(f);
            fold_constants(f, &defs);
            dce_fn(f);
        }
    });
    form_tail_calls(prog);
    let share = prog.trace_stop.is_none();
    form_switches(prog, share);
    let panicked = prog.panicked;
    each_function(prog, |f, stops| {
        if crate::choices::form_choices(f) {
            // A value written on both ways before is written once now, and may be forwarded. No two
            // comparisons are made one: a choice goes by the one just before it.
            let defs = count_defs(f);
            forward_copies(f, &defs);
            dce_fn(f);
            crate::layout::join_blocks(f);
        }
        // An array's elements worked in one register, where the optimizer has left a group whole, and rows.
        if crate::rows::settle(f) {
            dce_fn(f);
        }
        remainders_of_quotients(f);
        offsets_in_place(f);
        share_addresses(f);
        reads_beside_changes(f, &|id| pure_calls[id] != Calls::Acts);
        reads_beside_spreads(f, &|id| pure_calls[id] != Calls::Acts);
        rows_read_last(f);
        addresses_beside_uses(f);
        constants_before_loads(f);
        crate::joined::pair_products(f);
        and_not(f);
        crate::flags::use_flags(f);
        // The comparisons an addition's carry has taken in.
        dce_fn(f);
        far_constants(f);
        crate::layout::go_to_stops(f, stops, panicked);
        crate::layout::lay_out(f, stops);
    });
}

/// `n / d` and `n % d` in one block are one division: the remainder is `n - n / d * d`, whichever stands first. A division
/// by a constant is a multiplication or two, and any other takes the processor as long as ten of those.
fn remainders_of_quotients(f: &mut IrFn) {
    // The number, what it is divided by (a register, or a constant), and whether they are signed; whether it is what is left.
    let divided = |i: &Instr| match *i {
        // A remainder by a power of two is its low bits.
        Instr::DivImm { divisor, signed, .. } if !signed && (divisor as u64).is_power_of_two() || i32::try_from(divisor).is_err() => None,
        Instr::DivImm { dst, src, divisor, signed, rem } => Some(((src, Err(divisor), signed), dst, rem)),
        Instr::BinOp { dst, op: op @ (BinaryOp::Div | BinaryOp::Mod), lhs, rhs, ty: IrTy::I64, signed } => Some(((lhs, Ok(rhs), signed), dst, op == BinaryOp::Mod)),
        _ => None,
    };
    if !f.blocks.iter().any(|b| b.instrs.iter().filter(|i| divided(i).is_some()).count() > 1) {
        return;
    }
    for b in &mut f.blocks {
        let all: Vec<_> = b.instrs.iter().map(divided).collect();
        // For each remainder with its quotient in the block, where that is: with neither number written between the two,
        // nor the quotient where it stands first.
        let of = |k: usize| -> Option<usize> {
            let (key, _, true) = all[k]? else { return None };
            let same = |at: &usize| matches!(all[*at], Some((other, _, false)) if other == key);
            let kept = |at: usize| {
                let (first, last) = (at.min(k), at.max(k));
                let held = |v: VReg| v == key.0 || key.1 == Ok(v) || at < k && matches!(all[at], Some((_, q, _)) if q == v);
                !b.instrs[first + 1..last].iter().any(|i| instr_def_any(i).is_some_and(held)) && !matches!(all[first], Some((_, to, _)) if to == key.0 || key.1 == Ok(to))
            };
            (0..k).rev().find(same).filter(|at| kept(*at)).or_else(|| (k + 1..all.len()).find(same).filter(|at| kept(*at)))
        };
        let pairs: Vec<Option<usize>> = (0..all.len()).map(of).collect();
        if pairs.iter().all(Option::is_none) {
            continue;
        }
        let old = std::mem::take(&mut b.instrs);
        // A quotient that stands after its remainder is worked out before it, and copied to its place there.
        let mut early: HashMap<usize, VReg> = HashMap::default();
        for (k, mut ins) in old.iter().cloned().enumerate() {
            let mut fresh = || {
                f.vreg_types.push(IrTy::I64);
                f.vreg_types.len() - 1
            };
            let (Some(at), Some(((n, d, _), left, _))) = (pairs[k], all[k]) else {
                if let (Some(&q), Some((_, dst, _))) = (early.get(&k), all[k]) {
                    ins = Instr::Copy { dst, src: q };
                }
                b.instrs.push(ins);
                continue;
            };
            let q = if at < k {
                all[at].expect("a quotient").1
            } else {
                *early.entry(at).or_insert_with(|| {
                    let q = fresh();
                    let mut first = old[at].clone();
                    if let Instr::DivImm { dst, .. } | Instr::BinOp { dst, .. } = &mut first {
                        *dst = q;
                    }
                    b.instrs.push(first);
                    q
                })
            };
            let back = fresh();
            b.instrs.push(match d {
                Ok(d) => Instr::BinOp { dst: back, op: BinaryOp::Mul, lhs: q, rhs: d, ty: IrTy::I64, signed: true },
                Err(d) => Instr::MulImm { dst: back, src: q, imm: d as i32 },
            });
            b.instrs.push(Instr::BinOp { dst: left, op: BinaryOp::Sub, lhs: n, rhs: back, ty: IrTy::I64, signed: true });
        }
    }
}

/// An instruction adds a constant of 32 bits at the most. What adds more, as a place several gigabytes
/// from a pointer is found by, has the constant in a register and adds the two (BUG 710). Last, since
/// more than one pass sums the constants of an address.
fn far_constants(f: &mut IrFn) {
    let far = |i: &Instr| matches!(i, Instr::AddImm { imm, .. } if i32::try_from(*imm).is_err());
    for b in &mut f.blocks {
        if !b.instrs.iter().any(far) {
            continue;
        }
        for mut ins in std::mem::take(&mut b.instrs) {
            if let Instr::AddImm { dst, src, imm } = ins
                && far(&ins)
            {
                f.vreg_types.push(IrTy::I64);
                let by = f.vreg_types.len() - 1;
                b.instrs.push(Instr::ConstInt { dst: by, val: imm });
                ins = Instr::BinOp { dst, op: BinaryOp::Add, lhs: src, rhs: by, ty: IrTy::I64, signed: true };
            }
            b.instrs.push(ins);
        }
    }
}

/// `work` on each function, which looks at no other: shared among the processors.
fn each_function(prog: &mut IrProgram, work: impl Fn(&mut IrFn, &[FnId]) + Sync) {
    let stops = &prog.stops;
    crate::share::each(prog.functions.iter_mut().collect(), |f| f.blocks.iter().map(|b| b.instrs.len()).sum(), |f| work(f, stops));
}

/// The values that only ever go to say where a load or a store is.
pub(crate) fn only_addresses(f: &IrFn) -> Vec<bool> {
    let mut address = vec![true; f.vreg_types.len()];
    loop {
        let mut changed = false;
        for b in &f.blocks {
            for ins in &b.instrs {
                crate::codegen::emit::for_each_use(ins, |u| {
                    let stays = match *ins {
                        Instr::Load { .. } | Instr::WideLoad { .. } | Instr::LoadWhere { .. } => true,
                        Instr::Store { val, .. } | Instr::WideStore { val, .. } | Instr::StoreWhere { val, .. } => val != u,
                        Instr::AddImm { dst, .. } | Instr::ShlImm { dst, .. } | Instr::MulImm { dst, .. } | Instr::Copy { dst, .. } => address[dst],
                        Instr::BinOp { dst, op: BinaryOp::Add, ty: IrTy::I64, .. } => address[dst],
                        _ => false,
                    };
                    changed |= !stays && std::mem::replace(&mut address[u], false);
                });
            }
            crate::codegen::emit::for_each_term_use(&b.term, |u| changed |= std::mem::replace(&mut address[u], false));
        }
        if !changed {
            break;
        }
    }
    address
}

/// In the working out of an address, add constants last: `(i + 1) * 8 + base` is `i * 8 + base + 8`,
/// whatever wraps. The load or store takes the constant in, and `i * 8` is the same for `a[i]` and
/// `a[i + 1]`.
fn constants_outward(f: &mut IrFn, defs: &[usize]) {
    let mut address = only_addresses(f);
    let fits = |v: i64| i32::try_from(v).is_ok();
    for b in 0..f.blocks.len() {
        // `x + c`, by its name, while `x` is what it was.
        let mut sums: HashMap<VReg, (VReg, i64)> = HashMap::default();
        // All that `sums` may be of: most values are none, and are not looked for among them.
        let mut under: HashSet<VReg> = HashSet::default();
        let mut out: Vec<Instr> = Vec::with_capacity(f.blocks[b].instrs.len());
        for mut ins in std::mem::take(&mut f.blocks[b].instrs) {
            let sum = |v: VReg| sums.get(&v).copied();
            // The same with the constant left out, and what it then comes to.
            let moved = match ins {
                Instr::ShlImm { dst, src, shift } if address[dst] => {
                    sum(src).and_then(|(x, c)| Some((Instr::ShlImm { dst: 0, src: x, shift }, dst, c.checked_mul(1i64.checked_shl(shift as u32)?)?)))
                }
                Instr::MulImm { dst, src, imm } if address[dst] => {
                    sum(src).and_then(|(x, c)| Some((Instr::MulImm { dst: 0, src: x, imm }, dst, c.checked_mul(imm as i64)?)))
                }
                Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, signed } if address[dst] => {
                    let of = |lhs, rhs| Instr::BinOp { dst: 0, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, signed };
                    sum(rhs).map(|(x, c)| (of(lhs, x), dst, c)).or_else(|| sum(lhs).map(|(x, c)| (of(x, rhs), dst, c)))
                }
                Instr::AddImm { dst, src, imm } => {
                    if let Some((x, c)) = sum(src).filter(|s| fits(s.1 + imm)) {
                        ins = Instr::AddImm { dst, src: x, imm: c + imm };
                    }
                    None
                }
                _ => None,
            };
            if let Some((mut rest, dst, c)) = moved.filter(|m| fits(m.2)) {
                f.vreg_types.push(IrTy::I64);
                address.push(true);
                let part = f.vreg_types.len() - 1;
                match &mut rest {
                    Instr::ShlImm { dst, .. } | Instr::MulImm { dst, .. } | Instr::BinOp { dst, .. } => *dst = part,
                    _ => unreachable!("made above"),
                }
                out.push(rest);
                ins = Instr::AddImm { dst, src: part, imm: c };
            }
            if let Some(d) = instr_def_any(&ins) {
                if under.remove(&d) {
                    sums.retain(|_, s| s.0 != d);
                }
                sums.remove(&d);
                if let Instr::AddImm { dst, src, imm } = ins
                    && src != dst
                    && defs.get(dst).copied().unwrap_or(1) == 1
                    && fits(imm)
                {
                    under.insert(src);
                    sums.insert(dst, (src, imm));
                }
            }
            out.push(ins);
        }
        f.blocks[b].instrs = out;
    }
}

/// A load or store at a pointer and constants goes by the pointer itself, and takes in what the constants
/// come to: `p + 16 + 4`, moved out of a loop with a dozen like it, would each hold a register there.
fn offsets_in_place(f: &mut IrFn) {
    let defs = count_defs(f);
    // What each sum is of, and where it is made. A sum of a place in the frame is no instruction as it is.
    let mut made: HashMap<VReg, (VReg, i64, BlockId)> = HashMap::default();
    let mut in_frame: HashSet<VReg> = HashSet::default();
    for (b, bb) in f.blocks.iter().enumerate() {
        for ins in &bb.instrs {
            match *ins {
                Instr::AddImm { dst, src, imm } if defs[dst] == 1 && defs[src] == 1 => {
                    made.insert(dst, (src, imm, b));
                }
                Instr::Copy { dst, src } if defs[dst] == 1 && defs[src] == 1 => {
                    made.insert(dst, (src, 0, b));
                }
                Instr::SlotAddr { dst, .. } => {
                    in_frame.insert(dst);
                }
                _ => {}
            }
        }
    }
    let whole = |v: VReg| -> Option<(VReg, i64)> {
        let (mut root, mut sum) = (v, 0i64);
        while let Some(&(src, imm, ..)) = made.get(&root) {
            (root, sum) = (src, sum.checked_add(imm)?);
        }
        (root != v && !in_frame.contains(&root) && i32::try_from(sum).is_ok()).then_some((root, sum))
    };
    if made.is_empty() {
        return;
    }
    // A pointer read for one sum alone gives its register up to it as it is.
    let uses = crate::codegen::emit::count_uses(f);
    let mut tree: Option<DomTree> = None;
    for b in 0..f.blocks.len() {
        let mut k = 0;
        while k < f.blocks[b].instrs.len() {
            let (Instr::Load { addr, .. } | Instr::Store { addr, .. } | Instr::WideLoad { addr, .. } | Instr::WideStore { addr, .. } | Instr::LoadWhere { addr, .. } | Instr::StoreWhere { addr, .. }) = f.blocks[b].instrs[k] else {
                k += 1;
                continue;
            };
            // Made in this block, it is beside its use or is put there. Elsewhere, on every way here.
            if let Some(&(_, _, at)) = made.get(&addr)
                && at != b
                && let Some((root, sum)) = whole(addr)
                && uses[root] > 1
                && tree.get_or_insert_with(|| reachable_preds_and_doms(f).1).dominates(at, b)
            {
                let near = f.vreg_types.len();
                f.vreg_types.push(IrTy::I64);
                match &mut f.blocks[b].instrs[k] {
                    Instr::Load { addr, .. } | Instr::Store { addr, .. } | Instr::WideLoad { addr, .. } | Instr::WideStore { addr, .. } | Instr::LoadWhere { addr, .. } | Instr::StoreWhere { addr, .. } => {
                        *addr = if sum == 0 { root } else { near };
                    }
                    _ => unreachable!("matched above"),
                }
                if sum != 0 {
                    f.blocks[b].instrs.insert(k, Instr::AddImm { dst: near, src: root, imm: sum });
                    k += 1;
                }
            }
            k += 1;
        }
    }
    if tree.is_some() {
        dce_fn(f);
    }
}

/// How many loads and stores of one block an address is worked out for once. For fewer, each takes in
/// the base, the index and what it is shifted by for itself.
const SHARED_BY: usize = 3;

/// Take a sum that several loads and stores of a block go by for one value, where there are enough of
/// them: an address with an index is longer, and on some processors takes an instruction that works
/// on what it loads apart into two.
fn share_addresses(f: &mut IrFn) {
    let address = only_addresses(f);
    let defs = count_defs(f);
    // A sum by what it is of, a shifted index by the index and its shift; and which writing of each
    // value that is.
    type Part = (VReg, u8, u32);
    for bb in &mut f.blocks {
        let mut written: HashMap<VReg, u32> = HashMap::default();
        let mut shifted: HashMap<VReg, Part> = HashMap::default();
        let mut groups: HashMap<(Part, Part), Vec<usize>> = HashMap::default();
        for (k, ins) in bb.instrs.iter().enumerate() {
            let part = |v: VReg| shifted.get(&v).copied().unwrap_or((v, 0, written.get(&v).copied().unwrap_or(0)));
            match *ins {
                Instr::ShlImm { dst, src, shift: shift @ 1..=3 } if defs[dst] == 1 => {
                    let part = (src, shift, written.get(&src).copied().unwrap_or(0));
                    shifted.insert(dst, part);
                }
                Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } if address[dst] && defs[dst] == 1 => {
                    let (a, b) = (part(lhs), part(rhs));
                    groups.entry(if a <= b { (a, b) } else { (b, a) }).or_default().push(k);
                }
                _ => {}
            }
            if let Some(d) = instr_def_any(ins)
                && defs[d] != 1
            {
                *written.entry(d).or_default() += 1;
            }
        }
        for at in groups.into_values().filter(|at| at.len() >= SHARED_BY) {
            let first = instr_def_any(&bb.instrs[at[0]]).expect("a sum");
            for k in &at[1..] {
                let dst = instr_def_any(&bb.instrs[*k]).expect("a sum");
                bb.instrs[*k] = Instr::Copy { dst, src: first };
            }
        }
    }
    let defs = count_defs(f);
    forward_copies(f, &defs);
    dce_fn(f);
}

/// `x += e` reads `x` before it works out `e`. Where nothing in `e` turned out to write memory, put the
/// read just before the sum: it is the same `x`, no register is held through `e`, and the emitter makes
/// the read and the sum one instruction.
fn reads_beside_changes(f: &mut IrFn, only_answers: &dyn Fn(FnId) -> bool) {
    let uses = crate::codegen::emit::count_uses(f);
    let defs = count_defs(f);
    for bb in &mut f.blocks {
        let mut k = 0;
        while k < bb.instrs.len() {
            k += 1;
            let Instr::BinOp { dst: sum, lhs, rhs, .. } = bb.instrs[k - 1] else { continue };
            let to = k - 1;
            let Some(&Instr::Store { addr, val, .. }) = bb.instrs[k..].iter().find(|i| !i.is_mark()) else { continue };
            let read = |v: VReg| {
                let at = bb.instrs[..to].iter().rposition(|i| instr_def_any(i) == Some(v))?;
                let one = uses[v] == 1 && defs[v] == 1 && matches!(bb.instrs[at], Instr::Load { addr: from, .. } if from == addr);
                one.then_some(at)
            };
            let Some(at) = (val == sum).then(|| read(lhs).or_else(|| read(rhs))).flatten() else { continue };
            let stays = |i: &Instr| {
                let writes = match i {
                    Instr::Call { fn_id, .. } => !only_answers(*fn_id),
                    i => crate::joined::writes_memory(i),
                };
                !writes && instr_def_any(i) != Some(addr)
            };
            let between = &bb.instrs[at + 1..to];
            if between.iter().any(|i| !i.is_mark()) && between.iter().all(stays) {
                let ins = bb.instrs.remove(at);
                bb.instrs.insert(to - 1, ins);
            }
        }
    }
}

/// Of two rows of whole numbers whose order says nothing, the one just read goes last, from where the
/// instruction takes it out of memory itself.
fn rows_read_last(f: &mut IrFn) {
    let whole = |ty: IrTy| matches!(ty, IrTy::Wide { of, .. } if !of.is_float());
    for b in &mut f.blocks {
        let mut read = None;
        for i in &mut b.instrs {
            match i {
                Instr::WideOp { op: BinaryOp::Add | BinaryOp::Mul | BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor, lhs, rhs, ty, .. }
                | Instr::WideMask { op: BinaryOp::Eq | BinaryOp::Ne, lhs, rhs, ty, .. }
                    if whole(*ty) && read == Some(*lhs) =>
                {
                    std::mem::swap(lhs, rhs)
                }
                _ => {}
            }
            if !i.is_mark() {
                read = if let Instr::WideLoad { dst, .. } = i { Some(*dst) } else { None };
            }
        }
    }
}

/// A number read to be spread over a row is read just before that, where nothing between the two writes
/// memory: the emitter makes the two one instruction, and no register holds the number until then.
fn reads_beside_spreads(f: &mut IrFn, only_answers: &dyn Fn(FnId) -> bool) {
    let mut counted = None;
    for b in 0..f.blocks.len() {
        for k in 0..f.blocks[b].instrs.len() {
            let Instr::Splat { src, ty, .. } = f.blocks[b].instrs[k] else { continue };
            let (defs, uses) = counted.get_or_insert_with(|| (count_defs(f), crate::codegen::emit::count_uses(f)));
            if ty.single().is_none() || uses[src] != 1 || defs[src] != 1 {
                continue;
            }
            let code = &mut f.blocks[b].instrs;
            let Some(at) = code[..k].iter().rposition(|i| instr_def_any(i) == Some(src)) else { continue };
            let Instr::Load { addr, .. } = code[at] else { continue };
            let stays = |i: &Instr| {
                let writes = match i {
                    Instr::Call { fn_id, .. } => !only_answers(*fn_id),
                    i => crate::joined::writes_memory(i),
                };
                !writes && instr_def_any(i) != Some(addr)
            };
            if code[at + 1..k].iter().any(|i| !i.is_mark()) && code[at + 1..k].iter().all(stays) {
                let ins = code.remove(at);
                code.insert(k - 1, ins);
            }
        }
    }
}

/// `~a & b` as the one instruction that works it out (`andn`), where `~a` is wanted for nothing else:
/// what turned it over is then read by nothing, and goes.
fn and_not(f: &mut IrFn) {
    let (defs, uses) = (count_defs(f), crate::codegen::emit::count_uses(f));
    for bb in &mut f.blocks {
        // What each value turned over in this block is.
        let mut turned: HashMap<VReg, VReg> = HashMap::default();
        for ins in bb.instrs.iter_mut() {
            match *ins {
                Instr::UnOp { dst, op: UnaryOp::BitNot, src, ty: IrTy::I64 } if defs[dst] == 1 && uses[dst] == 1 => {
                    turned.insert(dst, src);
                    continue;
                }
                Instr::BinOp { dst, op: BinaryOp::BitAnd, lhs, rhs, ty: IrTy::I64, .. } => {
                    let found = match (turned.get(&lhs), turned.get(&rhs)) {
                        (Some(&a), _) => Some((a, rhs)),
                        (_, Some(&a)) => Some((a, lhs)),
                        _ => None,
                    };
                    if let Some((a, b)) = found {
                        *ins = Instr::Math { dst, op: MathOp::AndNot, args: [a, b, a], ty: IrTy::I64 };
                    }
                }
                _ => {}
            }
            // One that is written again is not what was turned over.
            if let Some(d) = instr_def_any(ins).filter(|&d| defs[d] > 1) {
                turned.retain(|_, a| *a != d);
            }
        }
    }
}

/// Put the working out of an address just before the one load or store it is for, which then takes it
/// in (`[base + index * 8 + 16]`). A load that was taken for another leaves addresses behind that
/// stand before one another.
fn addresses_beside_uses(f: &mut IrFn) {
    let uses = crate::codegen::emit::count_uses(f);
    let defs = count_defs(f);
    for bb in &mut f.blocks {
        let mut made_at: HashMap<VReg, usize> = HashMap::default();
        let mut k = 0;
        while k < bb.instrs.len() {
            let addr = match bb.instrs[k] {
                Instr::Load { addr, .. } | Instr::WideLoad { addr, .. } | Instr::WideStore { addr, .. } | Instr::LoadWhere { addr, .. } | Instr::StoreWhere { addr, .. } => Some(addr),
                Instr::Store { addr, val, .. } if addr != val => Some(addr),
                _ => None,
            };
            // What makes the address, and what shifts its index: each read once, here.
            let mut to = k;
            let mut wanted = addr;
            while let Some(v) = wanted.take() {
                let Some(&at) = made_at.get(&v) else { break };
                let (a, b) = match bb.instrs[at] {
                    Instr::AddImm { src, .. } => (Some(src), None),
                    Instr::BinOp { op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, .. } => (Some(lhs), Some(rhs)),
                    Instr::ShlImm { src, shift: 1..=3, .. } if to != k => (Some(src), None),
                    _ => break,
                };
                let moves = uses[v] == 1
                    && defs[v] == 1
                    && bb.instrs[at + 1..to].iter().all(|i| instr_def_any(i).is_none_or(|d| Some(d) != a && Some(d) != b));
                if !moves {
                    break;
                }
                if bb.instrs[at + 1..to].iter().any(|i| !i.is_mark()) {
                    let ins = bb.instrs.remove(at);
                    bb.instrs.insert(to - 1, ins);
                    for p in made_at.values_mut() {
                        if *p > at && *p < to {
                            *p -= 1;
                        }
                    }
                    made_at.insert(v, to - 1);
                }
                to = made_at[&v];
                // What a constant is added to may have been summed for this alone, and the index in the
                // sum shifted.
                let last = matches!(bb.instrs[to], Instr::AddImm { .. });
                let next = |v: Option<VReg>| {
                    v.filter(|v| {
                        made_at.get(v).is_some_and(|&p| match bb.instrs[p] {
                            Instr::ShlImm { .. } => !last,
                            Instr::BinOp { op: BinaryOp::Add, .. } => last,
                            _ => false,
                        })
                    })
                };
                wanted = next(b).or_else(|| next(a));
            }
            if let Some(d) = instr_def_any(&bb.instrs[k]) {
                made_at.insert(d, k);
            }
            k += 1;
        }
    }
}

/// Put a whole-number constant made between a load and what uses the two, as in `a[i] == 7`,
/// before the load and the working out of its address. The load is then next to its use, where the
/// emitter makes the two one instruction. The same for the bits of `(a & 7) == 0`.
fn constants_before_loads(f: &mut IrFn) {
    let real = |i: &Instr| !i.is_mark();
    for bb in &mut f.blocks {
        for k in 1..bb.instrs.len() {
            let Instr::ConstInt { dst: c, .. } = bb.instrs[k] else { continue };
            let apart = |i: &Instr| {
                let mut ok = instr_def_any(i) != Some(c);
                crate::codegen::emit::for_each_use(i, |u| ok &= u != c);
                ok
            };
            let Some(load) = bb.instrs[..k].iter().rposition(real) else { continue };
            if !matches!(bb.instrs[load], Instr::Load { .. } | Instr::BinOp { op: BinaryOp::BitAnd, ty: IrTy::I64, .. }) || !apart(&bb.instrs[load]) {
                continue;
            }
            let mut to = load;
            while let Some(at) = bb.instrs[..to].iter().rposition(real)
                && matches!(bb.instrs[at], Instr::AddImm { .. } | Instr::ShlImm { .. } | Instr::BinOp { op: BinaryOp::Add, ty: IrTy::I64, .. })
                && apart(&bb.instrs[at])
            {
                to = at;
            }
            let constant = bb.instrs.remove(k);
            bb.instrs.insert(to, constant);
        }
    }
}

/// What a call of a function is to the one that makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Calls {
    /// It may do anything, or gives its answer in memory.
    Acts,
    /// It gives an answer and does nothing else (`IrFn::pure_fn`).
    Answers,
    /// And is sure to: it may be called where it would not have been.
    AnswersSurely,
}

impl Calls {
    pub(crate) fn of(f: &IrFn) -> Calls {
        match (f.pure_fn && !f.has_sret && f.gives.is_none(), f.ends) {
            (false, _) => Calls::Acts,
            (true, false) => Calls::Answers,
            (true, true) => Calls::AnswersSurely,
        }
    }
}

/// Fold reads of read-only data, optimize, and again while folding finds more: optimizing turns
/// constant indexing (`T[2]`) into constant offsets, and unrolling a loop over read-only data
/// (a type's plan, M345) makes each copy's reads constant, which a fold then takes.
///
/// With `whole_loops` no loop is written out turn by turn: what it calls is still to be written in.
pub(crate) fn fold_and_optimize(f: &mut IrFn, read_only: &HashMap<GlobalId, &IrGlobal>, whole_loops: bool, calls: &dyn Fn(FnId) -> Calls) {
    read_constants_in_place(f, read_only);
    fold_read_only_global_loads(f, read_only);
    optimize_fn(f, !whole_loops, calls);
    for _ in 0..4 {
        if !fold_read_only_global_loads(f, read_only) {
            break;
        }
        optimize_fn(f, !whole_loops, calls);
    }
}

/// `let names = TABLE`: a slot filled once, whole, from read-only data and after that only read is
/// that data. Its reads go there, and the copy goes. It is not so where its address leaves the
/// function, or where a debugger shows it.
fn read_constants_in_place(f: &mut IrFn, read_only: &HashMap<GlobalId, &IrGlobal>) {
    let copies = f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::MemCopy { .. }));
    if !copies || !f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::GlobalAddr { global_id, .. } if read_only.contains_key(global_id))) {
        return;
    }
    let mut defs = count_defs(f);
    for &(p, _) in &f.params {
        defs[p] += 1;
    }
    /// What a value is an address in, and how far in where that is known.
    #[derive(Clone, Copy)]
    enum In {
        Slot(SlotId, Option<i64>),
        Data(GlobalId, i64),
    }
    let mut place: HashMap<VReg, In> = HashMap::default();
    loop {
        let before = place.len();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            let found = match *ins {
                Instr::SlotAddr { slot, .. } => Some(In::Slot(slot, Some(0))),
                Instr::GlobalAddr { global_id, .. } if read_only.contains_key(&global_id) => Some(In::Data(global_id, 0)),
                Instr::Copy { src, .. } => place.get(&src).copied(),
                Instr::AddImm { src, imm, .. } => place.get(&src).map(|&p| match p {
                    In::Slot(s, at) => In::Slot(s, at.map(|a| a + imm)),
                    In::Data(g, at) => In::Data(g, at + imm),
                }),
                Instr::BinOp { op: BinaryOp::Add, lhs, rhs, .. } => match (place.get(&lhs), place.get(&rhs)) {
                    (Some(In::Slot(s, _)), None) | (None, Some(In::Slot(s, _))) => Some(In::Slot(*s, None)),
                    _ => None,
                },
                _ => None,
            };
            if let Some(found) = found
                && let Some(d) = instr_def_any(ins)
                && defs[d] == 1
            {
                place.entry(d).or_insert(found);
            }
        }
        if place.len() == before {
            break;
        }
    }
    // The slots something else is done with, and those a debugger shows.
    let mut kept: HashSet<SlotId> = f.slots.iter().filter(|s| s.local.is_some()).map(|s| s.id).collect();
    let mut other = |slot: SlotId| {
        kept.insert(slot);
    };
    let mut used = Few::<4>::new();
    let mut filled: Vec<(SlotId, GlobalId, i64)> = Vec::new();
    for b in &f.blocks {
        for ins in &b.instrs {
            used.clear();
            collect_used_vregs(ins, &mut used);
            match *ins {
                Instr::SlotAddr { dst, slot } if !place.contains_key(&dst) => other(slot),
                Instr::Load { addr, .. } => {
                    used.remove(&addr);
                }
                Instr::MemCopy { dst, src, size, .. } => {
                    used.remove(&src);
                    if let (Some(&In::Slot(slot, Some(0))), Some(&In::Data(gid, at))) = (place.get(&dst), place.get(&src))
                        && f.slots[slot].size == size
                        && !filled.iter().any(|w| w.0 == slot)
                    {
                        filled.push((slot, gid, at));
                        used.remove(&dst);
                    }
                }
                Instr::Copy { dst, .. } | Instr::AddImm { dst, .. } | Instr::BinOp { dst, .. } if place.contains_key(&dst) => used.clear(),
                _ => {}
            }
            for u in &used {
                if let Some(&In::Slot(slot, _)) = place.get(u) {
                    other(slot);
                }
            }
        }
        if let Terminator::Branch { cond: u, .. } | Terminator::Ret(Some((u, _))) = b.term
            && let Some(&In::Slot(slot, _)) = place.get(&u)
        {
            other(slot);
        }
    }
    filled.retain(|w| !kept.contains(&w.0));
    if filled.is_empty() {
        return;
    }
    let data = |slot: SlotId| filled.iter().find(|w| w.0 == slot).map(|w| (w.1, w.2));
    for b in &mut f.blocks {
        b.instrs.retain(|ins| !matches!(ins, Instr::MemCopy { dst, .. } if matches!(place.get(dst), Some(&In::Slot(s, _)) if data(s).is_some())));
        let mut k = 0;
        while k < b.instrs.len() {
            if let Instr::SlotAddr { dst, slot } = b.instrs[k]
                && let Some((gid, at)) = data(slot)
            {
                if at == 0 {
                    b.instrs[k] = Instr::GlobalAddr { dst, global_id: gid };
                } else {
                    f.vreg_types.push(IrTy::I64);
                    let base = f.vreg_types.len() - 1;
                    b.instrs[k] = Instr::GlobalAddr { dst: base, global_id: gid };
                    k += 1;
                    b.instrs.insert(k, Instr::AddImm { dst, src: base, imm: at });
                }
            }
            k += 1;
        }
    }
}

/// Records and arrays above this size passed by value are used where the caller put them.
/// Smaller ones are still copied: the copy is cheap, and in a slot of the function's own the
/// optimizer can split them into registers.
const CALLERS_COPY_MIN: usize = 65;

/// A record or array passed by value arrives as the address of a copy the caller made for
/// this one call (or, from foreign code, the copy the Windows x64 convention has the caller
/// make), which the function may change as its own. A large one is used there, instead of
/// being copied a second time into a slot of this frame: every `SlotAddr` of that slot becomes
/// the parameter's address, and the opening copy goes.
///
/// A function that calls itself keeps its copies. A call to itself in tail position becomes a
/// jump back to the start that reuses the frame, and it may hand over temporaries of that very
/// frame; the opening copies are what move them out of the way (see `slots_handed_to_self`).
/// A named parameter of a `--debug` build keeps its copy too: a debugger reads it there.
pub(crate) fn use_callers_copy(f: &mut IrFn) {
    if f.blocks.is_empty() {
        return;
    }
    let calls_itself = f
        .blocks
        .iter()
        .any(|bb| bb.instrs.iter().any(|ins| matches!(ins, Instr::Call { fn_id, .. } if *fn_id == f.id)));
    if calls_itself {
        return;
    }
    let params: HashSet<VReg> = f.params.iter().map(|&(p, _)| p).collect();
    let mut defs = vec![0u32; f.vreg_types.len()];
    let mut slot_of: Vec<Option<SlotId>> = vec![None; f.vreg_types.len()];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                defs[d] += 1;
                if let Instr::SlotAddr { slot, .. } = ins {
                    slot_of[d] = Some(*slot);
                }
            }
        }
    }
    // Each opening copy of a large parameter into a slot that nothing before it touches.
    let mut moved: Vec<(usize, SlotId, VReg)> = Vec::new();
    for (k, ins) in f.blocks[0].instrs.iter().enumerate() {
        let Instr::MemCopy { dst, src, size, .. } = *ins else { continue };
        if !params.contains(&src) || size < CALLERS_COPY_MIN || defs[dst] != 1 || defs[src] != 0 {
            continue;
        }
        let Some(slot) = slot_of[dst] else { continue };
        if f.slots[slot].local.is_some() || f.slots[slot].size != size || moved.iter().any(|&(_, s, p)| s == slot || p == src) {
            continue;
        }
        let touched_before = f.blocks[0].instrs[..k].iter().any(|i| match i {
            Instr::SlotAddr { dst: d, slot: s } => *s == slot && *d != dst,
            _ => false,
        });
        if !touched_before {
            moved.push((k, slot, src));
        }
    }
    if moved.is_empty() {
        return;
    }
    for &(k, _, _) in moved.iter().rev() {
        f.blocks[0].instrs.remove(k);
    }
    for bb in &mut f.blocks {
        for ins in &mut bb.instrs {
            if let Instr::SlotAddr { dst, slot } = *ins
                && let Some(&(_, _, param)) = moved.iter().find(|&&(_, s, _)| s == slot)
            {
                *ins = Instr::Copy { dst, src: param };
            }
        }
    }
}

/// A function read from a module-level `let`, `let ORDER = math.compare[i64]` or one in a table, is named
/// where it is read: `crate::made_for` makes its copies for functions it knows, and what `let` holds is known.
fn name_kept_functions(prog: &mut IrProgram) {
    let kept: HashMap<GlobalId, &IrGlobal> = prog.globals.iter().filter(|g| g.read_only && !g.init_fns.is_empty()).map(|g| (g.id, g)).collect();
    if kept.is_empty() {
        return;
    }
    for f in &mut prog.functions {
        if f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::GlobalAddr { global_id, .. } if kept.contains_key(global_id))) {
            fold_read_only_global_loads(f, &kept);
        }
    }
}

/// Replace loads at a constant offset into a module-level `let` with the initializer's value;
/// returns whether anything changed.
/// Those globals live in read-only memory, so their bytes never change after linking. The
/// relocated `str` pointer at offset 0 of a string global is left as a load; a word holding a
/// function's address becomes that address, and a call through it a direct call; a word holding
/// an address inside its own global (`init_self`, as type descriptions do) becomes that global's
/// address plus the offset it points at, so reads through it fold in turn (M345).
fn fold_read_only_global_loads(f: &mut IrFn, read_only: &HashMap<GlobalId, &IrGlobal>) -> bool {
    if read_only.is_empty() {
        return false;
    }
    let mut def_count = vec![0usize; f.vreg_types.len()];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                def_count[d] += 1;
            }
        }
    }
    for &(p, _) in &f.params {
        def_count[p] += 1;
    }

    // Single-definition vregs holding `&global + constant offset`.
    let mut addr_of: HashMap<VReg, (GlobalId, i64)> = HashMap::default();
    loop {
        let before = addr_of.len();
        for bb in &f.blocks {
            for ins in &bb.instrs {
                match *ins {
                    Instr::GlobalAddr { dst, global_id }
                        if def_count[dst] == 1 && read_only.contains_key(&global_id) =>
                    {
                        addr_of.insert(dst, (global_id, 0));
                    }
                    Instr::AddImm { dst, src, imm } if def_count[dst] == 1 => {
                        if let Some(&(gid, off)) = addr_of.get(&src) {
                            addr_of.insert(dst, (gid, off + imm));
                        }
                    }
                    _ => {}
                }
            }
        }
        if addr_of.len() == before {
            break;
        }
    }
    if addr_of.is_empty() {
        return false;
    }

    let mut folded = false;
    // Loads of a word pointing into its own global, by block and place: each becomes the
    // global's address and an add.
    let mut inner: Vec<(usize, usize, VReg, GlobalId, i64)> = Vec::new();
    for (bi, bb) in f.blocks.iter_mut().enumerate() {
        // A few bytes of read-only data just copied into a slot, by the slot's address: a load
        // from there, before anything else writes memory, reads them (an enum field of a
        // constant table is read so). Within one block.
        let mut copied: HashMap<VReg, (GlobalId, i64, usize)> = HashMap::default();
        for (ii, ins) in bb.instrs.iter_mut().enumerate() {
            match ins {
                Instr::MemCopy { dst, src, size, .. } => {
                    copied.clear();
                    if *size <= 8
                        && def_count[*dst] == 1
                        && let Some(&(gid, off)) = addr_of.get(src)
                    {
                        copied.insert(*dst, (gid, off, *size));
                    }
                    continue;
                }
                // Zeroing writes memory as a store does (BUG 336): `t = P { a: 0, b: 0 }` over a
                // copy of a constant is a `MemZero`, and a load after it reads the zeroes.
                _ if crate::joined::writes_memory(ins) => {
                    copied.clear();
                    continue;
                }
                _ => {}
            }
            let Instr::Load {
                dst,
                addr,
                size,
                signed,
            } = *ins
            else {
                continue;
            };
            let from_copy = copied.get(&addr).filter(|c| mem_size_bytes(size) as usize <= c.2).map(|c| (c.0, c.1));
            let Some((gid, off)) = addr_of.get(&addr).copied().or(from_copy) else {
                continue;
            };
            let g = read_only[&gid];
            let width = mem_size_bytes(size);
            if off < 0 || off + width > g.init_bytes.len() as i64 {
                continue;
            }
            if g.init_str.is_some() && off < 8 {
                continue; // pointer filled in by the linker
            }
            if g.init_strs.iter().any(|&(at, _)| (at as i64) < off + width && off < at as i64 + 8) {
                continue; // a string's pointer further in, likewise
            }
            if let Some(&(_, fn_id)) = g.init_fns.iter().find(|&&(at, _)| at as i64 == off) {
                if size == MemSize::B8 {
                    *ins = Instr::FnAddr { dst, fn_id };
                    folded = true;
                }
                continue;
            }
            if let Some(&(_, target)) = g.init_self.iter().find(|&&(at, _)| at as i64 == off) {
                if size == MemSize::B8 {
                    inner.push((bi, ii, dst, gid, target as i64));
                }
                continue;
            }
            if g.init_fns.iter().map(|&(at, _)| at).chain(g.init_self.iter().map(|&(at, _)| at)).any(|at| (at as i64) < off + width && off < at as i64 + 8) {
                continue; // part of an address filled in by the linker
            }
            if matches!(size, MemSize::Row { .. }) {
                continue; // a row stays where it is
            }
            let bytes = &g.init_bytes[off as usize..(off + width) as usize];
            let mut raw = [0u8; 8];
            raw[..bytes.len()].copy_from_slice(bytes);
            let word = u64::from_le_bytes(raw);
            *ins = match size {
                MemSize::F64 => Instr::ConstFloat {
                    dst,
                    val: f64::from_bits(word),
                },
                MemSize::F32 => match crate::comptime::arith::held_f32(word as u32) {
                    Some(val) => Instr::ConstFloat { dst, val },
                    None => continue,
                },
                _ => {
                    let bits = (width * 8) as u32;
                    let val = if bits == 64 {
                        word as i64
                    } else if signed {
                        ((word << (64 - bits)) as i64) >> (64 - bits)
                    } else {
                        word as i64
                    };
                    Instr::ConstInt { dst, val }
                }
            };
            folded = true;
        }
    }
    // From the last, so that the places of the earlier ones in a block stay right.
    for &(bi, ii, dst, gid, target) in inner.iter().rev() {
        let base = f.vreg_types.len();
        f.vreg_types.push(IrTy::I64);
        f.blocks[bi].instrs[ii] = Instr::AddImm { dst, src: base, imm: target };
        f.blocks[bi].instrs.insert(ii, Instr::GlobalAddr { dst: base, global_id: gid });
        folded = true;
    }
    folded
}

fn optimize_fn(f: &mut IrFn, allow_unroll: bool, calls: &dyn Fn(FnId) -> Calls) {
    // Pass -1: Tail-Call Optimization — turn direct self-tail-recursion into a loop
    tco_fn(f);

    // A local's life up to where its address is given away, in a slot of its own.
    crate::early::live_apart_first(f);

    // Split aggregates whose address never escapes into their fields, so that Mem2Reg can
    // keep the fields in registers. It runs first: lowering forms field addresses with
    // `AddImm`, which is all it needs, and one optimizer run then covers everything.
    while sroa_fn(f) {}

    // Pass 0: Mem2Reg — promote non-address-taken scalar stack slots to VRegs
    mem2reg_fn(f);
    if crate::lie::read_where_it_lies(f, calls) {
        while sroa_fn(f) {}
        mem2reg_fn(f);
    }
    remove_dead_redefinitions(f);

    optimize_fn_inner(f, allow_unroll, calls);
}

/// Which number of a row of the kind `row` a load or store of `size`, `off` bytes into it, is of.
fn number_of_row(row: MemSize, size: MemSize, off: i64) -> Option<u8> {
    let MemSize::Row { of, .. } = row else { return None };
    let each = mem_size_bytes(size);
    let one = size == of.one().0 && off >= 0 && off < mem_size_bytes(row) && off % each == 0;
    one.then_some((off / each) as u8)
}

/// Whether what is `off` bytes into a slot lies as a number of `size` does, or a row as its numbers do.
fn lies_right(off: i64, size: MemSize) -> bool {
    let bytes = mem_size_bytes(size);
    off % match size { MemSize::Row { n, .. } => bytes / n as i64, _ => bytes } == 0
}

/// So many bytes copied from one slot to another: the slot and the offset written, those read, and how many.
type PieceCopy = ((SlotId, usize), (SlotId, usize), usize);

/// Scalar replacement of aggregates. A slot of up to 64 bytes whose address is only used to
/// load or store its fields at constant offsets, to zero whole fields, or to copy the whole
/// slot becomes one slot per field, which Mem2Reg can then promote. Copies and zeroing become
/// field-by-field loads and stores. A slot whose address goes anywhere else (a call, a store,
/// a return) is left alone. Returns whether anything changed.
///
/// The fields are the ranges the function loads and stores, which must not overlap; the bytes
/// between them become filler pieces, so a copy still moves every byte of the slot that is read
/// afterwards: a record given by value whose one field is asked for loads that one. A row and one of
/// its numbers may: the number is then taken out of the row, or put into it, so that a row changed
/// in one place stays in its register (written so and read back whole, it would be waited for).
fn sroa_fn(f: &mut IrFn) -> bool {
    let n = f.vreg_types.len();
    let mut defs = vec![0usize; n];
    for &(p, _) in &f.params {
        defs[p] += 1;
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                defs[d] += 1;
            }
        }
    }
    debug_assert!(f.blocks.iter().flat_map(|b| &b.instrs).all(|i| !matches!(*i, Instr::SlotAddr { dst, .. } if defs[dst] != 1)));
    // Each vreg that is an address inside a slot: which slot, and at what offset.
    let mut at: HashMap<VReg, (SlotId, i64)> = HashMap::default();
    loop {
        let mut changed = false;
        for bb in &f.blocks {
            for ins in &bb.instrs {
                match *ins {
                    Instr::SlotAddr { dst, slot } if defs[dst] == 1 && !at.contains_key(&dst) => {
                        at.insert(dst, (slot, 0));
                        changed = true;
                    }
                    Instr::AddImm { dst, src, imm } if defs[dst] == 1 && !at.contains_key(&dst) => {
                        if let Some(&(s, o)) = at.get(&src) {
                            at.insert(dst, (s, o + imm));
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            break;
        }
    }
    let ns = f.slots.len();
    // A named local of a `--debug` build stays whole in its slot, where a debugger reads it.
    let mut ok: Vec<bool> = f.slots.iter().map(|s| (1..=64).contains(&s.size) && s.align <= 8 && s.local.is_none()).collect();
    // The ranges each slot is loaded and stored in, with the access kind of each.
    let mut access: Vec<Vec<(usize, MemSize)>> = vec![Vec::new(); ns];
    // Zeroing inside each slot, and copies into it and out of it: (start, length).
    let mut zeroed: Vec<Vec<(usize, usize)>> = vec![Vec::new(); ns];
    let mut used = Few::<4>::new();
    let mut copied = vec![false; ns];
    // Where each slot is loaded from.
    let mut loaded: Vec<HashSet<usize>> = vec![HashSet::default(); ns];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            used.clear();
            collect_used_vregs(ins, &mut used);
            for &u in &used {
                let Some(&(s, o)) = at.get(&u) else { continue };
                copied[s] |= matches!(ins, Instr::MemCopy { .. } | Instr::MemZero { .. });
                let in_slot = |len: usize| o >= 0 && (o as usize) + len <= f.slots[s].size;
                let allowed = match *ins {
                    Instr::Load { addr, size, .. } if addr == u => {
                        let len = mem_size_bytes(size) as usize;
                        let good = in_slot(len) && lies_right(o, size);
                        if good {
                            access[s].push((o as usize, size));
                            loaded[s].insert(o as usize);
                        }
                        good
                    }
                    Instr::Store { addr, val, size } if addr == u && val != u => {
                        let len = mem_size_bytes(size) as usize;
                        let good = in_slot(len) && lies_right(o, size);
                        if good {
                            access[s].push((o as usize, size));
                        }
                        good
                    }
                    Instr::AddImm { dst, src, .. } if src == u => at.contains_key(&dst),
                    Instr::MemZero { dst, size } if dst == u => {
                        let good = in_slot(size);
                        if good {
                            zeroed[s].push((o as usize, size));
                        }
                        good
                    }
                    // Of the whole slot, or of a part of it: the record in a record or null.
                    Instr::MemCopy { dst, src, size, .. } => {
                        let good = (dst == u) != (src == u) && in_slot(size);
                        if good {
                            zeroed[s].push((o as usize, size));
                        }
                        good
                    }
                    _ => false,
                };
                if !allowed {
                    ok[s] = false;
                }
            }
        }
        let mut escape = |v: VReg| {
            if let Some(&(s, _)) = at.get(&v) {
                ok[s] = false;
            }
        };
        match &bb.term {
            Terminator::Branch { cond, .. } => escape(*cond),
            Terminator::Ret(Some((v, _))) => escape(*v),
            Terminator::TailCall { target, args } => {
                for &(v, _) in args {
                    escape(v);
                }
                if let TailTarget::Indirect(v) = target {
                    escape(*v);
                }
            }
            _ => {}
        }
    }
    // Two slots copied one to the other are cut alike: what one is asked for the other is too.
    let mut copies: Vec<PieceCopy> = Vec::new();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::MemCopy { dst, src, size, .. } = *ins
            && let (Some(&(a, ao)), Some(&(b, bo))) = (at.get(&dst), at.get(&src))
            && ok[a]
            && ok[b]
        {
            copies.push(((a, ao as usize), (b, bo as usize), size));
        }
    }
    for list in &mut access {
        list.sort_by_key(|&(o, k)| (o, mem_size_bytes(k)));
        list.dedup();
    }
    let mut more = !copies.is_empty();
    while more {
        more = false;
        for &(a, b, size) in &copies {
            for ((from, fo), (to, o)) in [(a, b), (b, a)] {
                for k in 0..access[from].len() {
                    let (p, kind) = access[from][k];
                    if p >= fo && p + mem_size_bytes(kind) as usize <= fo + size && !access[to].contains(&(p - fo + o, kind)) {
                        access[to].push((p - fo + o, kind));
                        more = true;
                    }
                }
            }
        }
    }
    // Each slot's pieces, in order: (offset, kind). Accesses that overlap without being the
    // same range, or the same range read as two kinds, leave the slot whole.
    let mut pieces: Vec<Vec<(usize, MemSize)>> = vec![Vec::new(); ns];
    let mut by_numbers = vec![false; ns];
    for s in 0..ns {
        if !ok[s] {
            continue;
        }
        let mut acc = std::mem::take(&mut access[s]);
        acc.sort_by_key(|&(o, k)| (o, mem_size_bytes(k)));
        acc.dedup();
        let rows: Vec<(usize, MemSize)> = acc.iter().copied().filter(|a| matches!(a.1, MemSize::Row { .. })).collect();
        if !rows.is_empty() {
            let all = acc.len();
            acc.retain(|&(o, k)| !rows.iter().any(|&(from, row)| number_of_row(row, k, o as i64 - from as i64).is_some()));
            by_numbers[s] = acc.len() != all;
        }
        let size = f.slots[s].size;
        let mut out: Vec<(usize, MemSize)> = Vec::new();
        let mut pos = 0usize;
        let fill = |from: usize, to: usize, out: &mut Vec<(usize, MemSize)>| {
            let mut p = from;
            while p < to {
                let kind = [MemSize::B8, MemSize::B4, MemSize::B2, MemSize::B1]
                    .into_iter()
                    .find(|&k| {
                        let len = mem_size_bytes(k) as usize;
                        p.is_multiple_of(len) && p + len <= to
                    })
                    .unwrap();
                out.push((p, kind));
                p += mem_size_bytes(kind) as usize;
            }
        };
        for (o, k) in acc {
            if o < pos {
                // Overlaps the piece before: the same range read as another kind, or a
                // different range.
                ok[s] = false;
                break;
            }
            fill(pos, o, &mut out);
            out.push((o, k));
            pos = o + mem_size_bytes(k) as usize;
        }
        if !ok[s] {
            continue;
        }
        fill(pos, size, &mut out);
        // Zeroing and copies must cover whole pieces.
        for &(zo, zl) in &zeroed[s] {
            let starts = out.iter().any(|&(o, _)| o == zo);
            let ends = zo + zl == size || out.iter().any(|&(o, _)| o == zo + zl);
            if !starts || !ends {
                ok[s] = false;
            }
        }
        // A slot that would stay one piece gains nothing, unless it is copied: a load and a store it is then, and
        // the piece may be kept in a register.
        if out.len() < 2 && !copied[s] && !(by_numbers[s] && matches!(out[..], [(0, MemSize::Row { .. })])) {
            ok[s] = false;
        }
        pieces[s] = out;
    }
    // The pieces of a slot in a part of it, and which they are.
    let within = |s: SlotId, o: i64, size: usize| {
        let first = pieces[s].iter().take_while(|&&(p, _)| (p as i64) < o).count();
        first..first + pieces[s][first..].iter().take_while(|&&(p, _)| (p as i64) < o + size as i64).count()
    };
    let alike = |(a, ao): (SlotId, i64), (b, bo): (SlotId, i64), size: usize| {
        let (x, y) = (&pieces[a][within(a, ao, size)], &pieces[b][within(b, bo, size)]);
        x.len() == y.len() && x.iter().zip(y).all(|(x, y)| x.0 as i64 - ao == y.0 as i64 - bo && x.1 == y.1)
    };
    // A copy between two slots that are both split needs the same pieces on both sides.
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::MemCopy { dst, src, size, .. } = *ins
                && let (Some(&(a, ao)), Some(&(b, bo))) = (at.get(&dst), at.get(&src))
                && (a == b || (ok[a] && ok[b] && !alike((a, ao), (b, bo), size)))
            {
                ok[a] = false;
                ok[b] = false;
            }
        }
    }
    // Clearing `ok` above can leave the other side of a copy split while this one is not;
    // that is fine, the copy is then done piece by piece against plain memory.
    if !ok.iter().any(|&x| x) {
        return false;
    }
    // Which pieces are read: those loaded, and those copied to where they are.
    let mut read: Vec<Vec<bool>> = (0..ns).map(|s| pieces[s].iter().map(|(o, _)| by_numbers[s] || loaded[s].contains(o)).collect()).collect();
    // From a piece of one slot to a piece of another.
    let mut between: Vec<PieceCopy> = Vec::new();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::MemCopy { dst, src, size, .. } = *ins
            && let Some(&(from, o)) = at.get(&src).filter(|a| ok[a.0])
        {
            let there = within(from, o, size);
            match at.get(&dst).filter(|a| ok[a.0]) {
                Some(&(to, at)) => between.push(((to, within(to, at, size).start), (from, there.start), there.len())),
                None => read[from][there].fill(true),
            }
        }
    }
    let mut more = true;
    while more {
        more = false;
        for &((to, first), (from, start), n) in &between {
            for k in 0..n {
                more |= read[to][first + k] && !std::mem::replace(&mut read[from][start + k], true);
            }
        }
    }
    // One new slot per piece.
    let mut fields: Vec<Vec<SlotId>> = vec![Vec::new(); ns];
    for s in 0..ns {
        if ok[s] {
            for &(_, k) in &pieces[s] {
                let len = mem_size_bytes(k) as usize;
                let id = f.slots.len();
                f.slots.push(StackSlot { id, size: len, align: len.min(8), name: None, local: None });
                fields[s].push(id);
            }
            // The whole slot is no longer used; it is not split again.
            f.slots[s].size = 0;
        }
    }
    // The piece a load or a store is of, and which of its numbers where it is a row's.
    let part_at = |s: SlotId, o: i64, size: MemSize| {
        let k = pieces[s].iter().rposition(|&(po, _)| po as i64 <= o).unwrap();
        let (from, kind) = pieces[s][k];
        (k, kind, number_of_row(kind, size, o - from as i64))
    };
    let split_at = |v: VReg| at.get(&v).copied().filter(|&(s, _)| ok[s]);
    let ty_of = |k: MemSize| match k {
        MemSize::F64 => IrTy::F64,
        MemSize::F32 => IrTy::F32,
        MemSize::Row { of, n } => IrTy::Wide { of, n },
        _ => IrTy::I64,
    };
    let mut vreg_types = std::mem::take(&mut f.vreg_types);
    let mut fresh = |ty: IrTy| {
        vreg_types.push(ty);
        vreg_types.len() - 1
    };
    for bb in &mut f.blocks {
        let old = std::mem::take(&mut bb.instrs);
        let mut out = Vec::with_capacity(old.len());
        for ins in old {
            match ins {
                Instr::Load { dst, addr, size, signed } if split_at(addr).is_some() => {
                    let (s, o) = split_at(addr).unwrap();
                    let a = fresh(IrTy::I64);
                    let (k, kind, number) = part_at(s, o, size);
                    out.push(Instr::SlotAddr { dst: a, slot: fields[s][k] });
                    if let Some(i) = number {
                        let row = fresh(ty_of(kind));
                        out.push(Instr::Load { dst: row, addr: a, size: kind, signed: false });
                        // Of whole numbers only the bits they have are of use.
                        let cut = !matches!(size, MemSize::F32 | MemSize::F64 | MemSize::B8);
                        let item = if cut { fresh(IrTy::I64) } else { dst };
                        out.push(Instr::Math { dst: item, op: MathOp::Item(i), args: [row; 3], ty: ty_of(kind) });
                        if cut {
                            out.push(Instr::Trunc { dst, src: item, size, signed });
                        }
                        continue;
                    }
                    out.push(Instr::Load { dst, addr: a, size, signed });
                }
                Instr::Store { addr, val, size } if split_at(addr).is_some() => {
                    let (s, o) = split_at(addr).unwrap();
                    let a = fresh(IrTy::I64);
                    let (k, kind, number) = part_at(s, o, size);
                    out.push(Instr::SlotAddr { dst: a, slot: fields[s][k] });
                    if let Some(i) = number {
                        let (row, other) = (fresh(ty_of(kind)), fresh(ty_of(kind)));
                        out.push(Instr::Load { dst: row, addr: a, size: kind, signed: false });
                        out.push(Instr::Math { dst: other, op: MathOp::Put(i), args: [row, val, row], ty: ty_of(kind) });
                        out.push(Instr::Store { addr: a, val: other, size: kind });
                        continue;
                    }
                    out.push(Instr::Store { addr: a, val, size });
                }
                Instr::MemZero { dst, size } if split_at(dst).is_some() => {
                    let (s, o) = split_at(dst).unwrap();
                    for (k, &(po, kind)) in pieces[s].iter().enumerate() {
                        if (po as i64) < o || po as i64 >= o + size as i64 {
                            continue;
                        }
                        let a = fresh(IrTy::I64);
                        out.push(Instr::SlotAddr { dst: a, slot: fields[s][k] });
                        let z = fresh(ty_of(kind));
                        if let MemSize::Row { of, .. } = kind {
                            let one = fresh(of.one().1);
                            out.push(if of.is_float() { Instr::ConstFloat { dst: one, val: 0.0 } } else { Instr::ConstInt { dst: one, val: 0 } });
                            out.push(Instr::Splat { dst: z, src: one, ty: ty_of(kind) });
                            out.push(Instr::Store { addr: a, val: z, size: kind });
                            continue;
                        }
                        out.push(match kind {
                            MemSize::F64 | MemSize::F32 => Instr::ConstFloat { dst: z, val: 0.0 },
                            _ => Instr::ConstInt { dst: z, val: 0 },
                        });
                        out.push(Instr::Store { addr: a, val: z, size: kind });
                    }
                }
                Instr::MemCopy { dst, src, size, .. } if split_at(dst).is_some() || split_at(src).is_some() => {
                    let part = |v: VReg| split_at(v).map(|(s, o)| (s, within(s, o, size), o));
                    let (ds, ss) = (part(dst), part(src));
                    let (of, range, from) = ss.clone().or(ds.clone()).unwrap();
                    let list = pieces[of][range].to_vec();
                    debug_assert_eq!(list.iter().map(|&(_, k)| mem_size_bytes(k) as usize).sum::<usize>(), size);
                    let any_read = ds.as_ref().is_some_and(|(d, r, _)| read[*d][r.clone()].contains(&true));
                    for (k, &(po, kind)) in list.iter().enumerate() {
                        let po = po as i64 - from;
                        // From memory one piece is loaded all the same, so that a copy through an address
                        // that is none stops the program where it did.
                        if ds.as_ref().is_some_and(|(d, r, _)| !read[*d][r.start + k] && (ss.is_some() || any_read || k > 0)) {
                            continue;
                        }
                        let mut addr_of = |v: VReg, s: &Option<(SlotId, std::ops::Range<usize>, i64)>, out: &mut Vec<Instr>| -> VReg {
                            let a = fresh(IrTy::I64);
                            match s {
                                Some((s, r, _)) => out.push(Instr::SlotAddr { dst: a, slot: fields[*s][r.start + k] }),
                                None => out.push(Instr::AddImm { dst: a, src: v, imm: po }),
                            }
                            a
                        };
                        let sa = addr_of(src, &ss, &mut out);
                        let da = addr_of(dst, &ds, &mut out);
                        let t = fresh(ty_of(kind));
                        out.push(Instr::Load { dst: t, addr: sa, size: kind, signed: false });
                        out.push(Instr::Store { addr: da, val: t, size: kind });
                    }
                }
                other => out.push(other),
            }
        }
        bb.instrs = out;
    }
    f.vreg_types = vreg_types;
    true
}

/// Work out what constants decide, and write an operation that does nothing, or that a simpler one
/// does as well, as what it comes to. Gives whether a branch was decided.
fn fold_constants(f: &mut IrFn, def_count: &[usize]) -> bool {
    let mut decided = false;
    let mut const_ints: HashMap<VReg, i64> = HashMap::default();
    let mut const_floats: HashMap<VReg, f64> = HashMap::default();
    // Values that are one function's address: a call through one is a call of that function,
    // such as a method read from an interface's method table (`fold_read_only_global_loads`).
    let mut fn_addrs: HashMap<VReg, FnId> = HashMap::default();
    // Values that are 1 or 0 and nothing else, and whether each comes of comparisons alone.
    let mut truths: HashMap<VReg, bool> = HashMap::default();

    for bb in &mut f.blocks {
        for ins in &mut bb.instrs {
            if let Some(d) = instr_def_any(ins).filter(|&d| def_count[d] == 1) {
                let one = |v: &VReg| truths.get(v).copied().or_else(|| matches!(const_ints.get(v), Some(0 | 1)).then_some(false));
                let truth = match ins {
                    Instr::BinOp { op, ty, .. } if is_comparison(*op) => (!matches!(ty, IrTy::Wide { .. })).then_some(true),
                    Instr::BinOp { op: BinaryOp::BitAnd, lhs, rhs, ty: IrTy::I64, .. } => match (one(lhs), one(rhs)) {
                        (None, None) => None,
                        (l, r) => Some(l == Some(true) && r == Some(true)),
                    },
                    Instr::BinOp { op: BinaryOp::BitOr | BinaryOp::BitXor, lhs, rhs, ty: IrTy::I64, .. } => one(lhs).zip(one(rhs)).map(|(l, r)| l && r),
                    Instr::UnOp { op: UnaryOp::Not, ty: IrTy::I64, .. } => Some(true),
                    Instr::Copy { src, .. } | Instr::Trunc { src, .. } => truths.get(src).copied(),
                    _ => None,
                };
                if let Some(plain) = crate::asked::of_a_truth(ins, &truths, &const_ints) {
                    *ins = plain;
                }
                if let Some(compared) = truth {
                    truths.insert(d, compared);
                }
            }
            match ins {
                Instr::FnAddr { dst, fn_id } if def_count[*dst] == 1 => {
                    fn_addrs.insert(*dst, *fn_id);
                }
                Instr::Copy { dst, src } if def_count[*dst] == 1 && fn_addrs.contains_key(src) => {
                    let fn_id = fn_addrs[src];
                    let d = *dst;
                    *ins = Instr::FnAddr { dst: d, fn_id };
                    fn_addrs.insert(d, fn_id);
                }
                Instr::CallIndirect { dst, callee, args, ret_ty, .. } if fn_addrs.contains_key(callee) => {
                    let fn_id = fn_addrs[callee];
                    *ins = Instr::Call { dst: *dst, fn_id, args: std::mem::take(args), ret_ty: *ret_ty };
                }
                Instr::ConstInt { dst, val } if def_count[*dst] == 1 => {
                    const_ints.insert(*dst, *val);
                }
                Instr::ConstFloat { dst, val } if def_count[*dst] == 1 => {
                    const_floats.insert(*dst, *val);
                }
                Instr::Copy { dst, src } if def_count[*dst] == 1 => {
                    if let Some(&v) = const_ints.get(src) {
                        let d = *dst;
                        *ins = Instr::ConstInt { dst: d, val: v };
                        const_ints.insert(d, v);
                    } else if let Some(&v) = const_floats.get(src) {
                        let d = *dst;
                        *ins = Instr::ConstFloat { dst: d, val: v };
                        const_floats.insert(d, v);
                    }
                }
                Instr::AddImm { dst, src, imm } => {
                    if *imm == 0 {
                        *ins = Instr::Copy { dst: *dst, src: *src };
                    } else if let Some(&v) = const_ints.get(src) {
                        let res = v.wrapping_add(*imm);
                        let d = *dst;
                        *ins = Instr::ConstInt { dst: d, val: res };
                        if def_count[d] == 1 {
                            const_ints.insert(d, res);
                        }
                    }
                }
                Instr::DivImm { dst, src, divisor, signed, rem } => {
                    if let Some(res) = const_ints.get(src).and_then(|&v| fold_div_imm(v, *divisor, *signed, *rem)) {
                        let d = *dst;
                        *ins = Instr::ConstInt { dst: d, val: res };
                        if def_count[d] == 1 {
                            const_ints.insert(d, res);
                        }
                    }
                }
                Instr::MulImm { dst, src, imm } => {
                    if *imm == 0 {
                        let d = *dst;
                        *ins = Instr::ConstInt { dst: d, val: 0 };
                        if def_count[d] == 1 {
                            const_ints.insert(d, 0);
                        }
                    } else if *imm == 1 {
                        *ins = Instr::Copy { dst: *dst, src: *src };
                    }
                }
                Instr::ShlImm { dst, src, shift } | Instr::ShrImm { dst, src, shift, .. }
                    if *shift == 0 =>
                {
                    *ins = Instr::Copy { dst: *dst, src: *src };
                }
                Instr::Math { dst, op, args, ty } => {
                    let known = |v: VReg| match ty {
                        _ if *op == MathOp::FromBits => const_ints.get(&v).map(|&i| i as u64),
                        IrTy::I64 => const_ints.get(&v).map(|&i| i as u64),
                        _ => const_floats.get(&v).map(|f: &f64| f.to_bits()),
                    };
                    let (dst, answer) = (*dst, math_of_constants(*op, args, *ty, &known));
                    if let Some(made) = answer.and_then(|bits| constant_of(dst, bits, op.gives(*ty))) {
                        match made {
                            Instr::ConstInt { val, .. } => const_ints.insert(dst, val).is_some(),
                            Instr::ConstFloat { val, .. } => const_floats.insert(dst, val).is_some(),
                            _ => unreachable!("a constant"),
                        };
                        *ins = made;
                    }
                }
                Instr::UnOp { dst, op, src, ty } => match ty {
                    IrTy::Wide { .. } => {}
                    IrTy::I64 => {
                        if let Some(&v) = const_ints.get(src) {
                            let res = match op {
                                UnaryOp::Neg => v.wrapping_neg(),
                                UnaryOp::BitNot => !v,
                                UnaryOp::Not => if v == 0 { 1 } else { 0 },
                            };
                            let d = *dst;
                            *ins = Instr::ConstInt { dst: d, val: res };
                            const_ints.insert(d, res);
                        }
                    }
                    IrTy::F32 | IrTy::F64 => {
                        if let Some(&v) = const_floats.get(src) {
                            let d = *dst;
                            let is_f32 = *ty == IrTy::F32;
                            if *op == UnaryOp::Neg {
                                let r = if is_f32 { (-(v as f32)) as f64 } else { -v };
                                *ins = Instr::ConstFloat { dst: d, val: r };
                                const_floats.insert(d, r);
                            }
                        }
                    }
                },
                Instr::BinOp {
                    dst,
                    op,
                    lhs,
                    rhs,
                    ty,
                    signed,
                } => match ty {
                    IrTy::Wide { .. } => {}
                    IrTy::I64 => {
                        let lv = const_ints.get(lhs).copied();
                        let rv = const_ints.get(rhs).copied();
                        if let (Some(a), Some(b)) = (lv, rv) {
                            if let Some(res) = fold_int_binop(*op, a, b, *signed) {
                                let d = *dst;
                                *ins = Instr::ConstInt { dst: d, val: res };
                                const_ints.insert(d, res);
                            }
                        } else if let Some(b) = rv {
                            // Algebraic & strength-reduction simplifications with constant RHS
                            match op {
                                BinaryOp::Add if b == 0 => {
                                    *ins = Instr::Copy { dst: *dst, src: *lhs };
                                }
                                BinaryOp::Sub if b == 0 => {
                                    *ins = Instr::Copy { dst: *dst, src: *lhs };
                                }
                                BinaryOp::Add if i32::try_from(b).is_ok() => {
                                    *ins = Instr::AddImm {
                                        dst: *dst,
                                        src: *lhs,
                                        imm: b,
                                    };
                                }
                                // The minimum `i64` has no negative; it is left as a subtraction.
                                BinaryOp::Sub if b.checked_neg().is_some_and(|n| i32::try_from(n).is_ok()) => {
                                    *ins = Instr::AddImm {
                                        dst: *dst,
                                        src: *lhs,
                                        imm: -b,
                                    };
                                }
                                BinaryOp::Mul if b == 0 => {
                                    let d = *dst;
                                    *ins = Instr::ConstInt { dst: d, val: 0 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, 0);
                                    }
                                }
                                BinaryOp::Mul if b == 1 => {
                                    *ins = Instr::Copy { dst: *dst, src: *lhs };
                                }
                                BinaryOp::Mul if b > 0 && (b as u64).is_power_of_two() => {
                                    let shift = (b as u64).trailing_zeros() as u8;
                                    *ins = Instr::ShlImm {
                                        dst: *dst,
                                        src: *lhs,
                                        shift,
                                    };
                                }
                                BinaryOp::Mul if i32::try_from(b).is_ok() => {
                                    *ins = Instr::MulImm {
                                        dst: *dst,
                                        src: *lhs,
                                        imm: b as i32,
                                    };
                                }
                                BinaryOp::Div if b == 1 => {
                                    *ins = Instr::Copy { dst: *dst, src: *lhs };
                                }
                                BinaryOp::Div if !*signed && b > 0 && (b as u64).is_power_of_two() => {
                                    let shift = (b as u64).trailing_zeros() as u8;
                                    *ins = Instr::ShrImm {
                                        dst: *dst,
                                        src: *lhs,
                                        shift,
                                        signed: false,
                                    };
                                }
                                BinaryOp::Mod if b == 1 => {
                                    let d = *dst;
                                    *ins = Instr::ConstInt { dst: d, val: 0 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, 0);
                                    }
                                }
                                BinaryOp::Div | BinaryOp::Mod if divides_by_reciprocal(b, *signed) => {
                                    *ins = Instr::DivImm {
                                        dst: *dst,
                                        src: *lhs,
                                        divisor: b,
                                        signed: *signed,
                                        rem: *op == BinaryOp::Mod,
                                    };
                                }
                                BinaryOp::Shl | BinaryOp::Shr if b == 0 => {
                                    *ins = Instr::Copy { dst: *dst, src: *lhs };
                                }
                                BinaryOp::Shl if (1..64).contains(&b) => {
                                    *ins = Instr::ShlImm {
                                        dst: *dst,
                                        src: *lhs,
                                        shift: b as u8,
                                    };
                                }
                                BinaryOp::Shr if (1..64).contains(&b) => {
                                    *ins = Instr::ShrImm {
                                        dst: *dst,
                                        src: *lhs,
                                        shift: b as u8,
                                        signed: *signed,
                                    };
                                }
                                BinaryOp::BitAnd if b == 0 => {
                                    let d = *dst;
                                    *ins = Instr::ConstInt { dst: d, val: 0 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, 0);
                                    }
                                }
                                BinaryOp::BitAnd if b == -1 => {
                                    *ins = Instr::Copy { dst: *dst, src: *lhs };
                                }
                                BinaryOp::BitOr if b == -1 => {
                                    let d = *dst;
                                    *ins = Instr::ConstInt { dst: d, val: -1 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, -1);
                                    }
                                }
                                BinaryOp::BitOr | BinaryOp::BitXor if b == 0 => {
                                    *ins = Instr::Copy { dst: *dst, src: *lhs };
                                }
                                _ => {}
                            }
                        } else if let Some(a) = lv {
                            // Algebraic & strength-reduction simplifications with constant LHS
                            match op {
                                BinaryOp::Add if a == 0 => {
                                    *ins = Instr::Copy { dst: *dst, src: *rhs };
                                }
                                BinaryOp::Add if i32::try_from(a).is_ok() => {
                                    *ins = Instr::AddImm {
                                        dst: *dst,
                                        src: *rhs,
                                        imm: a,
                                    };
                                }
                                BinaryOp::Mul if a == 0 => {
                                    let d = *dst;
                                    *ins = Instr::ConstInt { dst: d, val: 0 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, 0);
                                    }
                                }
                                BinaryOp::Mul if a == 1 => {
                                    *ins = Instr::Copy { dst: *dst, src: *rhs };
                                }
                                BinaryOp::Mul if a > 0 && (a as u64).is_power_of_two() => {
                                    let shift = (a as u64).trailing_zeros() as u8;
                                    *ins = Instr::ShlImm {
                                        dst: *dst,
                                        src: *rhs,
                                        shift,
                                    };
                                }
                                BinaryOp::Mul if i32::try_from(a).is_ok() => {
                                    *ins = Instr::MulImm {
                                        dst: *dst,
                                        src: *rhs,
                                        imm: a as i32,
                                    };
                                }
                                BinaryOp::BitAnd if a == 0 => {
                                    let d = *dst;
                                    *ins = Instr::ConstInt { dst: d, val: 0 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, 0);
                                    }
                                }
                                BinaryOp::BitAnd if a == -1 => {
                                    *ins = Instr::Copy { dst: *dst, src: *rhs };
                                }
                                BinaryOp::BitOr if a == -1 => {
                                    let d = *dst;
                                    *ins = Instr::ConstInt { dst: d, val: -1 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, -1);
                                    }
                                }
                                BinaryOp::BitOr | BinaryOp::BitXor if a == 0 => {
                                    *ins = Instr::Copy { dst: *dst, src: *rhs };
                                }
                                BinaryOp::Sub if a == 0 => {
                                    *ins = Instr::UnOp { dst: *dst, op: UnaryOp::Neg, src: *rhs, ty: IrTy::I64 };
                                }
                                // The same both ways round: on the right it is in the instruction.
                                BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Eq | BinaryOp::Ne => {
                                    std::mem::swap(lhs, rhs);
                                }
                                _ => {}
                            }
                        } else if lhs == rhs {
                            // Self-operand algebraic & comparison identities (`x op x`)
                            let d = *dst;
                            match op {
                                BinaryOp::Sub | BinaryOp::BitXor | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Gt => {
                                    *ins = Instr::ConstInt { dst: d, val: 0 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, 0);
                                    }
                                }
                                BinaryOp::Eq | BinaryOp::Le | BinaryOp::Ge => {
                                    *ins = Instr::ConstInt { dst: d, val: 1 };
                                    if def_count[d] == 1 {
                                        const_ints.insert(d, 1);
                                    }
                                }
                                BinaryOp::BitAnd | BinaryOp::BitOr => {
                                    *ins = Instr::Copy { dst: d, src: *lhs };
                                }
                                _ => {}
                            }
                        }
                    }
                    IrTy::F32 | IrTy::F64 => {
                        if let (Some(&a_raw), Some(&b_raw)) =
                            (const_floats.get(lhs), const_floats.get(rhs))
                        {
                            let d = *dst;
                            let is_f32 = *ty == IrTy::F32;
                            let a = if is_f32 { (a_raw as f32) as f64 } else { a_raw };
                            let b = if is_f32 { (b_raw as f32) as f64 } else { b_raw };
                            match op {
                                BinaryOp::Add => {
                                    let r = if is_f32 { ((a as f32) + (b as f32)) as f64 } else { a + b };
                                    *ins = Instr::ConstFloat { dst: d, val: r };
                                    const_floats.insert(d, r);
                                }
                                BinaryOp::Sub => {
                                    let r = if is_f32 { ((a as f32) - (b as f32)) as f64 } else { a - b };
                                    *ins = Instr::ConstFloat { dst: d, val: r };
                                    const_floats.insert(d, r);
                                }
                                BinaryOp::Mul => {
                                    let r = if is_f32 { ((a as f32) * (b as f32)) as f64 } else { a * b };
                                    *ins = Instr::ConstFloat { dst: d, val: r };
                                    const_floats.insert(d, r);
                                }
                                BinaryOp::Div if b != 0.0 => {
                                    let r = if is_f32 { ((a as f32) / (b as f32)) as f64 } else { a / b };
                                    *ins = Instr::ConstFloat { dst: d, val: r };
                                    const_floats.insert(d, r);
                                }
                                BinaryOp::Eq => {
                                    let r = if a == b { 1 } else { 0 };
                                    *ins = Instr::ConstInt { dst: d, val: r };
                                    const_ints.insert(d, r);
                                }
                                BinaryOp::Ne => {
                                    let r = if a != b { 1 } else { 0 };
                                    *ins = Instr::ConstInt { dst: d, val: r };
                                    const_ints.insert(d, r);
                                }
                                BinaryOp::Lt => {
                                    let r = if a < b { 1 } else { 0 };
                                    *ins = Instr::ConstInt { dst: d, val: r };
                                    const_ints.insert(d, r);
                                }
                                BinaryOp::Le => {
                                    let r = if a <= b { 1 } else { 0 };
                                    *ins = Instr::ConstInt { dst: d, val: r };
                                    const_ints.insert(d, r);
                                }
                                BinaryOp::Gt => {
                                    let r = if a > b { 1 } else { 0 };
                                    *ins = Instr::ConstInt { dst: d, val: r };
                                    const_ints.insert(d, r);
                                }
                                BinaryOp::Ge => {
                                    let r = if a >= b { 1 } else { 0 };
                                    *ins = Instr::ConstInt { dst: d, val: r };
                                    const_ints.insert(d, r);
                                }
                                _ => {}
                            }
                        }
                    }
                },
                // All eight bytes of it.
                Instr::Trunc { dst, src, size: MemSize::B8, .. } if !const_ints.contains_key(src) => {
                    *ins = Instr::Copy { dst: *dst, src: *src };
                }
                Instr::Trunc { dst, src, size, signed } => {
                    if let Some(&v) = const_ints.get(src) {
                        let res = cut_to(v, *size, *signed);
                        let d = *dst;
                        *ins = Instr::ConstInt { dst: d, val: res };
                        if def_count[d] == 1 {
                            const_ints.insert(d, res);
                        }
                    }
                }
                Instr::IntToFloat { dst, src, signed } => {
                    if let Some(&v) = const_ints.get(src) {
                        let d = *dst;
                        let fv = match (*signed, f.vreg_types[d] == IrTy::F32) {
                            (true, true) => (v as f32) as f64,
                            (true, false) => v as f64,
                            (false, true) => (v as u64 as f32) as f64,
                            (false, false) => v as u64 as f64,
                        };
                        *ins = Instr::ConstFloat { dst: d, val: fv };
                        const_floats.insert(d, fv);
                    }
                }
                Instr::FloatToInt { dst, src, size, signed } => {
                    if let Some(&v) = const_floats.get(src) {
                        let d = *dst;
                        // Rust's `as` follows the same rule as the emitted code: truncate,
                        // saturate at the type's limits, and turn NaN into zero. An `f32`
                        // value is held here exactly, so converting from `f64` agrees.
                        let iv = match (size, *signed) {
                            (MemSize::B1, true) => v as i8 as i64,
                            (MemSize::B1, false) => v as u8 as i64,
                            (MemSize::B2, true) => v as i16 as i64,
                            (MemSize::B2, false) => v as u16 as i64,
                            (MemSize::B4, true) => v as i32 as i64,
                            (MemSize::B4, false) => v as u32 as i64,
                            (_, true) => v as i64,
                            (_, false) => v as u64 as i64,
                        };
                        *ins = Instr::ConstInt { dst: d, val: iv };
                        const_ints.insert(d, iv);
                    }
                }
                Instr::FloatCast { dst, src, to_f32 } => {
                    if let Some(&v) = const_floats.get(src) {
                        let d = *dst;
                        let fv = if *to_f32 { (v as f32) as f64 } else { v };
                        *ins = Instr::ConstFloat { dst: d, val: fv };
                        const_floats.insert(d, fv);
                    }
                }
                _ => {}
            }
            // A value written elsewhere too is this constant only until then: it is remembered for none.
            if let Some(d) = instr_def_any(ins).filter(|&d| def_count[d] != 1) {
                const_ints.remove(&d);
                const_floats.remove(&d);
            }
        }
        // Fold constant branches
        if let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = bb.term
            && let Some(&c) = const_ints.get(&cond) {
                bb.term = Terminator::Jump(if c != 0 { then_bb } else { else_bb });
                decided = true;
            }
    }
    decided
}

fn optimize_fn_inner(f: &mut IrFn, allow_unroll: bool, calls: &dyn Fn(FnId) -> Calls) {

    // Constant folding only folds values with one definition.
    let def_count = count_defs(f);

    // Pass 1: Constant folding & algebraic simplification
    fold_constants(f, &def_count);

    // Pass 2: Unreachable basic block pruning
    let mut reachable = vec![false; f.blocks.len()];
    let mut queue = VecDeque::new();
    if !f.blocks.is_empty() {
        reachable[0] = true;
        queue.push_back(0usize);
    }
    while let Some(bid) = queue.pop_front() {
        match f.blocks[bid].term {
            Terminator::Jump(t) => {
                if !reachable[t] {
                    reachable[t] = true;
                    queue.push_back(t);
                }
            }
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                if !reachable[then_bb] {
                    reachable[then_bb] = true;
                    queue.push_back(then_bb);
                }
                if !reachable[else_bb] {
                    reachable[else_bb] = true;
                    queue.push_back(else_bb);
                }
            }
            Terminator::Ret(_) | Terminator::None | Terminator::TailCall { .. } => {}
            Terminator::Switch { .. } => unreachable!("switches are formed after every other pass"),
        }
    }
    for (idx, bb) in f.blocks.iter_mut().enumerate() {
        if !reachable[idx] {
            bb.instrs.clear();
            bb.term = Terminator::None;
        }
    }

    // Pass 2.4: Same-block Store-to-Load Forwarding, Redundant-Load & Dead-Store Elimination
    redundant_load_and_dead_store_elim(f, &def_count);
    remove_overwritten_zeroing(f, &def_count);

    // Pass 2.45: A constant added in the middle of an address goes to its end
    constants_outward(f, &def_count);
    let def_count = count_defs(f);

    // Pass 2.5: What was done already on every way here, taken for what would do it again
    crate::once::once(f, &def_count, &|id| calls(id) != Calls::Acts);

    // Pass 2.55: Cross-Block Single-Def Copy & Fixed-Point Constant Propagation
    global_copy_and_const_prop(f, &def_count);

    // Pass 2.57: Dominator-Tree Branch Condition & Constant-Compare Propagation
    propagate_branch_conditions_fn(f);

    // Pass 2.6: Loop-Invariant Code Motion (hoist pure invariant computations to loop preheaders)
    licm_fn(f, calls);

    // Pass 3: Iterative Dead Code Elimination (pure instructions with unused dst)
    dce_fn(f);

    // Writes to a slot nothing reads (what is left of a value read through a slot once the read
    // folds, M345).
    if remove_writes_to_unread_slots(f) {
        dce_fn(f);
    }

    // Pass 4: CFG Jump Threading, Empty-Trampoline Folding, Block Merging & Compaction
    // Again where it did something: a test gone past leaves blocks with nothing left to do, which are
    // gone past in turn.
    for _ in 0..3 {
        if !cfg_simplify_and_jump_thread(f) {
            break;
        }
        dce_fn(f);
    }

    // Pass 5: Constant-Bound Small Loop Unrolling (<= 8 trips, single-block leaf body), then
    // loops of a known small count whose body is several blocks (M345).
    if allow_unroll && crate::turns::as_rows(f) {
        // An array that was read and written by the count may be worked in a register now.
        while sroa_fn(f) {}
        mem2reg_fn(f);
        remove_dead_redefinitions(f);
        optimize_fn_inner(f, true, calls);
        return;
    }
    if allow_unroll && (unroll_small_loops_fn(f) || unroll_known_loops_fn(f)) {
        optimize_fn_inner(f, false, calls);
    }
}

/// Unroll a loop that runs a small number of times known when compiling and whose body is
/// several blocks: `loop i in 0..N` with `N` a constant, as a generic `eq[T]` walks its type's
/// plan (M345). Each copy of the body has its own constant for the counter, so what it reads
/// through the counter folds, and the branches that test it go; values that live within one
/// trip are renamed in each copy, values carried from one trip to the next keep their names.
/// The body may leave the loop (`break`, `return`) from anywhere.
fn unroll_known_loops_fn(f: &mut IrFn) -> bool {
    const MAX_TRIPS: i64 = 16;
    const MAX_UNROLLED_INSTRS: usize = 600;
    // With a call left in the body, which is a rare half: straight code would grow with nothing gained.
    const MOST_WITH_A_CALL: usize = 100;
    /// How long a block is that is written out with the turn that leaves the loop by it.
    const WAY_OUT: usize = 8;
    let n = f.blocks.len();
    let mut tree: Option<DomTree> = None;
    let succs = |b: &BasicBlock| -> Vec<BlockId> {
        match b.term {
            Terminator::Jump(t) => vec![t],
            Terminator::Branch { then_bb, else_bb, .. } => vec![then_bb, else_bb],
            _ => Vec::new(),
        }
    };
    let mut preds: Vec<Few> = vec![Few::new(); n];
    for (b, bb) in f.blocks.iter().enumerate() {
        for t in succs(bb) {
            if t < n && !preds[t].contains(&b) {
                preds[t].push(b);
            }
        }
    }
    let mut def_count = vec![0usize; f.vreg_types.len()];
    for &(p, _) in &f.params {
        def_count[p] += 1;
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                def_count[d] += 1;
            }
        }
    }
    let mut consts: HashMap<VReg, i64> = HashMap::default();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::ConstInt { dst, val } = *ins
                && def_count[dst] == 1
            {
                consts.insert(dst, val);
            }
        }
    }
    for h in 0..n {
        // The header: `cond = iv < N` and nothing else but constants, branching into the body or out. Compared with a
        // sign, which is how the turns are counted below (BUG 483).
        let Terminator::Branch { cond, then_bb: body, else_bb: exit } = f.blocks[h].term else { continue };
        let real: Vec<&Instr> = f.blocks[h].instrs.iter().filter(|i| !i.is_mark() && !matches!(i, Instr::ConstInt { dst, .. } if def_count[*dst] == 1)).collect();
        let [Instr::BinOp { dst, op: BinaryOp::Lt, lhs: iv, rhs: bound, ty: IrTy::I64, signed: true }] = real.as_slice() else { continue };
        let (iv, bound) = (*iv, *bound);
        if *dst != cond || body == exit || body >= n || exit >= n || def_count[iv] != 2 {
            continue;
        }
        let Some(&limit) = consts.get(&bound) else { continue };
        if preds[h].len() != 2 {
            continue;
        }
        let tree = tree.get_or_insert_with(|| reachable_preds_and_doms(f).1);
        let (latch, pre) = match preds[h][..] {
            [a, b] if tree.dominates(h, a) && !tree.dominates(h, b) => (a, b),
            [a, b] if tree.dominates(h, b) && !tree.dominates(h, a) => (b, a),
            _ => continue,
        };
        // The loop: what leads to the latch, which adds one, without passing the header.
        let mut in_loop = vec![false; n];
        let mut stack = vec![latch];
        while let Some(b) = stack.pop() {
            if b != h && !std::mem::replace(&mut in_loop[b], true) {
                stack.extend(preds[b].iter().copied());
            }
        }
        if !in_loop[body] || in_loop[exit] || in_loop[pre] {
            continue;
        }
        // In the order they are reached, and with them the small blocks that only the loop goes to on its
        // way out: what `found = i` there sets is then a constant too.
        let mut blocks = vec![body];
        let mut at = 0;
        while at < blocks.len() {
            for t in succs(&f.blocks[blocks[at]]) {
                if t == h || t == exit || t >= n || blocks.contains(&t) {
                    continue;
                }
                if !in_loop[t] {
                    let own = preds[t].iter().all(|&p| in_loop[p]) && code_len(&f.blocks[t].instrs) <= WAY_OUT;
                    if !own {
                        continue;
                    }
                    in_loop[t] = true;
                }
                blocks.push(t);
            }
            at += 1;
        }
        if blocks.len() < 2 {
            continue;
        }
        // What a loop of calls costs is the calls. Where its count was brought to it, the loop is one over
        // a plan the compiler has made, whose reads are constants once it is written out.
        let calls = |i: &Instr| matches!(i, Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. });
        if real.len() < f.blocks[h].instrs.iter().filter(|i| !i.is_mark()).count() && blocks.iter().any(|&b| f.blocks[b].instrs.iter().any(calls)) {
            continue;
        }
        // One way in: the header into the body, and no block outside into any other.
        if preds[body][..] != [h] || blocks.iter().any(|&b| b != body && preds[b].iter().any(|&p| !in_loop[p])) {
            continue;
        }
        // The counter starts at a constant before the loop and goes up by one in the latch.
        let start = f.blocks[pre].instrs.iter().rev().find_map(|i| match *i {
            Instr::ConstInt { dst, val } if dst == iv => Some(Some(val)),
            _ if instr_def_any(i) == Some(iv) => Some(None),
            _ => None,
        });
        let Some(Some(start)) = start else { continue };
        let li: Vec<&Instr> = f.blocks[latch].instrs.iter().filter(|i| !i.is_mark()).collect();
        let steps = li.len() >= 2 && matches!(
            (li[li.len() - 2], li[li.len() - 1]),
            (Instr::AddImm { dst: t, src, imm: 1 }, Instr::Copy { dst: back, src: t2 }) if *src == iv && *back == iv && t == t2
        );
        if !steps || !matches!(f.blocks[latch].term, Terminator::Jump(t) if t == h) {
            continue;
        }
        let Some(trips) = limit.checked_sub(start) else { continue };
        let size: usize = blocks.iter().map(|&b| code_len(&f.blocks[b].instrs) + 1).sum();
        if trips <= 0 || trips > MAX_TRIPS || size * trips as usize > MAX_UNROLLED_INSTRS {
            continue;
        }
        if size * trips as usize > MOST_WITH_A_CALL && blocks.iter().any(|&b| f.blocks[b].instrs.iter().any(calls)) {
            continue;
        }
        // Values defined in the body that live within one trip: used nowhere else, and not
        // read on entry to the body before the trip defines them.
        let mut defined: HashSet<VReg> = HashSet::default();
        for &b in &blocks {
            for ins in &f.blocks[b].instrs {
                if let Some(d) = instr_def_any(ins) {
                    defined.insert(d);
                }
            }
        }
        let mut used_outside: HashSet<VReg> = HashSet::default();
        let mut used = Few::<4>::new();
        for (b, bb) in f.blocks.iter().enumerate() {
            if in_loop[b] {
                continue;
            }
            for ins in &bb.instrs {
                used.clear();
                collect_used_vregs(ins, &mut used);
                used_outside.extend(used.iter().copied());
            }
            if let Terminator::Branch { cond, .. } = bb.term {
                used_outside.insert(cond);
            }
            if let Terminator::Ret(Some((r, _))) = bb.term {
                used_outside.insert(r);
            }
        }
        // The header asks once where it asked every turn: what it answered last is read by nothing else.
        if used_outside_header(f, h, cond) {
            continue;
        }
        // Liveness over the body's blocks, for what a trip reads before it writes.
        let index: HashMap<BlockId, usize> = blocks.iter().enumerate().map(|(i, &b)| (b, i)).collect();
        let mut gens: Vec<HashSet<VReg>> = vec![HashSet::default(); blocks.len()];
        let mut kill: Vec<HashSet<VReg>> = vec![HashSet::default(); blocks.len()];
        for (i, &b) in blocks.iter().enumerate() {
            for ins in &f.blocks[b].instrs {
                used.clear();
                collect_used_vregs(ins, &mut used);
                for &u in &used {
                    if !kill[i].contains(&u) {
                        gens[i].insert(u);
                    }
                }
                if let Some(d) = instr_def_any(ins) {
                    kill[i].insert(d);
                }
            }
            if let Terminator::Branch { cond, .. } = f.blocks[b].term
                && !kill[i].contains(&cond)
            {
                gens[i].insert(cond);
            }
            if let Terminator::Ret(Some((r, _))) = f.blocks[b].term
                && !kill[i].contains(&r)
            {
                gens[i].insert(r);
            }
        }
        let mut live_in: Vec<HashSet<VReg>> = gens.clone();
        loop {
            let mut grew = false;
            for i in (0..blocks.len()).rev() {
                let mut out: HashSet<VReg> = HashSet::default();
                for t in succs(&f.blocks[blocks[i]]) {
                    if let Some(&j) = index.get(&t) {
                        out.extend(live_in[j].iter().copied());
                    }
                }
                for v in out {
                    if !kill[i].contains(&v) && live_in[i].insert(v) {
                        grew = true;
                    }
                }
            }
            if !grew {
                break;
            }
        }
        let carried = &live_in[index[&body]];
        // In rising order: each copy of the body gives them fresh names in this order, and a
        // value's name decides which register it gets when two would do. Taken in a hash set's
        // order, which differs from one run of the compiler to the next, the same source built
        // twice gave two different programs (BUG 279).
        let mut local: Vec<VReg> = defined
            .iter()
            .copied()
            .filter(|v| *v != iv && !carried.contains(v) && (!used_outside.contains(v) || def_count[*v] == 1))
            .collect();
        local.sort_unstable();
        // What is written in one place stays so in each copy: the passes take an address, or what was read
        // from memory, to be the same wherever it is used. What is read after the loop is given over by a
        // `Copy`, as a variable is.
        if defined.iter().any(|v| *v != iv && def_count[*v] == 1 && carried.contains(v)) {
            continue;
        }
        // The copies, in order: each one's latch goes on to the next, the last's to the exit.
        let first_new = f.blocks.len();
        let per = blocks.len();
        let block_of = |copy: usize, b: BlockId| first_new + copy * per + index[&b];
        for copy in 0..trips as usize {
            let counter = f.vreg_types.len();
            f.vreg_types.push(IrTy::I64);
            let mut rename: HashMap<VReg, VReg> = HashMap::default();
            rename.insert(iv, counter);
            for &v in &local {
                let fresh = f.vreg_types.len();
                f.vreg_types.push(f.vreg_types[v]);
                rename.insert(v, fresh);
            }
            for &b in &blocks {
                let mut instrs = Vec::with_capacity(f.blocks[b].instrs.len() + 1);
                if b == body {
                    instrs.push(Instr::ConstInt { dst: counter, val: start + copy as i64 });
                }
                let mut given_over: Vec<Instr> = Vec::new();
                for ins in &f.blocks[b].instrs {
                    let mut ins = ins.clone();
                    // (What a call gives in registers is taken from them first.)
                    if !matches!(ins, Instr::Taken { .. }) {
                        instrs.append(&mut given_over);
                    }
                    if let Some(d) = instr_def_any(&ins).filter(|d| used_outside.contains(d))
                        && let Some(&fresh) = rename.get(&d).filter(|_| d != iv)
                    {
                        given_over.push(Instr::Copy { dst: d, src: fresh });
                    }
                    remap_uses(&mut ins, &|v| rename.get(&v).copied().unwrap_or(v));
                    // The latch's `Copy` back into the counter keeps the counter's own name, so
                    // that after the loop it holds the count, as it would have.
                    let keep = matches!(ins, Instr::Copy { dst, .. } if dst == iv);
                    if !keep {
                        remap_def_and_slot(&mut ins, &|v| if v == iv { v } else { rename.get(&v).copied().unwrap_or(v) }, 0);
                    }
                    instrs.push(ins);
                }
                instrs.append(&mut given_over);
                let map_target = |t: BlockId| -> BlockId {
                    if t == h {
                        if copy + 1 < trips as usize { block_of(copy + 1, body) } else { exit }
                    } else if let Some(&i) = index.get(&t) {
                        first_new + copy * per + i
                    } else {
                        t
                    }
                };
                let term = match f.blocks[b].term {
                    Terminator::Jump(t) => Terminator::Jump(map_target(t)),
                    Terminator::Branch { cond, then_bb, else_bb } => Terminator::Branch {
                        cond: rename.get(&cond).copied().unwrap_or(cond),
                        then_bb: map_target(then_bb),
                        else_bb: map_target(else_bb),
                    },
                    Terminator::Ret(Some((r, ty))) => Terminator::Ret(Some((rename.get(&r).copied().unwrap_or(r), ty))),
                    ref other => other.clone(),
                };
                let id = f.blocks.len();
                f.blocks.push(BasicBlock { id, instrs, term });
            }
        }
        // Into the first copy; the loop as it was is left unreached, for the clean-up to take.
        f.blocks[h].term = Terminator::Jump(block_of(0, body));
        return true;
    }
    false
}

/// Whether anything but the end of block `h` reads `v`.
fn used_outside_header(f: &IrFn, h: BlockId, v: VReg) -> bool {
    let mut read = false;
    for b in &f.blocks {
        b.instrs.iter().for_each(|i| crate::codegen::emit::for_each_use(i, |u| read |= u == v));
        if b.id != h {
            crate::codegen::emit::for_each_term_use(&b.term, |u| read |= u == v);
        }
    }
    read
}

/// The dominator tree of the blocks reachable from block 0.
///
/// Built by the Semi-NCA method (Georgiadis): each block's semidominator from a walk of the
/// blocks in the order a depth-first search first met them, last first, and its immediate
/// dominator from that by a walk up the tree so far. That takes time close to the size of the
/// graph whatever its shape. Meeting each block's predecessors in the tree (Cooper, Harvey and
/// Kennedy), which this replaced, walks from every predecessor up to the meeting point: a
/// `match` of N arms, which all jump to the block after it from N depths, cost N squared
/// (BUG 284). Keeping a full set of dominators per block costs the square of the block count
/// in memory and, on a long chain of branches, its cube in time.
pub(crate) struct DomTree {
    /// Immediate dominator of each block; `NONE` for block 0 and for unreachable blocks.
    idom: Vec<BlockId>,
    /// Entry and exit times of a walk over the tree: `a` dominates `b` exactly when `b`'s
    /// span lies inside `a`'s. Both are zero for unreachable blocks.
    enter: Vec<usize>,
    leave: Vec<usize>,
}

impl DomTree {
    const NONE: BlockId = usize::MAX;

    /// `preds[b]` lists the reachable predecessors of `b`; an edge may be listed twice.
    fn build(n: usize, preds: &[Few]) -> DomTree {
        let mut succs: Vec<Few> = vec![Few::new(); n];
        for (b, ps) in preds.iter().enumerate() {
            for &p in ps {
                succs[p].push(b);
            }
        }
        let mut idom = Self::immediate(n, preds, &succs);
        idom[0] = Self::NONE;

        let mut children: Vec<Few> = vec![Few::new(); n];
        for b in 1..n {
            if idom[b] != Self::NONE {
                children[idom[b]].push(b);
            }
        }
        let mut enter = vec![0usize; n];
        let mut leave = vec![0usize; n];
        let mut clock = 1;
        let mut stack: Vec<(BlockId, usize)> = vec![(0, 0)];
        enter[0] = clock;
        while let Some(&mut (b, ref mut next)) = stack.last_mut() {
            if let Some(&c) = children[b].get(*next) {
                *next += 1;
                clock += 1;
                enter[c] = clock;
                stack.push((c, 0));
            } else {
                clock += 1;
                leave[b] = clock;
                stack.pop();
            }
        }
        DomTree { idom, enter, leave }
    }

    /// The immediate dominator of each block reachable from block 0; `NONE` for the rest,
    /// and block 0 for itself.
    fn immediate(n: usize, preds: &[Few], succs: &[Few]) -> Vec<BlockId> {
        const NONE: usize = usize::MAX;
        // Blocks numbered as a depth-first search first meets them, without recursion: a
        // function can be one long chain. From here on a block is its number.
        let mut number = vec![NONE; n];
        let mut block: Vec<BlockId> = Vec::with_capacity(n);
        let mut parent: Vec<usize> = Vec::with_capacity(n);
        let mut stack: Vec<(BlockId, usize)> = vec![(0, 0)];
        number[0] = 0;
        block.push(0);
        parent.push(NONE);
        while let Some(&mut (b, ref mut next)) = stack.last_mut() {
            if let Some(&s) = succs[b].get(*next) {
                *next += 1;
                if number[s] == NONE {
                    number[s] = block.len();
                    block.push(s);
                    parent.push(number[b]);
                    stack.push((s, 0));
                }
            } else {
                stack.pop();
            }
        }
        let count = block.len();
        // `semi[w]`: the lowest-numbered block from which a path reaches `w` through blocks
        // numbered above `w` only. `label[v]`: the block with the lowest `semi` on the way from
        // `v` up to the root of its tree in the forest of blocks already seen, which `ancestor`
        // holds with its paths shortened as they are walked.
        let mut semi: Vec<usize> = (0..count).collect();
        let mut label: Vec<usize> = (0..count).collect();
        let mut ancestor = vec![NONE; count];
        let mut idom = vec![NONE; count];
        let mut path: Vec<usize> = Vec::new();
        for w in (1..count).rev() {
            for &p in &preds[block[w]] {
                let v = number[p];
                if v == NONE {
                    continue;
                }
                let lowest = if ancestor[v] == NONE {
                    v
                } else {
                    path.clear();
                    let mut x = v;
                    while ancestor[ancestor[x]] != NONE {
                        path.push(x);
                        x = ancestor[x];
                    }
                    for &y in path.iter().rev() {
                        let above = ancestor[y];
                        if semi[label[above]] < semi[label[y]] {
                            label[y] = label[above];
                        }
                        ancestor[y] = ancestor[above];
                    }
                    label[v]
                };
                if semi[lowest] < semi[w] {
                    semi[w] = semi[lowest];
                }
            }
            ancestor[w] = parent[w];
            idom[w] = parent[w];
        }
        // In rising order every block above `w` in the tree has its dominator already.
        for w in 1..count {
            let mut d = idom[w];
            while d > semi[w] {
                d = idom[d];
            }
            idom[w] = d;
        }
        let mut out = vec![NONE; n];
        out[0] = 0;
        for w in 1..count {
            out[block[w]] = block[idom[w]];
        }
        out
    }

    /// The same by meeting each block's predecessors in the tree so far, until nothing
    /// changes: the method `immediate` replaced, kept to check it against.
    #[cfg(test)]
    fn immediate_by_meeting(n: usize, preds: &[Few], succs: &[Few]) -> Vec<BlockId> {
        // Postorder from block 0.
        let mut order_no = vec![Self::NONE; n];
        let mut postorder: Vec<BlockId> = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut stack: Vec<(BlockId, usize)> = vec![(0, 0)];
        seen[0] = true;
        while let Some(&mut (b, ref mut next)) = stack.last_mut() {
            if let Some(&s) = succs[b].get(*next) {
                *next += 1;
                if !seen[s] {
                    seen[s] = true;
                    stack.push((s, 0));
                }
            } else {
                order_no[b] = postorder.len();
                postorder.push(b);
                stack.pop();
            }
        }
        let mut idom = vec![Self::NONE; n];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in postorder.iter().rev() {
                if b == 0 {
                    continue;
                }
                let mut meet = Self::NONE;
                for &p in &preds[b] {
                    if idom[p] == Self::NONE {
                        continue;
                    }
                    if meet == Self::NONE {
                        meet = p;
                        continue;
                    }
                    // Walk both up the tree, deeper one first, until they meet.
                    let (mut x, mut y) = (p, meet);
                    while x != y {
                        while order_no[x] < order_no[y] {
                            x = idom[x];
                        }
                        while order_no[y] < order_no[x] {
                            y = idom[y];
                        }
                    }
                    meet = x;
                }
                if meet != Self::NONE && idom[b] != meet {
                    idom[b] = meet;
                    changed = true;
                }
            }
        }
        idom
    }

    pub(crate) fn idom(&self, b: BlockId) -> Option<BlockId> {
        (self.idom[b] != Self::NONE).then_some(self.idom[b])
    }

    /// Whether every path from block 0 to `b` passes through `a`. A block dominates itself;
    /// an unreachable block dominates nothing and is dominated by nothing.
    pub(crate) fn reachable(&self, b: BlockId) -> bool {
        self.enter[b] != 0
    }

    pub(crate) fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        self.enter[a] != 0 && self.enter[b] != 0 && self.enter[a] <= self.enter[b] && self.leave[b] <= self.leave[a]
    }
}

/// For each block of `f`, the last block that every way to it goes through, for a tool that works on
/// the program as lowered. None for the first block and for what is never reached.
pub fn immediate_dominators(f: &IrFn) -> Vec<Option<BlockId>> {
    let (_, tree) = reachable_preds_and_doms(f);
    (0..f.blocks.len()).map(|b| tree.idom(b)).collect()
}

/// Dominator-tree correlated branch & constant-compare propagation:
/// When a branch edge `bb -> succ` is the sole predecessor of `succ`, propagates
/// the known truth value of `cond` (and any `v == const` / `v != const` equality
/// implied by `cond` for single-def SSA vregs) down the dominator subtree of `succ`,
/// folding redundant dominated branches and dependent scalar expressions.
fn propagate_branch_conditions_fn(f: &mut IrFn) -> bool {
    let n = f.blocks.len();
    if n < 2 {
        return false;
    }

    // 1. Count definitions per vreg (only single-def SSA vregs are safe to constrain)
    let mut def_count = vec![0usize; f.vreg_types.len()];
    for &(p, _) in &f.params {
        def_count[p] += 1;
    }
    let mut def_instr: HashMap<VReg, Instr> = HashMap::default();
    let mut base_consts: HashMap<VReg, i64> = HashMap::default();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                def_count[d] += 1;
                def_instr.insert(d, ins.clone());
            }
        }
    }
    for (&v, ins) in &def_instr {
        if def_count[v] == 1
            && let Instr::ConstInt { val, .. } = ins {
                base_consts.insert(v, *val);
            }
    }

    // 2. Build predecessor lists & reachability from block 0
    let mut preds: Vec<Few> = vec![Few::new(); n];
    let mut reachable = vec![false; n];
    let mut q = VecDeque::new();
    reachable[0] = true;
    q.push_back(0);
    while let Some(b) = q.pop_front() {
        match f.blocks[b].term {
            Terminator::Jump(t) if t < n => {
                preds[t].push(b);
                if !reachable[t] {
                    reachable[t] = true;
                    q.push_back(t);
                }
            }
            Terminator::Branch { then_bb, else_bb, .. } => {
                if then_bb < n {
                    preds[then_bb].push(b);
                    if !reachable[then_bb] {
                        reachable[then_bb] = true;
                        q.push_back(then_bb);
                    }
                }
                if else_bb < n && else_bb != then_bb {
                    preds[else_bb].push(b);
                    if !reachable[else_bb] {
                        reachable[else_bb] = true;
                        q.push_back(else_bb);
                    }
                }
            }
            _ => {}
        }
    }

    // 3. Immediate dominators, and from them the dominator tree's children
    let doms = DomTree::build(n, &preds);
    let mut dom_children: Vec<Vec<BlockId>> = vec![Vec::new(); n];
    for b in 1..n {
        if let Some(idom) = doms.idom(b) {
            dom_children[idom].push(b);
        }
    }

    // Helper: derive facts `(vreg, known_val)` implied by `cond == truthy`
    let derive_facts = |cond: VReg, truthy: bool, known: &HashMap<VReg, i64>| -> Vec<(VReg, i64)> {
        let mut facts = Vec::new();
        if def_count.get(cond).copied() == Some(1) {
            facts.push((cond, if truthy { 1 } else { 0 }));
            if let Some(ins) = def_instr.get(&cond) {
                match ins {
                    Instr::UnOp { op: UnaryOp::Not, src, .. } if def_count.get(*src).copied() == Some(1) => {
                        facts.push((*src, if truthy { 0 } else { 1 }));
                    }
                    Instr::BinOp { op, lhs, rhs, ty: IrTy::I64, .. } => {
                        let implies_eq = (*op == BinaryOp::Eq && truthy) || (*op == BinaryOp::Ne && !truthy);
                        if implies_eq {
                            if let Some(&k) = known.get(rhs) {
                                if def_count.get(*lhs).copied() == Some(1) {
                                    facts.push((*lhs, k));
                                }
                            } else if let Some(&k) = known.get(lhs)
                                && def_count.get(*rhs).copied() == Some(1) {
                                    facts.push((*rhs, k));
                                }
                        }
                    }
                    _ => {}
                }
            }
        }
        facts
    };

    // 5. DFS walk over the dominator tree propagating known constants
    let mut changed = false;
    /// Given a branch condition and which way the branch went, the constants that follow.
    type DeriveFacts<'a> = dyn Fn(VReg, bool, &HashMap<VReg, i64>) -> Vec<(VReg, i64)> + 'a;
    fn dfs(
        b: BlockId,
        f: &mut IrFn,
        preds: &[Few],
        dom_children: &[Vec<BlockId>],
        def_count: &[usize],
        derive_facts: &DeriveFacts<'_>,
        known: &mut HashMap<VReg, i64>,
        changed: &mut bool,
    ) {
        let mut local_added: Vec<(VReg, Option<i64>)> = Vec::new();

        // Fold instructions in block `b` using `known`
        for ins in &mut f.blocks[b].instrs {
            let folded: Option<(VReg, i64)> = match ins {
                Instr::ConstInt { dst, val } if def_count[*dst] == 1 => {
                    let prev = known.insert(*dst, *val);
                    local_added.push((*dst, prev));
                    None
                }
                Instr::Copy { dst, src } => known.get(src).copied().map(|v| (*dst, v)),
                Instr::AddImm { dst, src, imm } => {
                    known.get(src).copied().map(|v| (*dst, v.wrapping_add(*imm)))
                }
                Instr::MulImm { dst, src, imm } => {
                    known.get(src).copied().map(|v| (*dst, v.wrapping_mul(*imm as i64)))
                }
                Instr::DivImm { dst, src, divisor, signed, rem } => known
                    .get(src)
                    .and_then(|&v| fold_div_imm(v, *divisor, *signed, *rem))
                    .map(|r| (*dst, r)),
                Instr::ShlImm { dst, src, shift } => {
                    known.get(src).copied().map(|v| (*dst, v.wrapping_shl(*shift as u32)))
                }
                Instr::ShrImm { dst, src, shift, signed } => known.get(src).copied().map(|v| {
                    let r = if *signed {
                        v.wrapping_shr(*shift as u32)
                    } else {
                        ((v as u64).wrapping_shr(*shift as u32)) as i64
                    };
                    (*dst, r)
                }),
                Instr::UnOp { dst, op, src, ty: IrTy::I64 } => {
                    known.get(src).copied().map(|v| match op {
                        UnaryOp::Neg => (*dst, v.wrapping_neg()),
                        UnaryOp::Not => (*dst, if v == 0 { 1 } else { 0 }),
                        UnaryOp::BitNot => (*dst, !v),
                    })
                }
                Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed } => {
                    if let (Some(&a), Some(&c)) = (known.get(lhs), known.get(rhs)) {
                        fold_int_binop(*op, a, c, *signed).map(|r| (*dst, r))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((d, val)) = folded {
                *ins = Instr::ConstInt { dst: d, val };
                *changed = true;
                if def_count[d] == 1 {
                    let prev = known.insert(d, val);
                    local_added.push((d, prev));
                }
            }
        }

        // Fold terminator branch if its condition is known
        let mut edge_facts: Vec<(BlockId, Vec<(VReg, i64)>)> = Vec::new();
        if let Terminator::Branch { cond, then_bb, else_bb } = f.blocks[b].term {
            if let Some(&v) = known.get(&cond) {
                f.blocks[b].term = Terminator::Jump(if v != 0 { then_bb } else { else_bb });
                *changed = true;
            } else {
                if then_bb != else_bb {
                    if then_bb < preds.len() && preds[then_bb].len() == 1 && preds[then_bb][0] == b {
                        edge_facts.push((then_bb, derive_facts(cond, true, known)));
                    }
                    if else_bb < preds.len() && preds[else_bb].len() == 1 && preds[else_bb][0] == b {
                        edge_facts.push((else_bb, derive_facts(cond, false, known)));
                    }
                }
            }
        }

        for &child in &dom_children[b] {
            let mut edge_saved: Vec<(VReg, Option<i64>)> = Vec::new();
            if let Some((_, facts)) = edge_facts.iter().find(|(t, _)| *t == child) {
                for &(vr, val) in facts {
                    let prev = known.insert(vr, val);
                    edge_saved.push((vr, prev));
                }
            }
            dfs(child, f, preds, dom_children, def_count, derive_facts, known, changed);
            for (vr, prev) in edge_saved.into_iter().rev() {
                match prev {
                    Some(v) => { known.insert(vr, v); }
                    None => { known.remove(&vr); }
                }
            }
        }

        for (vr, prev) in local_added.into_iter().rev() {
            match prev {
                Some(v) => { known.insert(vr, v); }
                None => { known.remove(&vr); }
            }
        }
    }

    let mut known = base_consts;
    dfs(0, f, &preds, &dom_children, &def_count, &derive_facts, &mut known, &mut changed);
    changed
}

/// Unroll small single-block constant-trip-count leaf loops (`<= 8` iterations)
/// into straight-line SSA-renamed code, unlocking constant folding, LVN, and
/// complete branch elimination.
fn unroll_small_loops_fn(f: &mut IrFn) -> bool {
    const MAX_TRIPS: i64 = 8;
    const MAX_BODY_INSTRS: usize = 24;
    const MAX_UNROLLED_INSTRS: usize = 96;
    /// The two for a loop that works on rows, an instruction of which does what eight would.
    const MAX_ROW_BODY: usize = 48;
    const MAX_UNROLLED_ROWS: usize = 288;

    let n = f.blocks.len();
    if n < 3 {
        return false;
    }

    // Build predecessor lists
    let mut preds: Vec<Few> = vec![Few::new(); n];
    for (bid, bb) in f.blocks.iter().enumerate() {
        match bb.term {
            Terminator::Jump(t) if t < n => preds[t].push(bid),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                if then_bb < n {
                    preds[then_bb].push(bid);
                }
                if else_bb < n && else_bb != then_bb {
                    preds[else_bb].push(bid);
                }
            }
            _ => {}
        }
    }

    // Global single-def integer constants (for bounds defined in entry/preheader)
    let mut def_count = vec![0usize; f.vreg_types.len()];
    for &(p, _) in &f.params {
        def_count[p] += 1;
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                def_count[d] += 1;
            }
        }
    }
    let mut global_consts: HashMap<VReg, i64> = HashMap::default();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::ConstInt { dst, val } = *ins
                && def_count[dst] == 1 {
                    global_consts.insert(dst, val);
                }
        }
    }

    // Which blocks use each value: up to three distinct blocks, or "many". Computed once,
    // so that looking at each loop costs time for that loop only, not for the function.
    let nv0 = f.vreg_types.len();
    let mut use_blocks: Vec<[usize; 3]> = vec![[usize::MAX; 3]; nv0];
    let mut use_count: Vec<u8> = vec![0; nv0];
    {
        let mut note = |v: VReg, bid: usize| {
            if v >= nv0 || use_count[v] == 4 || use_blocks[v][..use_count[v] as usize].contains(&bid) {
                return;
            }
            if use_count[v] < 3 {
                use_blocks[v][use_count[v] as usize] = bid;
                use_count[v] += 1;
            } else {
                use_count[v] = 4;
            }
        };
        let mut used = Few::<4>::new();
        for (bid, bb) in f.blocks.iter().enumerate() {
            for ins in &bb.instrs {
                used.clear();
                collect_used_vregs(ins, &mut used);
                for &u in &used {
                    note(u, bid);
                }
            }
            match bb.term {
                Terminator::Branch { cond: c, .. } => note(c, bid),
                Terminator::Ret(Some((r, _))) => note(r, bid),
                _ => {}
            }
        }
    }
    let used_outside = |v: VReg, a: usize, b: usize| -> bool {
        v < nv0
            && (use_count[v] == 4 || use_blocks[v][..use_count[v] as usize].iter().any(|&x| x != a && x != b))
    };

    let mut changed = false;

    for header in 0..n {
        if preds[header].len() != 2 {
            continue;
        }
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = f.blocks[header].term
        else {
            continue;
        };

        // Identify single-block body whose only predecessor is `header` and that jumps back to `header`
        let (body, exit) = if then_bb != header
            && preds[then_bb].len() == 1
            && preds[then_bb][0] == header
            && matches!(f.blocks[then_bb].term, Terminator::Jump(t) if t == header)
        {
            (then_bb, else_bb)
        } else {
            continue;
        };

        let pre = if preds[header][0] == body {
            preds[header][1]
        } else if preds[header][1] == body {
            preds[header][0]
        } else {
            continue;
        };

        if !matches!(f.blocks[pre].term, Terminator::Jump(t) if t == header) {
            continue;
        }

        // Body must be small and contain no calls
        let body_len = code_len(&f.blocks[body].instrs);
        let on_rows = f.blocks[body].instrs.iter().any(|i| instr_def_any(i).is_some_and(|d| matches!(f.vreg_types[d], IrTy::Wide { .. })));
        let (most, most_in_all) = if on_rows { (MAX_ROW_BODY, MAX_UNROLLED_ROWS) } else { (MAX_BODY_INSTRS, MAX_UNROLLED_INSTRS) };
        if body_len == 0 || body_len > most {
            continue;
        }
        let has_call = f.blocks[body].instrs.iter().any(|ins| {
            matches!(
                ins,
                Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. }
            )
        });
        if has_call {
            continue;
        }

        // Header must be pure and none of its defined vregs may be used outside `header`
        if f.blocks[header]
            .instrs
            .iter()
            .any(|ins| !ins.is_mark() && pure_dst(ins).is_none())
        {
            continue;
        }
        let mut header_defs: HashSet<VReg> = HashSet::default();
        for ins in &f.blocks[header].instrs {
            if let Some(d) = instr_def_any(ins) {
                header_defs.insert(d);
            }
        }
        let header_def_escapes = header_defs.iter().any(|&d| used_outside(d, header, header));
        if header_def_escapes {
            continue;
        }

        // Find comparison in header: `cond = BinOp { op: Lt | Le, lhs: iv, rhs: bound_reg, ty: I64 }`
        // (Here and below, what a value is known to hold goes when it is written again: BUG 484.)
        let mut header_consts = HashMap::default();
        let mut cmp_info: Option<(BinaryOp, VReg, Option<i64>)> = None;
        for ins in &f.blocks[header].instrs {
            if let Some(d) = instr_def_any(ins) {
                header_consts.remove(&d);
            }
            match *ins {
                Instr::ConstInt { dst, val } => {
                    header_consts.insert(dst, val);
                }
                Instr::BinOp {
                    dst,
                    op,
                    lhs,
                    rhs,
                    ty: IrTy::I64,
                    signed: true,
                } if dst == cond && matches!(op, BinaryOp::Lt | BinaryOp::Le) => {
                    cmp_info = Some((op, lhs, header_consts.get(&rhs).or_else(|| global_consts.get(&rhs)).copied()));
                }
                _ => {}
            }
        }
        let Some((cmp_op, iv, bound)) = cmp_info else {
            continue;
        };
        if header_defs.contains(&iv) {
            continue;
        }
        let Some(bound_val) = bound else {
            continue;
        };

        // Find constant start value of `iv` in `pre` (must be last write to `iv` in `pre`)
        let mut start_val: Option<i64> = None;
        let mut pre_consts = HashMap::default();
        for ins in &f.blocks[pre].instrs {
            if let Some(d) = instr_def_any(ins) {
                pre_consts.remove(&d);
            }
            match *ins {
                Instr::ConstInt { dst, val } => {
                    pre_consts.insert(dst, val);
                    if dst == iv {
                        start_val = Some(val);
                    }
                }
                Instr::Copy { dst, src } if dst == iv => {
                    start_val = pre_consts.get(&src).or_else(|| global_consts.get(&src)).copied();
                }
                _ => {
                    if instr_def_any(ins) == Some(iv) {
                        start_val = None;
                    }
                }
            }
        }
        let Some(start_val) = start_val else {
            continue;
        };

        // Find constant positive step update of `iv` in `body` (must be the ONLY write to `iv` in `body`)
        let mut body_consts = HashMap::default();
        let mut add_results: HashMap<VReg, (VReg, i64)> = HashMap::default();
        let mut iv_writes = 0usize;
        let mut step_val: Option<i64> = None;
        for ins in &f.blocks[body].instrs {
            if let Some(d) = instr_def_any(ins) {
                body_consts.remove(&d);
                add_results.remove(&d);
            }
            match *ins {
                Instr::ConstInt { dst, val } => {
                    body_consts.insert(dst, val);
                }
                Instr::AddImm { dst, src, imm } => {
                    if dst == iv {
                        iv_writes += 1;
                        if src == iv {
                            step_val = Some(imm);
                        }
                    } else if src == iv {
                        add_results.insert(dst, (iv, imm));
                    }
                }
                Instr::BinOp {
                    dst,
                    op: BinaryOp::Add,
                    lhs,
                    rhs,
                    ty: IrTy::I64,
                    signed: _,
                } => {
                    let s = if lhs == iv {
                        body_consts.get(&rhs).or_else(|| global_consts.get(&rhs)).copied()
                    } else if rhs == iv {
                        body_consts.get(&lhs).or_else(|| global_consts.get(&lhs)).copied()
                    } else {
                        None
                    };
                    if dst == iv {
                        iv_writes += 1;
                        step_val = s;
                    } else if let Some(sv) = s {
                        add_results.insert(dst, (iv, sv));
                    }
                }
                Instr::Copy { dst, src } if dst == iv => {
                    iv_writes += 1;
                    if let Some(&(base, sv)) = add_results.get(&src)
                        && base == iv {
                            step_val = Some(sv);
                        }
                }
                _ => {
                    if instr_def_any(ins) == Some(iv) {
                        iv_writes += 1;
                        step_val = None;
                    }
                }
            }
        }
        if iv_writes != 1 {
            continue;
        }
        let Some(step) = step_val else {
            continue;
        };
        if step <= 0 {
            continue;
        }

        // Compute exact trip count safely
        let trips = match cmp_op {
            BinaryOp::Lt => {
                if start_val >= bound_val {
                    0
                } else {
                    let Some(diff) = bound_val.checked_sub(start_val) else {
                        continue;
                    };
                    let Some(num) = diff.checked_add(step - 1) else {
                        continue;
                    };
                    num / step
                }
            }
            BinaryOp::Le => {
                if start_val > bound_val {
                    0
                } else {
                    let Some(diff) = bound_val.checked_sub(start_val) else {
                        continue;
                    };
                    (diff / step) + 1
                }
            }
            _ => continue,
        };

        if trips > MAX_TRIPS || (trips as usize) * body_len > most_in_all {
            continue;
        }
        // A counter that goes round (`+%`) is below the bound again, and takes more turns than these (BUG 784).
        if step.checked_mul(trips).and_then(|by| start_val.checked_add(by)).is_none() {
            continue;
        }

        // Unroll `body` `trips` times with fresh SSA vreg renaming per iteration
        let body_instrs = f.blocks[body].instrs.clone();

        // The values whose last one is written back: those used outside `{header, body}`, and those
        // a turn reads before it writes them, which this same code goes on from when a loop around
        // it comes to it again (BUG 552). The counter is set anew each time.
        let carried = read_first(&body_instrs);
        let live_out = |v: VReg| used_outside(v, header, body) || (v != iv && carried.contains(&v));

        let mut unrolled: Vec<Instr> = Vec::with_capacity((trips as usize) * body_len + 4);
        let mut remap: HashMap<VReg, VReg> = HashMap::default();

        for _ in 0..trips {
            for orig_ins in &body_instrs {
                let mut ins = orig_ins.clone();
                remap_uses(&mut ins, &|v| remap.get(&v).copied().unwrap_or(v));
                if let Some(orig_dst) = instr_def_any(&ins) {
                    let new_dst = f.vreg_types.len();
                    let ty = f.vreg_types[orig_dst];
                    f.vreg_types.push(ty);
                    remap_def_and_slot(&mut ins, &|_| new_dst, 0);
                    remap.insert(orig_dst, new_dst);
                }
                unrolled.push(ins);
            }
        }

        // Write back final values of any vregs live after the loop
        let mut writebacks: Vec<(VReg, VReg)> = remap
            .into_iter()
            .filter(|(orig, _)| live_out(*orig))
            .collect();
        writebacks.sort_by_key(|(orig, _)| *orig);
        for (orig, final_v) in writebacks {
            unrolled.push(Instr::Copy {
                dst: orig,
                src: final_v,
            });
        }

        f.blocks[header].instrs = unrolled;
        f.blocks[header].term = Terminator::Jump(exit);
        f.blocks[body].instrs.clear();
        f.blocks[body].term = Terminator::None;
        // Every eligible loop is unrolled in this round: the loops found are separate blocks,
        // and unrolling one leaves the others' blocks, edges and uses as they were.
        changed = true;
    }

    changed
}

/// The values that `instrs`, run in order, read as they were before the first of them.
fn read_first(instrs: &[Instr]) -> HashSet<VReg> {
    let mut read = HashSet::default();
    let mut written: HashSet<VReg> = HashSet::default();
    let mut used = Few::<4>::new();
    for ins in instrs {
        used.clear();
        collect_used_vregs(ins, &mut used);
        read.extend(used.iter().copied().filter(|u| !written.contains(u)));
        written.extend(instr_def_any(ins));
    }
    read
}

/// Remove a pure definition of a value that the same block writes again before anything
/// reads it. A record literal is zeroed and then has its fields set; once the fields are
/// promoted to values, a field the zeroing did not get removed for (a record with padding
/// keeps it) is written twice in a row. With two definitions it is no constant to the passes
/// that follow, and in a long function thousands of such fields stay live from where their
/// records are made to where they are read.
pub(crate) fn remove_dead_redefinitions(f: &mut IrFn) {
    let mut used = Few::<4>::new();
    let mut overwritten: HashSet<VReg> = HashSet::default();
    for bb in &mut f.blocks {
        // Walking backwards: the values written further on with nothing reading them in
        // between. Nothing is written after the block's last instruction.
        overwritten.clear();
        let mut dead = vec![false; bb.instrs.len()];
        for (k, ins) in bb.instrs.iter().enumerate().rev() {
            if let Some(d) = pure_dst(ins)
                && overwritten.contains(&d)
            {
                dead[k] = true;
                continue;
            }
            if let Some(d) = instr_def_any(ins) {
                overwritten.insert(d);
            }
            used.clear();
            collect_used_vregs(ins, &mut used);
            for u in &used {
                overwritten.remove(u);
            }
        }
        if dead.contains(&true) {
            let mut k = 0;
            bb.instrs.retain(|_| {
                k += 1;
                !dead[k - 1]
            });
        }
    }
}

/// Remove what is written to a value that every way on writes again, or leaves, before reading it.
/// `dce_fn` takes away what nothing reads at all; a value written in several places is read
/// somewhere, and one of its writes may still be for nothing: the `bool` of an `a && b` on the way
/// that leaves the test of it out (`thread_known_edges`).
fn remove_dead_writes(f: &mut IrFn) {
    let mut defs = vec![0u32; f.vreg_types.len()];
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Some(d) = instr_def_any(ins) {
            defs[d] += 1;
        }
    }
    // Only values written in several places are followed, by a bit each.
    let mut bit: Vec<Option<usize>> = vec![None; defs.len()];
    let mut count = 0;
    for (v, &n) in defs.iter().enumerate() {
        if n > 1 {
            bit[v] = Some(count);
            count += 1;
        }
    }
    if count == 0 {
        return;
    }
    let words = count.div_ceil(64);
    let place: HashMap<BlockId, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    // What is read before it is written, from the start of each block on.
    let mut live_in = vec![vec![0u64; words]; f.blocks.len()];
    let at_end = |b: &BasicBlock, live_in: &[Vec<u64>]| -> Vec<u64> {
        let mut live = vec![0u64; words];
        for t in ways_on(&b.term) {
            for (a, b) in live.iter_mut().zip(&live_in[place[&t]]) {
                *a |= *b;
            }
        }
        crate::codegen::emit::for_each_term_use(&b.term, |u| {
            if let Some(k) = bit[u] {
                live[k / 64] |= 1 << (k % 64);
            }
        });
        live
    };
    // One instruction, backwards: whether what it writes is read.
    let step = |ins: &Instr, live: &mut [u64]| -> bool {
        let mut read = true;
        if let Some(k) = instr_def_any(ins).and_then(|d| bit[d]) {
            read = live[k / 64] >> (k % 64) & 1 == 1;
            live[k / 64] &= !(1 << (k % 64));
        }
        if read || pure_dst(ins).is_none() {
            crate::codegen::emit::for_each_use(ins, |u| {
                if let Some(k) = bit[u] {
                    live[k / 64] |= 1 << (k % 64);
                }
            });
        }
        read
    };
    loop {
        let mut changed = false;
        for i in (0..f.blocks.len()).rev() {
            let b = &f.blocks[i];
            let mut live = at_end(b, &live_in);
            for ins in b.instrs.iter().rev() {
                step(ins, &mut live);
            }
            if live != live_in[i] {
                live_in[i] = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for i in 0..f.blocks.len() {
        let mut live = at_end(&f.blocks[i], &live_in);
        let mut k = f.blocks[i].instrs.len();
        while k > 0 {
            k -= 1;
            let ins = &f.blocks[i].instrs[k];
            let pure = pure_dst(ins).is_some();
            if !step(ins, &mut live) && pure {
                f.blocks[i].instrs.remove(k);
            }
        }
    }
}

/// Remove a load nothing reads, where its block still goes to memory by the same address, within a
/// page: an address that is none stops the program at that one, as it would have at this. A record
/// given back is loaded whole before its caller, written around it, is seen to read one field.
fn drop_unread_loads(f: &mut IrFn) {
    let defs = count_defs(f);
    let mut from: HashMap<VReg, (VReg, i64)> = HashMap::default();
    let mut read = vec![false; f.vreg_types.len()];
    let mut used = Few::<4>::new();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::AddImm { dst, src, imm } = *ins
                && defs[dst] == 1
                && defs[src] == 1
            {
                from.insert(dst, (src, imm));
            }
            used.clear();
            collect_used_vregs(ins, &mut used);
            for &u in &used {
                read[u] = true;
            }
        }
        crate::codegen::emit::for_each_term_use(&bb.term, |u| read[u] = true);
    }
    let place = |mut v: VReg| {
        let mut off = 0i64;
        while let Some(&(src, imm)) = from.get(&v) {
            (v, off) = (src, off.wrapping_add(imm));
        }
        (v, off)
    };
    for bb in &mut f.blocks {
        if !bb.instrs.iter().any(|i| matches!(*i, Instr::Load { dst, .. } if !read[dst])) {
            continue;
        }
        let kept: Vec<(VReg, i64)> = bb.instrs.iter().filter_map(|i| match *i {
            Instr::Load { dst, addr, .. } if read[dst] && defs[addr] == 1 => Some(place(addr)),
            Instr::Store { addr, .. } if defs[addr] == 1 => Some(place(addr)),
            _ => None,
        }).collect();
        let near = |addr: VReg| {
            let (base, off) = place(addr);
            defs[addr] == 1 && kept.iter().any(|&(b, o)| b == base && (o - off).abs() < 4096)
        };
        bb.instrs.retain(|i| !matches!(*i, Instr::Load { dst, addr, .. } if !read[dst] && near(addr)));
    }
}

pub(crate) fn dce_fn(f: &mut IrFn) {
    loop {
        let mut used: HashSet<VReg> = HashSet::default();
        let mut reads = Few::<4>::new();
        for bb in &f.blocks {
            for ins in &bb.instrs {
                reads.clear();
                collect_used_vregs(ins, &mut reads);
                used.extend(reads.iter().copied());
            }
            crate::codegen::emit::for_each_term_use(&bb.term, |u| {
                used.insert(u);
            });
        }
        let mut removed = 0usize;
        for bb in &mut f.blocks {
            let before = bb.instrs.len();
            let gone = |ins: &Instr| if let Instr::Taken { dst, .. } = ins { Some(*dst) } else { pure_dst(ins) };
            bb.instrs.retain(|ins| match gone(ins) {
                Some(d) => used.contains(&d),
                None => true,
            });
            removed += before - bb.instrs.len();
        }
        if removed == 0 {
            // A call stays for what it does; a result nothing reads is not kept: the code
            // generator would move it out of RAX into a register or a slot for nothing.
            for bb in &mut f.blocks {
                for ins in &mut bb.instrs {
                    if let Instr::Call { dst, .. } | Instr::CallExtern { dst, .. } | Instr::CallIndirect { dst, .. } = ins
                        && dst.is_some_and(|d| !used.contains(&d))
                    {
                        *dst = None;
                    }
                }
            }
            break;
        }
    }
}

/// Resolve a chain of empty trampoline blocks (no code, then `Terminator::Jump(next)`),
/// stopping safely if a self-loop or empty cycle is encountered.
fn resolve_trampoline(blocks: &[BasicBlock], mut cur: BlockId) -> BlockId {
    let limit = blocks.len();
    for _ in 0..limit {
        let bb = &blocks[cur];
        if !no_code(&bb.instrs) {
            break;
        }
        match bb.term {
            Terminator::Jump(next) if next != cur => cur = next,
            _ => break,
        }
    }
    cur
}

/// A block that ends `Jump(b)`, where `b` is a few pure instructions and a branch whose
/// condition the constants the block has just set decide, does `b`'s instructions itself and
/// jumps to the side taken (BUGS 192). An iterator's `next` sets its optional's flag to a
/// constant on each way out, and the loop tests it straight after: threaded, the loop is the
/// one written by hand. The copies keep every value `b` would have made,
/// so this is right whatever else reads them; dead-code elimination removes the rest. Each
/// block's jump is moved a few times a call at the most, so a loop that constants decide for ever
/// cannot grow a block without end. A loop's
/// header is left alone: entering a loop whose first test constants decide would turn it into
/// one tested at the bottom, which the unrolling of small loops does not recognise.
///
/// The test may come after a block or two where other ways meet and that only copy values: the inner
/// `if` of `if a < b { -1 } else if a > b { 1 } else { 0 }` meets itself before it meets the outer one,
/// and whoever asks `cmp(a, b) < 0` asks after both.
fn thread_known_branches(f: &mut IrFn) -> bool {
    /// How many instructions are done again that do not come to a constant, and how many are read.
    const MAX_COPIED: usize = 4;
    const MAX_READ: usize = 12;
    const MAX_PASSED: usize = 3;
    /// How many tests a block goes past: two or three may ask in turn about what it has set.
    const MAX_MOVES: u8 = 4;
    let mut changed = false;
    // A round finds, under one dominator tree, every jump that can go past the test it reaches,
    // and makes those that share the first one's test. A function that sets a constant on many
    // paths to one test (a `match` of constants whose result is tested) is then done in one
    // round; a tree built again after every jump made it the cube of its arms (BUG 327).
    let mut moved = vec![0u8; f.blocks.len()];
    loop {
    let mut doms: Option<(Vec<Few>, DomTree)> = None;
    let mut found: Vec<(BlockId, Few, BlockId)> = Vec::new();
    for (p, _) in moved.iter().enumerate().filter(|(_, moved)| **moved < MAX_MOVES) {
        let Terminator::Jump(mut b) = f.blocks[p].term else { continue };
        let mut passed = Few::new();
        let mut read = 0;
        let test = loop {
            read += code_len(&f.blocks[b].instrs);
            if b == p || passed.contains(&b) || passed.len() == MAX_PASSED || read > MAX_READ {
                break None;
            }
            passed.push(b);
            match f.blocks[b].term {
                Terminator::Branch { cond, then_bb, else_bb } => break Some((cond, then_bb, else_bb)),
                Terminator::Jump(next) => b = next,
                _ => break None,
            }
        };
        let Some((cond, then_bb, else_bb)) = test else { continue };
        // A loop's header dominates a block that jumps back to it.
        let (preds, tree) = doms.get_or_insert_with(|| reachable_preds_and_doms(f));
        if passed.iter().any(|&b| preds[b].iter().any(|&q| tree.dominates(b, q))) {
            continue;
        }
        // The constants in registers where `p` ends.
        let mut known: HashMap<VReg, i64> = HashMap::default();
        for ins in &f.blocks[p].instrs {
            match ins {
                Instr::ConstInt { dst, val } => {
                    known.insert(*dst, *val);
                }
                Instr::Copy { dst, src } if known.contains_key(src) => {
                    let v = known[src];
                    known.insert(*dst, v);
                }
                Instr::Trunc { dst, src, size, signed } if known.contains_key(src) => {
                    let v = cut_to(known[src], *size, *signed);
                    known.insert(*dst, v);
                }
                other => {
                    if let Some(d) = instr_def_any(other) {
                        known.remove(&d);
                    }
                }
            }
        }
        if known.is_empty() {
            continue;
        }
        // The instructions passed, with those constants: all must be pure.
        let mut pure = true;
        let mut copied = 0;
        for ins in passed.iter().flat_map(|&b| &f.blocks[b].instrs).filter(|i| !i.is_mark()) {
            let Some(d) = pure_dst(ins) else {
                pure = false;
                break;
            };
            let value = match ins {
                Instr::ConstInt { val, .. } => Some(*val),
                Instr::Copy { src, .. } => known.get(src).copied(),
                Instr::Trunc { src, size, signed, .. } => known.get(src).map(|&v| cut_to(v, *size, *signed)),
                Instr::UnOp { op: UnaryOp::Not, src, ty: IrTy::I64, .. } => known.get(src).map(|&v| i64::from(v == 0)),
                Instr::BinOp { op, lhs, rhs, ty: IrTy::I64, signed, .. }
                    if matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge) =>
                {
                    match (known.get(lhs), known.get(rhs)) {
                        (Some(&a), Some(&c)) => fold_int_binop(*op, a, c, *signed),
                        _ => None,
                    }
                }
                _ => None,
            };
            match value {
                Some(v) => {
                    known.insert(d, v);
                }
                None => {
                    known.remove(&d);
                    copied += 1;
                }
            }
        }
        if !pure || copied > MAX_COPIED {
            continue;
        }
        let Some(&c) = known.get(&cond) else { continue };
        let target = if c != 0 { then_bb } else { else_bb };
        if passed.contains(&target) {
            continue;
        }
        found.push((p, passed, target));
    }
    let Some(test) = found.first().and_then(|(_, passed, _)| passed.last().copied()) else { break };
    // The jumps to one test go together. Taking jumps away from a block that heads no loop
    // leaves it heading none: the paths that avoid it only grow in number. A jump to another
    // test waits for the next round's tree, since a new edge may close a loop round that one.
    found.retain(|(_, passed, _)| passed.last() == Some(&test));
    found.iter().flat_map(|(_, passed, _)| passed).for_each(|&b| frame_addresses_first(f, b));
    // One jump may go past a block whose own jump goes too: what it does again is that block as it was,
    // so all are read before any is written.
    let again: Vec<Vec<Instr>> = found.iter().map(|(_, passed, _)| passed.iter().flat_map(|&b| f.blocks[b].instrs.clone()).collect()).collect();
    for (&(p, _, target), again) in found.iter().zip(again) {
        f.blocks[p].instrs.extend(again);
        f.blocks[p].term = Terminator::Jump(target);
        moved[p] += 1;
    }
    changed = true;
    }
    changed
}

/// The lowest `size` of `v`, with its sign or none.
fn cut_to(v: i64, size: MemSize, signed: bool) -> i64 {
    let bits = (mem_size_bytes(size) * 8) as u32;
    if bits >= 64 {
        v
    } else if signed {
        (v << (64 - bits)) >> (64 - bits)
    } else {
        v & ((1i64 << bits) - 1)
    }
}

/// Take the addresses in the frame that block `b` works out to the start of the function, where they are
/// the same, before its instructions are written a second time: what follows a slot by its address counts
/// on that being written in one place (BUG 507).
fn frame_addresses_first(f: &mut IrFn, b: BlockId) {
    if b == 0 || !f.blocks[b].instrs.iter().any(|i| matches!(i, Instr::SlotAddr { .. })) {
        return;
    }
    let mut taken: Vec<VReg> = Vec::new();
    let defs = count_defs(f);
    let (first, rest) = std::mem::take(&mut f.blocks[b].instrs).into_iter().partition(|ins| match *ins {
        Instr::SlotAddr { dst, .. } if defs[dst] == 1 => {
            taken.push(dst);
            true
        }
        Instr::AddImm { dst, src, .. } if defs[dst] == 1 && taken.contains(&src) => {
            taken.push(dst);
            true
        }
        _ => false,
    });
    f.blocks[b].instrs = rest;
    let first: Vec<Instr> = first;
    f.blocks[0].instrs.splice(0..0, first);
}

/// Send each way out of a branch past a second test whose answer it settles. `a && b` sets a `bool`
/// to `a`, goes on to `b` where `a` holds, and tests the `bool` where the ways meet again; the way
/// on which `a` did not hold has the answer already. The block passed over may only set values that
/// are then constants, which are set before the branch, where nothing on the other way reads them.
fn thread_known_edges(f: &mut IrFn) -> bool {
    const MAX_PASSED: usize = 3;
    let place: HashMap<BlockId, usize> = (0..f.blocks.len()).map(|b| (b, b)).collect();
    let mut changed = false;
    let (preds, tree) = reachable_preds_and_doms(f);
    let heads_loop: Vec<bool> = (0..f.blocks.len()).map(|b| preds[b].iter().any(|&q| tree.dominates(b, q))).collect();
    for p in 0..f.blocks.len() {
        // Each way on may be moved as often as there is another test behind the one it passed.
        for _ in 0..8 {
            let Terminator::Branch { cond, then_bb, else_bb } = f.blocks[p].term else { break };
            if then_bb == else_bb {
                break;
            }
            // What is known where the block ends: the constants, and which values are the condition.
            let mut known: HashMap<VReg, i64> = HashMap::default();
            let mut is_cond: HashSet<VReg> = HashSet::from_iter([cond]);
            let mut exact = false;
            for ins in &f.blocks[p].instrs {
                let Some(d) = instr_def_any(ins) else { continue };
                if d == cond {
                    is_cond = HashSet::from_iter([cond]);
                    exact = matches!(ins, Instr::BinOp { op: BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge, .. })
                        || matches!(ins, Instr::UnOp { op: UnaryOp::Not, .. });
                    known.remove(&d);
                    continue;
                }
                let same = matches!(ins, Instr::Copy { src, .. } if is_cond.contains(src));
                let value = match ins {
                    Instr::ConstInt { val, .. } => Some(*val),
                    Instr::Copy { src, .. } => known.get(src).copied(),
                    _ => None,
                };
                if same { is_cond.insert(d) } else { is_cond.remove(&d) };
                match value {
                    Some(v) => known.insert(d, v),
                    None => known.remove(&d),
                };
            }
            let mut moved = false;
            for (to, other, holds) in [(then_bb, else_bb, true), (else_bb, then_bb, false)] {
                let b = &f.blocks[to];
                let Terminator::Branch { cond: second, then_bb: yes, else_bb: no } = b.term else { continue };
                if to == p || heads_loop[to] || code_len(&b.instrs) > MAX_PASSED {
                    continue;
                }
                let mut here = known.clone();
                // Any number that is not 0 holds; a comparison's is 1. Where which one it is is not
                // known, only a block that does nothing but ask again is passed.
                let exactly = !holds || exact;
                if exactly {
                    here.extend(is_cond.iter().map(|&v| (v, holds as i64)));
                } else if !is_cond.contains(&second) || !no_code(&b.instrs) {
                    continue;
                }
                let mut set: Vec<(VReg, Option<i64>)> = Vec::new();
                let mut pure = true;
                for ins in b.instrs.iter().filter(|i| !i.is_mark()) {
                    let Some(d) = pure_dst(ins) else {
                        pure = false;
                        break;
                    };
                    let value = match ins {
                        Instr::ConstInt { val, .. } => Some(*val),
                        Instr::Copy { src, .. } => here.get(src).copied(),
                        Instr::UnOp { op: UnaryOp::Not, src, ty: IrTy::I64, .. } => here.get(src).map(|&v| i64::from(v == 0)),
                        _ => None,
                    };
                    match value {
                        Some(v) => here.insert(d, v),
                        None => here.remove(&d),
                    };
                    set.push((d, value));
                }
                // What the block itself writes to the condition is what it asks about.
                let answer = if exactly { here.get(&second).map(|&v| v != 0) } else { Some(true) };
                let (true, Some(answer)) = (pure, answer) else { continue };
                let target = if answer { yes } else { no };
                if target == to {
                    continue;
                }
                // What it sets that is read from there on has to be set all the same.
                let mut consts: Vec<(VReg, i64)> = Vec::new();
                let fits = set.iter().all(|&(d, _)| {
                    let value = here.get(&d).copied();
                    if !crate::choices::read_from(f, &place, target, d) || consts.iter().any(|&(c, _)| c == d) {
                        return true;
                    }
                    let Some(v) = value else { return false };
                    consts.push((d, v));
                    d != cond && !crate::choices::read_from(f, &place, other, d)
                });
                if !fits {
                    continue;
                }
                let block = &mut f.blocks[p];
                // Before the test, so that nothing comes between it and the branch.
                let test = block.instrs.iter().rposition(|i| !i.is_mark()).filter(|&k| instr_def_any(&block.instrs[k]) == Some(cond));
                let before_test = test.filter(|&k| {
                    let mut reads = false;
                    crate::codegen::emit::for_each_use(&block.instrs[k], |u| reads |= consts.iter().any(|&(d, _)| d == u));
                    !reads
                });
                let at = before_test.unwrap_or(block.instrs.len());
                block.instrs.splice(at..at, consts.into_iter().map(|(dst, val)| Instr::ConstInt { dst, val }));
                block.term = if holds {
                    Terminator::Branch { cond, then_bb: target, else_bb }
                } else {
                    Terminator::Branch { cond, then_bb, else_bb: target }
                };
                moved = true;
                break;
            }
            if !moved {
                break;
            }
            changed = true;
        }
    }
    changed
}

/// The predecessors of each block reachable from block 0 (by edges from reachable blocks), and
/// the dominator tree.
pub(crate) fn reachable_preds_and_doms(f: &IrFn) -> (Vec<Few>, DomTree) {
    let n = f.blocks.len();
    let mut preds: Vec<Few> = vec![Few::new(); n];
    let mut seen = vec![false; n];
    let mut queue = VecDeque::from([0usize]);
    seen[0] = true;
    while let Some(b) = queue.pop_front() {
        for t in ways_on(&f.blocks[b].term) {
            if t < n {
                preds[t].push(b);
                if !seen[t] {
                    seen[t] = true;
                    queue.push_back(t);
                }
            }
        }
    }
    let tree = DomTree::build(n, &preds);
    (preds, tree)
}

/// Simplify the CFG by:
/// 0. Threading jumps through branches that the jumping block's constants decide
///    (`thread_known_branches`).
/// 1. Folding degenerate branches (`then_bb == else_bb`) into unconditional `Jump`s.
/// 2. Threading `Jump` and `Branch` targets through empty trampoline blocks.
/// 3. Folding `Jump(empty_ret_block)` directly into `Ret(...)`.
/// 4. Merging straight-line `a -> b` edges when `b` has a single predecessor (`b != 0`, `b != a`).
/// 5. Compacting & renumbering `f.blocks` to remove unreachable and absorbed blocks.
fn cfg_simplify_and_jump_thread(f: &mut IrFn) -> bool {
    if f.blocks.is_empty() {
        return false;
    }
    let mut any_changed = crate::asked::on_the_way(f);
    any_changed |= thread_known_branches(f);
    any_changed |= thread_known_edges(f);
    let mut tests = 2 * f.blocks.len();

    loop {
        let mut changed = false;

        // 1 & 2: Thread jumps/branches through empty trampolines & fold degenerate branches
        let n = f.blocks.len();
        let mut new_terms: Vec<Terminator> = Vec::with_capacity(n);
        for bid in 0..n {
            let term = f.blocks[bid].term.clone();
            let updated = match term {
                Terminator::Jump(t) => {
                    let resolved = resolve_trampoline(&f.blocks, t);
                    if resolved != t {
                        changed = true;
                    }
                    // If the resolved target is an empty `Ret` block, inline the `Ret` directly
                    if no_code(&f.blocks[resolved].instrs) {
                        if let Terminator::Ret(rv) = f.blocks[resolved].term {
                            changed = true;
                            Terminator::Ret(rv)
                        } else {
                            Terminator::Jump(resolved)
                        }
                    } else {
                        Terminator::Jump(resolved)
                    }
                }
                Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } => {
                    let rt = resolve_trampoline(&f.blocks, then_bb);
                    let re = resolve_trampoline(&f.blocks, else_bb);
                    if rt != then_bb || re != else_bb {
                        changed = true;
                    }
                    if rt == re {
                        changed = true;
                        Terminator::Jump(rt)
                    } else {
                        Terminator::Branch {
                            cond,
                            then_bb: rt,
                            else_bb: re,
                        }
                    }
                }
                other => other,
            };
            new_terms.push(updated);
        }
        for (bb, t) in f.blocks.iter_mut().zip(new_terms) {
            bb.term = t;
        }
        changed |= crate::asked::ask_once(f, &mut tests);

        // 3: Compute reachability and predecessor counts for straight-line block merging
        let mut reachable = vec![false; n];
        let mut queue = VecDeque::new();
        reachable[0] = true;
        queue.push_back(0usize);
        let mut pred_count = vec![0usize; n];
        pred_count[0] = 1; // Entry block is never absorbed as a successor

        while let Some(bid) = queue.pop_front() {
            match f.blocks[bid].term {
                Terminator::Jump(t) => {
                    pred_count[t] += 1;
                    if !reachable[t] {
                        reachable[t] = true;
                        queue.push_back(t);
                    }
                }
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    pred_count[then_bb] += 1;
                    pred_count[else_bb] += 1;
                    if !reachable[then_bb] {
                        reachable[then_bb] = true;
                        queue.push_back(then_bb);
                    }
                    if !reachable[else_bb] {
                        reachable[else_bb] = true;
                        queue.push_back(else_bb);
                    }
                }
                Terminator::Ret(_) | Terminator::None | Terminator::TailCall { .. } => {}
                Terminator::Switch { .. } => unreachable!("switches are formed after every other pass"),
            }
        }

        // 4: Merge straight-line chains `a -> b` where `b` has exactly 1 predecessor, every
        // chain in one sweep. Absorbing `b` into `a` moves `b`'s outgoing edges to `a` without
        // changing how many predecessors any block has, so the counts stay correct.
        for a in 0..n {
            if !reachable[a] {
                continue;
            }
            while let Terminator::Jump(b) = f.blocks[a].term {
                if !(b != a && b != 0 && pred_count[b] == 1 && reachable[b]) {
                    break;
                }
                let mut b_instrs = std::mem::take(&mut f.blocks[b].instrs);
                let b_term = std::mem::replace(&mut f.blocks[b].term, Terminator::None);
                f.blocks[a].instrs.append(&mut b_instrs);
                f.blocks[a].term = b_term;
                reachable[b] = false;
                changed = true;
            }
        }

        if changed {
            any_changed = true;
        } else {
            break;
        }
    }

    // 5: Compact and renumber reachable blocks (preserving block order, keeping entry = 0)
    let n = f.blocks.len();
    let mut reachable = vec![false; n];
    let mut queue = VecDeque::new();
    reachable[0] = true;
    queue.push_back(0usize);
    while let Some(bid) = queue.pop_front() {
        match f.blocks[bid].term {
            Terminator::Jump(t) => {
                if !reachable[t] {
                    reachable[t] = true;
                    queue.push_back(t);
                }
            }
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                if !reachable[then_bb] {
                    reachable[then_bb] = true;
                    queue.push_back(then_bb);
                }
                if !reachable[else_bb] {
                    reachable[else_bb] = true;
                    queue.push_back(else_bb);
                }
            }
            Terminator::Ret(_) | Terminator::None | Terminator::TailCall { .. } => {}
            Terminator::Switch { .. } => unreachable!("switches are formed after every other pass"),
        }
    }

    let reachable_count = reachable.iter().filter(|&&r| r).count();
    if reachable_count < n {
        let mut old_to_new: Vec<Option<BlockId>> = vec![None; n];
        let mut new_blocks: Vec<BasicBlock> = Vec::with_capacity(reachable_count);
        for (old_id, bb) in f.blocks.drain(..).enumerate() {
            if reachable[old_id] {
                let new_id = new_blocks.len();
                old_to_new[old_id] = Some(new_id);
                new_blocks.push(BasicBlock {
                    id: new_id,
                    instrs: bb.instrs,
                    term: bb.term,
                });
            }
        }
        for bb in &mut new_blocks {
            match &mut bb.term {
                Terminator::Jump(t) => {
                    *t = old_to_new[*t].expect("reachable jump target");
                }
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    *then_bb = old_to_new[*then_bb].expect("reachable then_bb");
                    *else_bb = old_to_new[*else_bb].expect("reachable else_bb");
                }
                Terminator::Ret(_) | Terminator::None | Terminator::TailCall { .. } => {}
                Terminator::Switch { .. } => unreachable!("switches are formed after every other pass"),
            }
        }
        f.blocks = new_blocks;
        any_changed = true;
    }

    any_changed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ExprKey {
    ConstInt(i64),
    StringAddr(StringId),
    GlobalAddr(usize),
    FnAddr(FnId),
    SlotAddr(SlotId),
    AddImm(VReg, i64),
    MulImm(VReg, i32),
    DivImm(VReg, i64, bool, bool),
    ShlImm(VReg, u8),
    ShrImm(VReg, u8, bool),
    UnOp(u8, VReg, u8),
    /// Of one or two operands, the second the first again where there is one.
    Math(MathOp, VReg, VReg, u8),
    BinOp(u8, VReg, VReg, u8, bool),
    FloatToInt(VReg, MemSize, bool),
    Trunc(VReg, u8, bool),
    Splat(VReg, u8),
}

impl ExprKey {
    /// The vregs the expression reads (a vreg read twice is listed twice).
    pub(crate) fn operands(self) -> impl Iterator<Item = VReg> {
        let (a, b) = match self {
            ExprKey::ConstInt(_)
            | ExprKey::StringAddr(_)
            | ExprKey::GlobalAddr(_)
            | ExprKey::FnAddr(_)
            | ExprKey::SlotAddr(_) => (None, None),
            ExprKey::AddImm(a, _)
            | ExprKey::MulImm(a, _)
            | ExprKey::DivImm(a, _, _, _)
            | ExprKey::ShlImm(a, _)
            | ExprKey::ShrImm(a, _, _)
            | ExprKey::UnOp(_, a, _)
            | ExprKey::FloatToInt(a, _, _)
            | ExprKey::Splat(a, _)
            | ExprKey::Trunc(a, _, _) => (Some(a), None),
            ExprKey::BinOp(_, a, b, _, _) | ExprKey::Math(_, a, b, _) => (Some(a), Some(b)),
        };
        a.into_iter().chain(b)
    }
}

pub(crate) fn expr_key_of(ins: &Instr) -> Option<(VReg, ExprKey)> {
    let ir_ty_tag = |t: IrTy| match t {
        IrTy::I64 => 0u8,
        IrTy::F32 => 1u8,
        IrTy::F64 => 2u8,
        IrTy::Wide { of, n } => row_tag(of, n),
    };
    match ins {
        Instr::ConstInt { dst, val } => Some((*dst, ExprKey::ConstInt(*val))),
        Instr::ConstFloat { .. } => None,
        Instr::StringAddr { dst, str_id } => Some((*dst, ExprKey::StringAddr(*str_id))),
        Instr::GlobalAddr { dst, global_id } => Some((*dst, ExprKey::GlobalAddr(*global_id))),
        Instr::FnAddr { dst, fn_id } => Some((*dst, ExprKey::FnAddr(*fn_id))),
        Instr::SlotAddr { dst, slot } => Some((*dst, ExprKey::SlotAddr(*slot))),
        Instr::AddImm { dst, src, imm } => Some((*dst, ExprKey::AddImm(*src, *imm))),
        Instr::MulImm { dst, src, imm } => Some((*dst, ExprKey::MulImm(*src, *imm))),
        Instr::DivImm { dst, src, divisor, signed, rem } => {
            Some((*dst, ExprKey::DivImm(*src, *divisor, *signed, *rem)))
        }
        Instr::ShlImm { dst, src, shift } => Some((*dst, ExprKey::ShlImm(*src, *shift))),
        Instr::ShrImm {
            dst,
            src,
            shift,
            signed,
        } => Some((*dst, ExprKey::ShrImm(*src, *shift, *signed))),
        Instr::UnOp { dst, op, src, ty } => {
            Some((*dst, ExprKey::UnOp(*op as u8, *src, ir_ty_tag(*ty))))
        }
        Instr::Splat { dst, src, ty } => Some((*dst, ExprKey::Splat(*src, ir_ty_tag(*ty)))),
        Instr::Math { dst, op, args, ty } if op.takes() < 3 => {
            Some((*dst, ExprKey::Math(*op, args[0], args[op.takes() - 1], ir_ty_tag(*ty))))
        }
        Instr::BinOp {
            dst,
            op,
            lhs,
            rhs,
            ty,
            signed,
        } => {
            if matches!(op, BinaryOp::Div | BinaryOp::Mod) {
                return None;
            }
            // A float `+` or `*` gives the same result either way round except for which NaN
            // comes out of two (x86 gives the first operand's), so it keeps its order: the same
            // bits in every build and when compiling (BUG 276).
            let float = !matches!(ty, IrTy::I64);
            let commutative = match op {
                BinaryOp::Add | BinaryOp::Mul => !float,
                BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Eq | BinaryOp::Ne => true,
                _ => false,
            };
            let (a, b) = if commutative && *lhs > *rhs {
                (*rhs, *lhs)
            } else {
                (*lhs, *rhs)
            };
            Some((
                *dst,
                ExprKey::BinOp(*op as u8, a, b, ir_ty_tag(*ty), *signed),
            ))
        }
        Instr::IntToFloat { .. } => None,
        Instr::FloatToInt { dst, src, size, signed } => Some((*dst, ExprKey::FloatToInt(*src, *size, *signed))),
        Instr::Trunc {
            dst,
            src,
            size,
            signed,
        } => {
            let sz_tag = match size {
                MemSize::B1 => 1,
                MemSize::B2 => 2,
                MemSize::B4 => 4,
                MemSize::B8 => 8,
                MemSize::F32 => 5,
                MemSize::F64 => 9,
                MemSize::Row { .. } => unreachable!("a row is not cut"),
            };
            Some((*dst, ExprKey::Trunc(*src, sz_tag, *signed)))
        }
        _ => None,
    }
}

/// Local Value Numbering (CSE) & Copy Propagation within each basic block.
/// Respects non-SSA (multi-def) promoted vregs by invalidating affected table entries on redefinition.
/// How many times each value is written, a parameter's arrival among them.
pub(crate) fn count_defs(f: &IrFn) -> Vec<usize> {
    let mut defs = vec![0usize; f.vreg_types.len()];
    for &(p, _) in &f.params {
        defs[p] += 1;
    }
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Some(d) = instr_def_any(ins) {
            defs[d] += 1;
        }
    }
    defs
}

/// Within each block, read what a copy was made from in place of the copy. Nothing is taken for
/// anything else: a choice goes by the comparison just before it, which must stay the one it names.
pub(crate) fn forward_copies(f: &mut IrFn, def_count: &[usize]) {
    for bb in &mut f.blocks {
        let mut copies: HashMap<VReg, VReg> = HashMap::default();
        for ins in &mut bb.instrs {
            if !copies.is_empty() {
                remap_uses(ins, &|v| copies.get(&v).copied().unwrap_or(v));
            }
            if let Some(d) = instr_def_any(ins)
                && def_count[d] != 1
            {
                copies.retain(|_, from| *from != d);
            }
            if let Instr::Copy { dst, src } = *ins
                && dst != src
                && def_count[dst] == 1
            {
                copies.insert(dst, src);
            }
        }
        match &mut bb.term {
            Terminator::Branch { cond: v, .. } | Terminator::Ret(Some((v, _))) => *v = copies.get(v).copied().unwrap_or(*v),
            _ => {}
        }
    }
}

/// True if dividing by the constant `b` can be done by multiplying by its reciprocal.
/// A signed division by -1 or by the lowest value is left to the general path, which
/// already handles -1 without dividing; dividing by 0 is left to fault.
fn divides_by_reciprocal(b: i64, signed: bool) -> bool {
    b != 0 && !(signed && (b == -1 || b == i64::MIN))
}

fn fold_div_imm(v: i64, divisor: i64, signed: bool, rem: bool) -> Option<i64> {
    fold_int_binop(if rem { BinaryOp::Mod } else { BinaryOp::Div }, v, divisor, signed)
}

/// What `op` gives where every operand is `known`.
fn math_of_constants(op: MathOp, args: &[VReg; 3], ty: IrTy, known: &dyn Fn(VReg) -> Option<u64>) -> Option<u64> {
    let mut bits = [0; 3];
    for (b, &a) in bits.iter_mut().zip(&args[..op.takes()]) {
        *b = known(a)?;
    }
    crate::comptime::arith::math(op, bits, ty)
}

/// The constant with these bits (an `f32` as the `f64` it is), but for a NaN: which one an operation
/// gives is the processor's to say.
pub(crate) fn constant_of(dst: VReg, bits: u64, ty: IrTy) -> Option<Instr> {
    if ty == IrTy::I64 {
        return Some(Instr::ConstInt { dst, val: bits as i64 });
    }
    let val = f64::from_bits(bits);
    (!val.is_nan()).then_some(Instr::ConstFloat { dst, val })
}

/// A 64-bit operation on two constants, from the arithmetic core compile-time evaluation
/// uses too, so the two agree.
pub(crate) fn fold_int_binop(op: BinaryOp, a: i64, b: i64, signed: bool) -> Option<i64> {
    crate::comptime::arith::int_binop(op, a, b, signed)
}

fn pure_dst(ins: &Instr) -> Option<VReg> {
    match ins {
        Instr::ConstInt { dst, .. }
        | Instr::ConstFloat { dst, .. }
        | Instr::Copy { dst, .. }
        | Instr::StringAddr { dst, .. }
        | Instr::GlobalAddr { dst, .. }
        | Instr::FnAddr { dst, .. }
        | Instr::ExternAddr { dst, .. }
        | Instr::SlotAddr { dst, .. }
        | Instr::AddImm { dst, .. }
        | Instr::MulImm { dst, .. }
        | Instr::DivImm { dst, .. }
        | Instr::ShlImm { dst, .. }
        | Instr::ShrImm { dst, .. }
        | Instr::UnOp { dst, .. }
        | Instr::IntToFloat { dst, .. }
        | Instr::FloatToInt { dst, .. }
        | Instr::FloatCast { dst, .. }
        | Instr::Select { dst, .. }
        | Instr::Splat { dst, .. }
        | Instr::WideOp { dst, .. }
        | Instr::WideMath { dst, .. }
        | Instr::Shuffle { dst, .. }
        | Instr::WideSelect { dst, .. }
        | Instr::WideMask { dst, .. }
        | Instr::Trunc { dst, .. } => Some(*dst),
        // It stops the program where its quotient does not fit, which is asked first.
        Instr::Math { dst, op, .. } if *op != MathOp::DivWide => Some(*dst),
        Instr::BinOp { dst, op, .. } if !matches!(op, BinaryOp::Div | BinaryOp::Mod) => Some(*dst),
        _ => None,
    }
}

pub(crate) fn collect_used_vregs(ins: &Instr, used: &mut Few<4>) {
    match ins {
        Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } => {}
        Instr::WideLoad { addr, .. } => {
            used.insert(*addr);
        }
        Instr::WideStore { addr, val, .. } => {
            used.insert(*addr);
            used.insert(*val);
        }
        Instr::LoadWhere { addr, mask, .. } => {
            used.insert(*addr);
            used.insert(*mask);
        }
        Instr::StoreWhere { addr, val, mask, .. } => {
            used.insert(*addr);
            used.insert(*val);
            used.insert(*mask);
        }
        Instr::WideOp { lhs, rhs, .. } | Instr::WideMask { lhs, rhs, .. } => {
            used.insert(*lhs);
            used.insert(*rhs);
        }
        Instr::Splat { src, .. } | Instr::Shuffle { src, .. } => {
            used.insert(*src);
        }
        Instr::WideMath { op, args, .. } => used.extend(args[..op.takes()].iter().copied()),
        Instr::WideSelect { args, .. } => used.extend(args.iter().copied()),
        Instr::Pos { .. }
        | Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::ExternAddr { .. }
        | Instr::SlotAddr { .. }
        | Instr::Taken { .. } => {}
        Instr::Give { vals } => used.extend(vals.iter().map(|v| v.0)),
        Instr::Load { addr, .. } => {
            used.insert(*addr);
        }
        Instr::Store { addr, val, .. } => {
            used.insert(*addr);
            used.insert(*val);
        }
        Instr::MemCopy { dst, src, .. } => {
            used.insert(*dst);
            used.insert(*src);
        }
        Instr::MemZero { dst, .. } => {
            used.insert(*dst);
        }
        Instr::Copy { src, .. }
        | Instr::AddImm { src, .. }
        | Instr::MulImm { src, .. }
        | Instr::DivImm { src, .. }
        | Instr::ShlImm { src, .. }
        | Instr::ShrImm { src, .. }
        | Instr::UnOp { src, .. }
        | Instr::IntToFloat { src, .. }
        | Instr::FloatToInt { src, .. }
        | Instr::FloatCast { src, .. }
        | Instr::Trunc { src, .. } => {
            used.insert(*src);
        }
        Instr::Math { op, args, .. } => used.extend(args[..op.takes()].iter().copied()),
        Instr::BinOp { lhs, rhs, .. } => {
            used.insert(*lhs);
            used.insert(*rhs);
        }
        Instr::Select { cond, yes, no, .. } => used.extend([*cond, *yes, *no]),
        Instr::Call { args, .. } | Instr::CallExtern { args, .. } => {
            for &(r, _) in args {
                used.insert(r);
            }
        }
        Instr::CallIndirect { callee, args, .. } => {
            used.insert(*callee);
            for &(r, _) in args {
                used.insert(r);
            }
        }
        Instr::Intrinsic { args, .. } => used.extend(args.iter().copied()),
    }
}

/// Tree shaking: keep the functions reachable from the entry point and the exports, and
/// the extern imports and module-level data those functions refer to.
///
/// Data matters most. Importing a module brings in every constant it declares, and reads
/// of a `let` have already been folded into the code by now, so nearly all of it is no
/// longer referenced by anything. Initializers hold numbers, nested records and the
/// addresses of functions (an interface's method table), never the address of other data, so
/// a global is live exactly when some kept function names it, and keeps the functions it names.
fn prune_unreachable(prog: &mut IrProgram) {
    let marked = |prog: &IrProgram, mark| prog.functions.iter().position(|f| f.instead == Some(mark));
    let small = marked(prog, Instead::Small).zip(marked(prog, Instead::InPlaceOfSmall));
    let mut reachable_fns: HashSet<FnId> = HashSet::default();
    let mut reachable_exts: HashSet<ExternId> = HashSet::default();
    let mut reachable_globals: HashSet<GlobalId> = HashSet::default();
    let mut worklist = VecDeque::new();

    if let Some(entry) = prog.entry_fn {
        reachable_fns.insert(entry);
        worklist.push_back(entry);
    }
    for &(_, fid) in &prog.dll_exports {
        if reachable_fns.insert(fid) {
            worklist.push_back(fid);
        }
    }

    // Windows calls the one, and the other is found through the table `std.trace` reads.
    for fid in prog.crashed.into_iter().chain(prog.show) {
        if reachable_fns.insert(fid) {
            worklist.push_back(fid);
        }
    }

    // `load` is called before `main` where the program uses a DLL it brings.
    let uses_its_own = |reached: &HashSet<ExternId>| prog.load_for_objects || prog.externs.iter().any(|e| e.own.is_some() && reached.contains(&e.id));
    while let Some(fid) = worklist.pop_front().or_else(|| prog.load.filter(|&f| uses_its_own(&reachable_exts) && reachable_fns.insert(f))) {
        // The report of a fault, which is no function here, calls them.
        if Some(fid) == prog.trace_stop {
            for called in prog.trace_stop_from.into_iter().chain(prog.trace_tell) {
                if reachable_fns.insert(called) {
                    worklist.push_back(called);
                }
            }
        }
        let f = &prog.functions[fid];
        for bb in &f.blocks {
            for ins in &bb.instrs {
                match ins {
                    // Keep the insert out of the guard: a guard with side effects is easy to misread.
                    #[allow(clippy::collapsible_match)]
                    Instr::Call { fn_id, .. } | Instr::FnAddr { fn_id, .. } => {
                        if reachable_fns.insert(*fn_id) {
                            worklist.push_back(*fn_id);
                        }
                    }
                    Instr::CallExtern { extern_id, .. } | Instr::ExternAddr { extern_id, .. } => {
                        reachable_exts.insert(*extern_id);
                    }
                    #[allow(clippy::collapsible_match)]
                    Instr::GlobalAddr { global_id, .. } => {
                        if reachable_globals.insert(*global_id) {
                            for &(_, named) in &prog.globals[*global_id].init_fns {
                                if reachable_fns.insert(named) {
                                    worklist.push_back(named);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // With both of two functions that give the same there, the calls of the small one go to the other.
    if let Some((small, usual)) = small
        && reachable_fns.contains(&small)
        && reachable_fns.contains(&usual)
    {
        let named = prog.functions.iter_mut().flat_map(|f| &mut f.blocks).flat_map(|b| &mut b.instrs).filter_map(|ins| match ins {
            Instr::Call { fn_id, .. } | Instr::FnAddr { fn_id, .. } => Some(fn_id),
            _ => None,
        });
        for id in named.chain(prog.globals.iter_mut().flat_map(|g| &mut g.init_fns).map(|(_, id)| id)) {
            if *id == small {
                *id = usual;
            }
        }
        prog.functions[small].instead = None;
        // What only it used goes too.
        return prune_unreachable(prog);
    }

    // Re-index reachable functions
    let mut fn_remap: HashMap<FnId, FnId> = HashMap::default();
    let mut new_fns = Vec::new();
    for f in prog.functions.drain(..) {
        if reachable_fns.contains(&f.id) {
            let new_id = new_fns.len();
            fn_remap.insert(f.id, new_id);
            let mut f2 = f;
            f2.id = new_id;
            new_fns.push(f2);
        }
    }

    // Re-index reachable externs
    let mut ext_remap: HashMap<ExternId, ExternId> = HashMap::default();
    let mut new_exts = Vec::new();
    for e in prog.externs.drain(..) {
        if reachable_exts.contains(&e.id) {
            let new_id = new_exts.len();
            ext_remap.insert(e.id, new_id);
            let mut e2 = e;
            e2.id = new_id;
            new_exts.push(e2);
        }
    }

    // Re-index referenced module-level data
    let mut global_remap: HashMap<GlobalId, GlobalId> = HashMap::default();
    let mut new_globals = Vec::new();
    for g in prog.globals.drain(..) {
        if reachable_globals.contains(&g.id) {
            assert!(!prog.unworked.contains(&g.id), "`{}` is used and was not worked out", g.name);
            let new_id = new_globals.len();
            global_remap.insert(g.id, new_id);
            let mut g2 = g;
            g2.id = new_id;
            for (_, named) in &mut g2.init_fns {
                *named = fn_remap[named];
            }
            new_globals.push(g2);
        }
    }

    // Patch fn_id, extern_id and global_id references
    for f in &mut new_fns {
        for bb in &mut f.blocks {
            for ins in &mut bb.instrs {
                match ins {
                    Instr::Call { fn_id, .. } | Instr::FnAddr { fn_id, .. } => {
                        *fn_id = fn_remap[fn_id];
                    }
                    Instr::CallExtern { extern_id, .. } | Instr::ExternAddr { extern_id, .. } => {
                        *extern_id = ext_remap[extern_id];
                    }
                    Instr::GlobalAddr { global_id, .. } => {
                        *global_id = global_remap[global_id];
                    }
                    _ => {}
                }
            }
        }
    }

    prog.entry_fn = prog.entry_fn.map(|e| fn_remap[&e]);
    for (_, fid) in &mut prog.dll_exports {
        *fid = fn_remap[fid];
    }
    // `std.trace.stop`, which the line table is filled for (BUG 241); gone when nothing stops.
    prog.trace_stop = prog.trace_stop.and_then(|s| fn_remap.get(&s).copied());
    prog.stops = prog.stops.iter().filter_map(|s| fn_remap.get(s).copied()).collect();
    for report in [&mut prog.trace_stop_from, &mut prog.trace_tell, &mut prog.crashed, &mut prog.panicked, &mut prog.show, &mut prog.load] {
        *report = report.and_then(|s| fn_remap.get(&s).copied());
    }
    prog.functions = new_fns;
    prog.externs = new_exts;
    prog.globals = new_globals;
    prog.unworked.clear();
}

pub fn instr_def_any(ins: &Instr) -> Option<VReg> {
    match ins {
        Instr::WideLoad { dst, .. }
        | Instr::LoadWhere { dst, .. }
        | Instr::WideOp { dst, .. }
        | Instr::WideMath { dst, .. }
        | Instr::WideSelect { dst, .. }
        | Instr::WideMask { dst, .. }
        | Instr::Shuffle { dst, .. }
        | Instr::Splat { dst, .. } => Some(*dst),
        Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } | Instr::WideStore { .. } | Instr::StoreWhere { .. } => None,
        Instr::ConstInt { dst, .. }
        | Instr::ConstFloat { dst, .. }
        | Instr::Copy { dst, .. }
        | Instr::StringAddr { dst, .. }
        | Instr::GlobalAddr { dst, .. }
        | Instr::FnAddr { dst, .. }
        | Instr::ExternAddr { dst, .. }
        | Instr::SlotAddr { dst, .. }
        | Instr::Load { dst, .. }
        | Instr::AddImm { dst, .. }
        | Instr::MulImm { dst, .. }
        | Instr::DivImm { dst, .. }
        | Instr::ShlImm { dst, .. }
        | Instr::ShrImm { dst, .. }
        | Instr::BinOp { dst, .. }
        | Instr::UnOp { dst, .. }
        | Instr::Math { dst, .. }
        | Instr::IntToFloat { dst, .. }
        | Instr::FloatToInt { dst, .. }
        | Instr::FloatCast { dst, .. }
        | Instr::Select { dst, .. }
        | Instr::Trunc { dst, .. }
        | Instr::Taken { dst, .. } => Some(*dst),
        Instr::Call { dst, .. }
        | Instr::CallExtern { dst, .. }
        | Instr::CallIndirect { dst, .. }
        | Instr::Intrinsic { dst, .. } => *dst,
        Instr::Store { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } | Instr::Pos { .. } | Instr::Give { .. } => None,
    }
}

/// Early self tail calls: turns `Call { fn_id: self } ; Ret` into parameter copies plus a
/// jump to the entry block, so later loop passes see a loop. `form_tail_calls` handles the
/// remaining shapes after optimization.
fn tco_fn(f: &mut IrFn) {
    // Few functions call themselves last, so that is looked for first: whether the frame's
    // address escapes takes reading the whole function several times over, and asked of every
    // function it was a seventh of the optimizer's time on a large program.
    if !(0..f.blocks.len()).any(|bi| ends_in_self_tail_call(f, bi)) || frame_address_escapes(f) {
        return;
    }

    let entry = f.blocks[0].id;

    for bi in 0..f.blocks.len() {
        if !ends_in_self_tail_call(f, bi) {
            continue;
        }
        while f.blocks[bi].instrs.last().is_some_and(Instr::is_mark) {
            f.blocks[bi].instrs.pop();
        }
        let Some(Instr::Call { args, .. }) = f.blocks[bi].instrs.pop() else {
            unreachable!()
        };
        jump_to_entry_with_args(f, bi, &args, entry);
    }
}

/// Whether block `bi` ends by calling the function itself and returning what the call gave.
fn ends_in_self_tail_call(f: &IrFn, bi: usize) -> bool {
    match (last_code(&f.blocks[bi].instrs), &f.blocks[bi].term) {
        (
            Some(Instr::Call {
                dst, fn_id, args, ..
            }),
            Terminator::Ret(ret_opt),
        ) if *fn_id == f.id && args.len() == f.params.len() => match (dst, ret_opt) {
            (None, None) => true,
            (Some(d), Some((r, _))) => d == r,
            _ => false,
        },
        _ => false,
    }
}

/// Replace block `bi`'s ending with "set the parameters to `args`, then jump to the entry block".
/// Copies go through fresh temporaries so swapped arguments (`gcd(b, a % b)`) stay correct.
fn jump_to_entry_with_args(f: &mut IrFn, bi: usize, args: &[(VReg, IrTy)], entry: BlockId) {
    let params = f.params.clone();
    let mut temps = Vec::with_capacity(args.len());
    for &(arg_v, arg_ty) in args {
        let tmp = f.vreg_types.len();
        f.vreg_types.push(arg_ty);
        f.blocks[bi].instrs.push(Instr::Copy {
            dst: tmp,
            src: arg_v,
        });
        temps.push(tmp);
    }
    for (idx, &(param_v, _)) in params.iter().enumerate() {
        f.blocks[bi].instrs.push(Instr::Copy {
            dst: param_v,
            src: temps[idx],
        });
    }
    f.blocks[bi].term = Terminator::Jump(entry);
}

/// For each call `f` makes to itself, the arguments that hand over one of the frame's own
/// slots harmlessly. Keyed by (block index, instruction index); one flag per argument.
///
/// A slice, string or struct is passed as the address of a copy. The receiving function
/// copies it into a slot of its own before doing anything else, and never looks at the
/// address again. When the receiver is this same function, nothing outside the frame ever
/// holds that address, so it is not an escape. And if the call becomes a jump to the top
/// of the function, the frame is reused, so the address is still good when the copy runs.
/// What the copy holds is another matter: `frame_address_escapes` asks that no address of the
/// frame is kept in it, since the next turn would write over what that points at (BUG 709).
fn slots_handed_to_self(f: &IrFn) -> HashMap<(usize, usize), Vec<bool>> {
    let n = f.vreg_types.len();
    let mut defs = vec![0u32; n];
    let mut slot_addr: Vec<Option<SlotId>> = vec![None; n];
    for &(p, _) in &f.params {
        defs[p] += 1;
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                defs[d] += 1;
                if let Instr::SlotAddr { slot, .. } = ins {
                    slot_addr[d] = Some(*slot);
                }
            }
        }
    }
    // A value that is the address of one slot and nothing else.
    let plain_slot = |v: VReg| if defs[v] == 1 { slot_addr[v] } else { None };

    // A parameter qualifies if its only use anywhere is as the source of a block copy
    // among the copies that open the function. `own_slot` is where that copy puts it.
    let opening = f.blocks[0]
        .instrs
        .iter()
        .take_while(|ins| matches!(ins, Instr::SlotAddr { .. } | Instr::MemCopy { .. }))
        .count();
    let mut own_slot: Vec<Option<SlotId>> = vec![None; f.params.len()];
    for (i, &(p, _)) in f.params.iter().enumerate() {
        let mut uses = 0usize;
        let mut copied_to: Option<VReg> = None;
        for (bi, bb) in f.blocks.iter().enumerate() {
            for (k, ins) in bb.instrs.iter().enumerate() {
                let mut used = Few::<4>::new();
                collect_used_vregs(ins, &mut used);
                if !used.contains(&p) {
                    continue;
                }
                uses += 1;
                if let Instr::MemCopy { dst, src, .. } = ins
                    && bi == 0 && k < opening && *src == p && *dst != p {
                        copied_to = Some(*dst);
                    }
            }
            let in_ending = match &bb.term {
                Terminator::Branch { cond, .. } => *cond == p,
                Terminator::Ret(Some((r, _))) => *r == p,
                Terminator::TailCall { target, args } => {
                    matches!(target, TailTarget::Indirect(c) if *c == p) || args.iter().any(|a| a.0 == p)
                }
                _ => false,
            };
            if in_ending {
                uses += 1;
            }
        }
        if uses == 1 {
            own_slot[i] = copied_to.and_then(plain_slot);
        }
    }

    let mut handed = HashMap::default();
    for (bi, bb) in f.blocks.iter().enumerate() {
        for (ci, ins) in bb.instrs.iter().enumerate() {
            let Instr::Call { fn_id, args, .. } = ins else {
                continue;
            };
            if *fn_id != f.id {
                continue;
            }
            let ok: Vec<bool> = args
                .iter()
                .enumerate()
                .map(|(i, &(a, _))| {
                    let (Some(given), Some(Some(_))) = (plain_slot(a), own_slot.get(i).copied()) else {
                        return false;
                    };
                    // The opening copies run one after another. The slot handed over must
                    // not be one that another parameter's copy writes, or it could be
                    // overwritten before it is read.
                    !own_slot.iter().enumerate().any(|(j, o)| j != i && *o == Some(given))
                })
                .collect();
            if ok.iter().any(|&b| b) {
                handed.insert((bi, ci), ok);
            }
        }
    }
    handed
}

/// True if the address of one of `f`'s stack slots can still be reached after `f` stops
/// using its frame: passed to a call, stored outside the frame, returned, or handed to an
/// atomic. Tail calls reuse or release the frame, so they are only sound when this is false.
///
/// Addresses are tracked through arithmetic and copies. A pointer stored inside the frame
/// does not escape by itself, but it makes every load from the frame a possible address.
fn frame_address_escapes(f: &IrFn) -> bool {
    let n = f.vreg_types.len();
    let mut derived = vec![false; n];
    let mut frame_holds_ptr = false;
    let handed = slots_handed_to_self(f);

    loop {
        let mut changed = false;
        for bb in &f.blocks {
            for ins in &bb.instrs {
                let from_derived = match ins {
                    Instr::SlotAddr { dst, .. } => Some((*dst, true)),
                    Instr::Load { dst, addr, .. } | Instr::WideLoad { dst, addr, .. } | Instr::LoadWhere { dst, addr, .. } => {
                        Some((*dst, frame_holds_ptr && derived[*addr]))
                    }
                    Instr::Store { addr, val, .. } | Instr::WideStore { addr, val, .. } | Instr::StoreWhere { addr, val, .. } => {
                        if derived[*val] && derived[*addr] && !frame_holds_ptr {
                            frame_holds_ptr = true;
                            changed = true;
                        }
                        None
                    }
                    // What an atomic operation reads, as with a load; a frame address it stores escapes below.
                    Instr::Intrinsic { op, dst: Some(dst), args } => {
                        Some((*dst, args.iter().enumerate().any(|(i, &a)| derived[a] && (frame_holds_ptr || !op.is_address(i)))))
                    }
                    // One given to a call has left, which is seen below.
                    Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. } => None,
                    // Whatever is worked out from one may be one again.
                    ins => instr_def_any(ins).map(|dst| {
                        let mut from = false;
                        crate::codegen::emit::for_each_use(ins, |used| from |= derived[used]);
                        (dst, from)
                    }),
                };
                if let Some((dst, true)) = from_derived
                    && !derived[dst] {
                        derived[dst] = true;
                        changed = true;
                    }
            }
        }
        // A slot handed to this function itself arrives in the matching parameter.
        for (&(bi, ci), ok) in &handed {
            if let Instr::Call { args, .. } = &f.blocks[bi].instrs[ci] {
                for (i, &(a, _)) in args.iter().enumerate() {
                    let p = f.params[i].0;
                    if ok[i] && derived[a] && !derived[p] {
                        derived[p] = true;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    let any = |args: &[(VReg, IrTy)]| args.iter().any(|&(v, _)| derived[v]);
    for (bi, bb) in f.blocks.iter().enumerate() {
        for (ci, ins) in bb.instrs.iter().enumerate() {
            let escapes = match ins {
                Instr::Store { addr, val, .. } | Instr::WideStore { addr, val, .. } | Instr::StoreWhere { addr, val, .. } => derived[*val] && !derived[*addr],
                Instr::MemCopy { dst, src, .. } => {
                    frame_holds_ptr && derived[*src] && !derived[*dst]
                }
                Instr::Call { args, .. } => {
                    let ok = handed.get(&(bi, ci));
                    args.iter()
                        .enumerate()
                        .any(|(i, &(v, _))| derived[v] && (frame_holds_ptr || !ok.is_some_and(|ok| ok[i])))
                }
                Instr::CallExtern { args, .. } => any(args),
                Instr::CallIndirect { callee, args, .. } => derived[*callee] || any(args),
                // A frame address stored as a value escapes; one worked through does not.
                Instr::Intrinsic { op, args, .. } => {
                    args.iter().enumerate().any(|(i, &a)| derived[a] && !op.is_address(i))
                }
                _ => false,
            };
            if escapes {
                return true;
            }
        }
        let escapes = match &bb.term {
            Terminator::Ret(Some((r, _))) => derived[*r],
            Terminator::TailCall { target, args } => {
                matches!(target, TailTarget::Indirect(c) if derived[*c]) || any(args)
            }
            _ => false,
        };
        if escapes {
            return true;
        }
    }
    false
}

/// Make jumps of the calls made last that go round, and of no other, in a program an interpreter runs as
/// it was lowered: one that goes as deep as it likes in a build does there too (BUG 717).
pub fn jump_where_calls_go_round(prog: &mut IrProgram) {
    prog.whole_stacks = true;
    form_tail_calls(prog);
}

/// Final pass: turn every eligible call in tail position into a jump.
///
/// A call to the function itself becomes parameter copies plus a jump to the entry block.
/// Any other call becomes `Terminator::TailCall`, which codegen lowers to the epilogue followed
/// by `jmp`. Runs after every other pass, so no other pass has to understand `TailCall`.
///
/// A call is eligible when nothing but copies of its result separates it from the return,
/// it returns the same kind of value as the caller, no address of the caller's frame can
/// still be in use, and its stack arguments fit in the caller's own incoming argument area.
///
/// The jump takes the caller out of the stack a program shows as it stops. A program that is to show
/// all of it (`IrProgram::whole_stacks`) has the jump only where such calls lead round to the caller,
/// since those alone would fill the stack (BUG 715).
fn form_tail_calls(prog: &mut IrProgram) {
    let sigs: HashMap<FnId, (Option<IrTy>, bool, Option<Gives>)> = prog
        .functions
        .iter()
        .map(|f| (f.id, (f.ret_ty, f.has_sret, f.gives)))
        .collect();

    let rings = prog.whole_stacks.then(|| TailRings::of(prog, &sigs));

    for f in &mut prog.functions {
        if f.blocks.is_empty() || frame_address_escapes(f) {
            continue;
        }
        let entry = f.blocks[0].id;
        let index_of: HashMap<BlockId, usize> =
            f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();

        for bi in 0..f.blocks.len() {
            let Some((ci, target, args)) = tail_call_site(f, bi, &index_of, &sigs) else {
                continue;
            };
            if rings.as_ref().is_some_and(|r| !r.comes_back(f.id, &target, &args)) {
                continue;
            }
            // What stops the program and writes its stack never returns: nothing would be gained,
            // and this function would not be in the stack it writes.
            if matches!(target, TailTarget::Direct(to) if Some(to) == prog.trace_stop) {
                continue;
            }
            // What foreign code calls puts back registers that a function of the program need not.
            if f.outside && target != TailTarget::Direct(f.id) && !matches!(target, TailTarget::Extern(_)) {
                continue;
            }
            f.blocks[bi].instrs.truncate(ci);
            if target == TailTarget::Direct(f.id) {
                jump_to_entry_with_args(f, bi, &args, entry);
            } else {
                f.blocks[bi].term = Terminator::TailCall { target, args };
            }
        }
    }
}

/// Which calls made last may lead round to where they are made.
struct TailRings {
    /// The ring each function is in by such calls alone, and after the functions' those of the calls
    /// through an address, one for each list of argument types.
    ring: Vec<usize>,
    by_types: HashMap<Vec<IrTy>, usize>,
}

impl TailRings {
    fn of(prog: &IrProgram, sigs: &HashMap<FnId, (Option<IrTy>, bool, Option<Gives>)>) -> TailRings {
        let mut to: Vec<Vec<usize>> = vec![Vec::new(); prog.functions.len()];
        // What a call through an address may come to: a function whose address is taken, with such arguments.
        let mut by_types: HashMap<Vec<IrTy>, usize> = HashMap::default();
        let in_code = prog.functions.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.instrs).filter_map(|i| if let Instr::FnAddr { fn_id, .. } = i { Some(*fn_id) } else { None });
        let in_data = prog.globals.iter().flat_map(|g| &g.init_fns).map(|&(_, f)| f);
        for id in in_code.chain(in_data).chain(prog.dll_exports.iter().map(|e| e.1)) {
            let place = *by_types.entry(prog.functions[id].params.iter().map(|p| p.1).collect()).or_insert(to.len());
            to.resize(to.len().max(place + 1), Vec::new());
            to[place].push(id);
        }
        let mut rings = TailRings { ring: Vec::new(), by_types };
        for f in prog.functions.iter().filter(|f| !f.blocks.is_empty() && !frame_address_escapes(f)) {
            let index_of: HashMap<BlockId, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
            to[f.id].extend((0..f.blocks.len()).filter_map(|b| tail_call_site(f, b, &index_of, sigs)).filter_map(|(_, target, args)| rings.place(&target, &args)));
        }
        rings.ring = crate::inline::rings(&to);
        rings
    }

    /// Where a call goes, by number. Foreign code leads nowhere: what it calls back has its own frame
    /// below it.
    fn place(&self, target: &TailTarget, args: &[(VReg, IrTy)]) -> Option<usize> {
        match target {
            TailTarget::Direct(id) => Some(*id),
            TailTarget::Indirect(_) => self.by_types.get(&args.iter().map(|a| a.1).collect::<Vec<_>>()).copied(),
            TailTarget::Extern(_) => None,
        }
    }

    fn comes_back(&self, from: FnId, target: &TailTarget, args: &[(VReg, IrTy)]) -> bool {
        self.place(target, args).is_some_and(|to| self.ring[from] == self.ring[to])
    }
}

/// For each block of a function that gives a record through its first parameter: the call in it that
/// writes the record there, if it is the last thing the function does.
pub(crate) fn calls_given_on(f: &IrFn) -> Vec<Option<usize>> {
    let index_of: HashMap<BlockId, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let given_on = |b: usize| {
        let at = f.blocks[b].instrs.iter().rposition(|i| !i.is_mark() && !matches!(i, Instr::Copy { .. }))?;
        let (Instr::Call { args, .. } | Instr::CallIndirect { args, .. }) = &f.blocks[b].instrs[at] else { return None };
        (args.first()?.0 == f.params[0].0 && returns_from(f, b, at, &index_of, None)?.is_none()).then_some(at)
    };
    (0..f.blocks.len()).map(given_on).collect()
}

/// A call that can become a tail call: its index in the block, its target and its arguments.
type TailSite = (usize, TailTarget, Vec<(VReg, IrTy)>);

/// If block `bi` ends in a call whose result is returned unchanged, return the call's index,
/// target and arguments. The return may sit in this block or in a block reached by `Jump`s
/// through blocks that only copy values (the shape `if` and `match` expressions leave behind).
fn tail_call_site(
    f: &IrFn,
    bi: usize,
    index_of: &HashMap<BlockId, usize>,
    sigs: &HashMap<FnId, (Option<IrTy>, bool, Option<Gives>)>,
) -> Option<TailSite> {
    let bb = &f.blocks[bi];
    let last = |mut ci: usize, skips: &dyn Fn(&Instr) -> bool| {
        while ci > 0 && (bb.instrs[ci - 1].is_mark() || skips(&bb.instrs[ci - 1])) {
            ci -= 1;
        }
        ci.checked_sub(1)
    };
    let mut ci = last(bb.instrs.len(), &|i| matches!(i, Instr::Copy { .. }))?;
    // A record that came back in registers and is given back in them: the same ones, if it is the same
    // numbers in the same order.
    let given = matches!(bb.instrs[ci], Instr::Give { .. });
    if let Instr::Give { vals } = &bb.instrs[ci] {
        let end = ci;
        ci = last(end, &|i| matches!(i, Instr::Taken { .. }))?;
        let taken: Vec<VReg> = bb.instrs[ci..end].iter().filter_map(|i| if let Instr::Taken { dst, .. } = i { Some(*dst) } else { None }).collect();
        let gives = match bb.instrs[ci] {
            Instr::Call { fn_id, .. } => sigs.get(&fn_id).and_then(|s| s.2),
            Instr::CallIndirect { gives, .. } => gives,
            _ => None,
        };
        if gives.is_none() || gives != f.gives || !vals.iter().map(|v| v.0).eq(taken) {
            return None;
        }
    }
    let call = &bb.instrs[ci];
    let (target, args, dst, call_ret) = match call {
        Instr::Call {
            dst,
            fn_id,
            args,
            ret_ty,
        } => (TailTarget::Direct(*fn_id), args, *dst, *ret_ty),
        Instr::CallExtern {
            dst,
            extern_id,
            args,
            ret_ty,
        } => (TailTarget::Extern(*extern_id), args, *dst, *ret_ty),
        Instr::CallIndirect {
            dst,
            callee,
            args,
            ret_ty,
            ..
        } => (TailTarget::Indirect(*callee), args, *dst, *ret_ty),
        _ => return None,
    };

    let ret = match given {
        true => None,
        false => returns_from(f, bi, ci, index_of, dst)?,
    };
    let returns_result = match (f.ret_ty, ret) {
        (Some(ty), Some(_)) => call_ret == Some(ty),
        (None, None) if f.has_sret => match target {
            // The callee must write its result straight into this function's result memory.
            TailTarget::Direct(fid) => {
                sigs.get(&fid).is_some_and(|&(_, sret, _)| sret)
                    && args.first().map(|a| a.0) == f.params.first().map(|p| p.0)
            }
            _ => false,
        },
        (None, None) => true,
        _ => false,
    };
    // Arguments past the fourth are written into this function's incoming argument area.
    let fits = args.len() <= f.params.len().max(4);
    (returns_result && fits).then(|| (ci, target, args.clone()))
}

/// What the function returns, if after instruction `at` of block `b` nothing is left to do but copy
/// values and go there: the value, which is `dst` or a copy of it.
fn returns_from(f: &IrFn, b: usize, at: usize, index_of: &HashMap<BlockId, usize>, dst: Option<VReg>) -> Option<Option<(VReg, IrTy)>> {
    let bb = &f.blocks[b];
    // Follow the copies after the call, then any jumps through copy-only blocks, to the return.
    let mut alias: HashSet<VReg> = dst.into_iter().collect();
    let mut follow = |instrs: &[Instr]| -> bool {
        for ins in instrs.iter().filter(|i| !i.is_mark()) {
            let Instr::Copy { dst, src } = ins else {
                return false;
            };
            if alias.contains(src) {
                alias.insert(*dst);
            } else {
                alias.remove(dst);
            }
        }
        true
    };
    follow(&bb.instrs[at + 1..]);
    let mut term = &bb.term;
    let mut hops = 0;
    while let Terminator::Jump(t) = term {
        let next = &f.blocks[*index_of.get(t)?];
        hops += 1;
        if hops > 4 || !follow(&next.instrs) {
            return None;
        }
        term = &next.term;
    }
    match term {
        Terminator::Ret(Some((r, _))) if !alias.contains(r) => None,
        Terminator::Ret(ret) => Some(*ret),
        _ => None,
    }
}

/// The slots a load may come to before anything was stored in them.
fn read_before_written(f: &IrFn, addr_to_slot: &HashMap<VReg, SlotId>, promotable: &[bool]) -> HashSet<SlotId> {
    let slot = |addr: &VReg| addr_to_slot.get(addr).copied().filter(|&s| promotable[s]);
    // Where each is stored to, and the blocks that load it before they store to it.
    let mut stored: HashSet<(SlotId, usize)> = HashSet::default();
    let mut open: Vec<(SlotId, usize)> = Vec::new();
    for (b, bb) in f.blocks.iter().enumerate() {
        for ins in &bb.instrs {
            match ins {
                Instr::Store { addr, .. } => {
                    if let Some(s) = slot(addr) {
                        stored.insert((s, b));
                    }
                }
                Instr::Load { addr, .. } => {
                    if let Some(s) = slot(addr).filter(|&s| !stored.contains(&(s, b))) {
                        open.push((s, b));
                    }
                }
                _ => {}
            }
        }
    }
    let mut unset = HashSet::default();
    if open.is_empty() {
        return unset;
    }
    // Back from each such block, as far as a store, to the first.
    let (preds, _) = reachable_preds_and_doms(f);
    let mut seen: HashSet<(SlotId, usize)> = open.iter().copied().collect();
    while let Some((s, b)) = open.pop() {
        if b == 0 {
            unset.insert(s);
        }
        for &p in &preds[b] {
            if !stored.contains(&(s, p)) && seen.insert((s, p)) {
                open.push((s, p));
            }
        }
    }
    unset
}

/// Mem2Reg: promotes scalar `StackSlot`s whose address is never taken to `VReg`s. Every
/// access to a promoted slot has one width, and a narrow slot keeps its value narrowed.
fn mem2reg_fn(f: &mut IrFn) {
    let num_slots = f.slots.len();
    if num_slots == 0 {
        return;
    }

    // 1. Map every VReg defined by `SlotAddr` -> SlotId
    let mut addr_to_slot: HashMap<VReg, SlotId> = HashMap::default();
    let mut promotable = vec![true; num_slots];
    for s in &f.slots {
        // A named local of a `--debug` build stays in its slot, where a debugger reads it.
        if s.size > 8 && s.size != 32 && s.size != 16 || s.local.is_some() {
            promotable[s.id] = false;
        }
    }

    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::SlotAddr { dst, slot } = ins {
                addr_to_slot.insert(*dst, *slot);
            }
        }
    }

    // 2. Check all uses of every SlotAddr vreg: must ONLY be Load/Store(B8 or F64) with consistent type!
    let mut store_count = vec![0usize; num_slots];
    let mut single_store_info: Vec<Option<(BlockId, VReg)>> = vec![None; num_slots];
    let mut slot_ty: Vec<Option<IrTy>> = vec![None; num_slots];
    // Every access to a promoted slot has one width; narrow loads also agree on sign.
    let mut slot_size: Vec<Option<MemSize>> = vec![None; num_slots];
    let mut slot_signed: Vec<Option<bool>> = vec![None; num_slots];
    let ty_of = |size: &MemSize| match size {
        MemSize::F32 => IrTy::F32,
        MemSize::F64 => IrTy::F64,
        MemSize::Row { of, n } => IrTy::Wide { of: *of, n: *n },
        _ => IrTy::I64,
    };

    for bb in &f.blocks {
        for ins in &bb.instrs {
            match ins {
                Instr::Load { addr, size, signed, .. } => {
                    if let Some(&s) = addr_to_slot.get(addr) {
                        match slot_size[s] {
                            None => slot_size[s] = Some(*size),
                            Some(prev) if prev == *size => {}
                            _ => promotable[s] = false,
                        }
                        match slot_signed[s] {
                            None => slot_signed[s] = Some(*signed),
                            Some(prev) if prev == *signed => {}
                            _ if matches!(size, MemSize::B1 | MemSize::B2 | MemSize::B4) => {
                                promotable[s] = false
                            }
                            _ => {}
                        }
                        let req_ty = Some(ty_of(size));
                        match (req_ty, slot_ty[s]) {
                            (Some(t), None) => slot_ty[s] = Some(t),
                            (Some(t), Some(prev)) if t == prev => {}
                            _ => promotable[s] = false,
                        }
                    }
                }
                Instr::Store { addr, val, size } => {
                    if let Some(&s) = addr_to_slot.get(addr) {
                        match slot_size[s] {
                            None => slot_size[s] = Some(*size),
                            Some(prev) if prev == *size => {}
                            _ => promotable[s] = false,
                        }
                        let req_ty = Some(ty_of(size));
                        match (req_ty, slot_ty[s]) {
                            (Some(t), None) => {
                                slot_ty[s] = Some(t);
                                store_count[s] += 1;
                                if store_count[s] == 1 {
                                    single_store_info[s] = Some((bb.id, *val));
                                } else {
                                    single_store_info[s] = None;
                                }
                            }
                            (Some(t), Some(prev)) if t == prev => {
                                store_count[s] += 1;
                                if store_count[s] == 1 {
                                    single_store_info[s] = Some((bb.id, *val));
                                } else {
                                    single_store_info[s] = None;
                                }
                            }
                            _ => promotable[s] = false,
                        }
                    }
                    // If a slot's address is stored as a value, it escapes!
                    if let Some(&s) = addr_to_slot.get(val) {
                        promotable[s] = false;
                    }
                }
                _ => {
                    // Any other use of a SlotAddr vreg means the address escapes!
                    let mut used = Few::<4>::new();
                    collect_used_vregs(ins, &mut used);
                    for u in used {
                        if let Some(&s) = addr_to_slot.get(&u) {
                            promotable[s] = false;
                        }
                    }
                }
            }
        }
        match bb.term {
            Terminator::Branch { cond, .. } => {
                if let Some(&s) = addr_to_slot.get(&cond) {
                    promotable[s] = false;
                }
            }
            Terminator::Ret(Some((r, _))) => {
                if let Some(&s) = addr_to_slot.get(&r) {
                    promotable[s] = false;
                }
            }
            _ => {}
        }
    }

    // 3. Allocate a promoted VReg for each promotable slot that has at least 1 store
    // A value written once stands for itself everywhere; one written more than once (a
    // variable) may hold something else by the time a load reads the slot.
    let mut val_defs = vec![0usize; f.vreg_types.len()];
    for &(p, _) in &f.params {
        val_defs[p] += 1;
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                val_defs[d] += 1;
            }
        }
    }
    let mut slot_vreg: Vec<Option<VReg>> = vec![None; num_slots];
    let mut slot_single_val: Vec<Option<VReg>> = vec![None; num_slots];
    // A variable that a read may come to before it is written, as the value of a `?T` that starts as
    // `null` is, is given a first value: what is written in one place, which it may be or come to be, is
    // taken everywhere to be written before it is read (BUG 511).
    let unset = read_before_written(f, &addr_to_slot, &promotable);
    let mut firsts = Vec::new();
    for s in 0..num_slots {
        if !promotable[s] || store_count[s] == 0 {
            continue;
        }
        let narrow = matches!(slot_size[s], Some(MemSize::B1 | MemSize::B2 | MemSize::B4));
        // Nor is one read before that write: bytes nobody set, copied out and back into the same place, would
        // stand for themselves (BUG 807).
        let single = single_store_info[s].filter(|&(b, val)| b == 0 && val_defs.get(val) == Some(&1) && !unset.contains(&s));
        if let (Some((_, val)), false) = (single, narrow) {
            // Single store in entry block bb0 of a value written once -> immutable after init,
            // direct substitution!
            slot_single_val[s] = Some(val);
        } else {
            // Mutable scalar slot -> promote to a dedicated I64 or F64 VReg
            let v = f.vreg_types.len();
            let ty = slot_ty[s].unwrap_or(IrTy::I64);
            f.vreg_types.push(ty);
            slot_vreg[s] = Some(v);
            if unset.contains(&s) {
                match ty {
                    IrTy::I64 => firsts.push(Instr::ConstInt { dst: v, val: 0 }),
                    IrTy::F32 | IrTy::F64 => firsts.push(Instr::ConstFloat { dst: v, val: 0.0 }),
                    IrTy::Wide { of, .. } => {
                        let zero = f.vreg_types.len();
                        f.vreg_types.push(of.one().1);
                        firsts.push(if of.is_float() { Instr::ConstFloat { dst: zero, val: 0.0 } } else { Instr::ConstInt { dst: zero, val: 0 } });
                        firsts.push(Instr::Splat { dst: v, src: zero, ty });
                    }
                }
            }
        }
    }

    // 4. Rewrite Load/Store on promoted slots
    let mut vreg_subst: HashMap<VReg, VReg> = HashMap::default();
    for bb in &mut f.blocks {
        let mut new_instrs = Vec::with_capacity(bb.instrs.len());
        for ins in bb.instrs.drain(..) {
            match ins {
                Instr::Store { addr, val, .. } => {
                    if let Some(&s) = addr_to_slot.get(&addr) {
                        if slot_single_val[s].is_some() {
                            // Eliminated single-store in bb0!
                            continue;
                        }
                        if let Some(reg_s) = slot_vreg[s] {
                            let src = match slot_size[s] {
                                Some(size @ (MemSize::B1 | MemSize::B2 | MemSize::B4)) => {
                                    // What a load of this width would read back.
                                    let narrowed = f.vreg_types.len();
                                    f.vreg_types.push(IrTy::I64);
                                    new_instrs.push(Instr::Trunc {
                                        dst: narrowed,
                                        src: val,
                                        size,
                                        signed: slot_signed[s].unwrap_or(false),
                                    });
                                    narrowed
                                }
                                _ => val,
                            };
                            new_instrs.push(Instr::Copy { dst: reg_s, src });
                            continue;
                        }
                    }
                    new_instrs.push(ins);
                }
                Instr::Load { dst, addr, .. } => {
                    if let Some(&s) = addr_to_slot.get(&addr) {
                        if let Some(val) = slot_single_val[s] {
                            // One written elsewhere too, as by each turn of a loop written out, is
                            // this only from here on.
                            if val_defs[dst] == 1 {
                                vreg_subst.insert(dst, val);
                            } else {
                                new_instrs.push(Instr::Copy { dst, src: val });
                            }
                            continue;
                        }
                        if let Some(reg_s) = slot_vreg[s] {
                            new_instrs.push(Instr::Copy {
                                dst,
                                src: reg_s,
                            });
                            continue;
                        }
                    }
                    new_instrs.push(ins);
                }
                other => new_instrs.push(other),
            }
        }
        bb.instrs = new_instrs;
    }

    f.blocks[0].instrs.splice(0..0, firsts);

    // 5. Apply transitive vreg substitutions for single-store promoted slots
    if !vreg_subst.is_empty() {
        let resolve = |mut v: VReg| -> VReg {
            while let Some(&next) = vreg_subst.get(&v) {
                if next == v {
                    break;
                }
                v = next;
            }
            v
        };
        for bb in &mut f.blocks {
            for ins in &mut bb.instrs {
                remap_uses(ins, &resolve);
            }
            match &mut bb.term {
                Terminator::Branch { cond, .. } => *cond = resolve(*cond),
                Terminator::Ret(Some((r, _))) => *r = resolve(*r),
                _ => {}
            }
        }
    }
}

pub fn remap_uses(ins: &mut Instr, resolve: &impl Fn(VReg) -> VReg) {
    match ins {
        // Not a use, but the same values: they are named anew with the rest.
        // A value no longer there (`usize::MAX`, as compacting leaves one nothing uses) stays so; the
        // group it was of is no longer whole.
        Instr::Below { val, .. } if *val == usize::MAX => {}
        Instr::Below { val, .. } => *val = resolve(*val),
        Instr::Lanes { vals } => vals.iter_mut().filter(|v| **v != usize::MAX).for_each(|v| *v = resolve(*v)),
        Instr::WideLoad { addr, .. } => *addr = resolve(*addr),
        Instr::LoadWhere { addr, mask, .. } => {
            *addr = resolve(*addr);
            *mask = resolve(*mask);
        }
        Instr::StoreWhere { addr, val, mask, .. } => {
            *addr = resolve(*addr);
            *val = resolve(*val);
            *mask = resolve(*mask);
        }
        Instr::WideStore { addr, val, .. } => {
            *addr = resolve(*addr);
            *val = resolve(*val);
        }
        Instr::WideOp { lhs, rhs, .. } | Instr::WideMask { lhs, rhs, .. } => {
            *lhs = resolve(*lhs);
            *rhs = resolve(*rhs);
        }
        Instr::Splat { src, .. } | Instr::Shuffle { src, .. } => *src = resolve(*src),
        Instr::WideMath { args, .. } => args.iter_mut().for_each(|a| *a = resolve(*a)),
        Instr::WideSelect { args, .. } => args.iter_mut().for_each(|a| *a = resolve(*a)),
        Instr::Pos { .. }
        | Instr::Ended { .. } | Instr::Filled { .. }
        | Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::ExternAddr { .. }
        | Instr::SlotAddr { .. } => {}
        Instr::Copy { src, .. }
        | Instr::AddImm { src, .. }
        | Instr::MulImm { src, .. }
        | Instr::DivImm { src, .. }
        | Instr::ShlImm { src, .. }
        | Instr::ShrImm { src, .. }
        | Instr::UnOp { src, .. }
        | Instr::IntToFloat { src, .. }
        | Instr::FloatToInt { src, .. }
        | Instr::FloatCast { src, .. }
        | Instr::Trunc { src, .. } => {
            *src = resolve(*src);
        }
        Instr::Load { addr, .. } => *addr = resolve(*addr),
        Instr::Select { cond, yes, no, .. } => {
            for v in [cond, yes, no] {
                *v = resolve(*v);
            }
        }
        Instr::Store { addr, val, .. } => {
            *addr = resolve(*addr);
            *val = resolve(*val);
        }
        Instr::MemCopy { dst, src, .. } => {
            *dst = resolve(*dst);
            *src = resolve(*src);
        }
        Instr::MemZero { dst, .. } => *dst = resolve(*dst),
        Instr::Math { args, .. } => *args = args.map(resolve),
        Instr::Taken { .. } => {}
        Instr::Give { vals } => {
            for (v, _) in vals {
                *v = resolve(*v);
            }
        }
        Instr::BinOp { lhs, rhs, .. } => {
            *lhs = resolve(*lhs);
            *rhs = resolve(*rhs);
        }
        Instr::Call { args, .. } | Instr::CallExtern { args, .. } => {
            for (r, _) in args {
                *r = resolve(*r);
            }
        }
        Instr::CallIndirect { callee, args, .. } => {
            *callee = resolve(*callee);
            for (r, _) in args {
                *r = resolve(*r);
            }
        }
        Instr::Intrinsic { args, .. } => {
            for r in args {
                *r = resolve(*r);
            }
        }
    }
}

/// The number of instructions in `instrs` that are code: a statement's position mark
/// (`Instr::Pos`) is not, so a `--debug` build makes the same size decisions as a release one.
pub(crate) fn code_len(instrs: &[Instr]) -> usize {
    instrs.iter().filter(|i| !i.is_mark()).count()
}

/// The last instruction of a block that is code.
pub(crate) fn last_code(instrs: &[Instr]) -> Option<&Instr> {
    instrs.iter().rev().find(|i| !i.is_mark())
}

/// Whether a block holds no code of its own: nothing, or only where statements start.
fn no_code(instrs: &[Instr]) -> bool {
    instrs.iter().all(Instr::is_mark)
}

pub(crate) fn remap_def_and_slot(ins: &mut Instr, map_v: &impl Fn(VReg) -> VReg, slot_base: usize) {
    match ins {
        Instr::WideLoad { dst, .. }
        | Instr::LoadWhere { dst, .. }
        | Instr::WideOp { dst, .. }
        | Instr::WideMath { dst, .. }
        | Instr::WideSelect { dst, .. }
        | Instr::WideMask { dst, .. }
        | Instr::Shuffle { dst, .. }
        | Instr::Splat { dst, .. } => *dst = map_v(*dst),
        Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } | Instr::WideStore { .. } | Instr::StoreWhere { .. } => {}
        Instr::SlotAddr { dst, slot } => {
            *dst = map_v(*dst);
            *slot += slot_base;
        }
        Instr::ConstInt { dst, .. }
        | Instr::ConstFloat { dst, .. }
        | Instr::Copy { dst, .. }
        | Instr::StringAddr { dst, .. }
        | Instr::GlobalAddr { dst, .. }
        | Instr::FnAddr { dst, .. }
        | Instr::ExternAddr { dst, .. }
        | Instr::Load { dst, .. }
        | Instr::AddImm { dst, .. }
        | Instr::MulImm { dst, .. }
        | Instr::DivImm { dst, .. }
        | Instr::ShlImm { dst, .. }
        | Instr::ShrImm { dst, .. }
        | Instr::BinOp { dst, .. }
        | Instr::UnOp { dst, .. }
        | Instr::Math { dst, .. }
        | Instr::IntToFloat { dst, .. }
        | Instr::FloatToInt { dst, .. }
        | Instr::FloatCast { dst, .. }
        | Instr::Select { dst, .. }
        | Instr::Trunc { dst, .. }
        | Instr::Taken { dst, .. } => {
            *dst = map_v(*dst);
        }
        Instr::Call { dst, .. }
        | Instr::CallExtern { dst, .. }
        | Instr::CallIndirect { dst, .. }
        | Instr::Intrinsic { dst, .. } => {
            if let Some(d) = dst {
                *d = map_v(*d);
            }
        }
        Instr::Store { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } | Instr::Pos { .. } | Instr::Give { .. } => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MemKey {
    Slot(SlotId, i64),
    Ptr(VReg),
}

pub(crate) fn mem_size_tag(size: MemSize) -> u8 {
    match size {
        MemSize::B1 => 1,
        MemSize::B2 => 2,
        MemSize::B4 => 4,
        MemSize::B8 => 8,
        MemSize::F32 => 5,
        MemSize::F64 => 9,
        MemSize::Row { of, n } => row_tag(of, n),
    }
}

/// A row's kind and length in a byte, past every number's: the lengths are powers of two.
fn row_tag(of: Kind, n: u8) -> u8 {
    debug_assert!(n.is_power_of_two());
    64 + of as u8 * 8 + n.trailing_zeros() as u8
}

pub fn mem_size_bytes(size: MemSize) -> i64 {
    match size {
        MemSize::B1 => 1,
        MemSize::B2 => 2,
        MemSize::B4 | MemSize::F32 => 4,
        MemSize::B8 | MemSize::F64 => 8,
        MemSize::Row { of, n } => n as i64 * of.bytes() as i64,
    }
}

fn tag_bytes(tag: u8) -> i64 {
    match tag {
        1 => 1,
        2 => 2,
        4 | 5 => 4,
        8 | 9 => 8,
        // `row_tag`
        _ => Kind::ALL[(tag as usize - 64) / 8].bytes() as i64 * (1 << (tag % 8)),
    }
}

/// Take out the stores and copies into a slot whose address is used for nothing but being
/// written through: nothing reads what they write. Returns whether any went.
fn remove_writes_to_unread_slots(f: &mut IrFn) -> bool {
    let mut def_count = vec![0usize; f.vreg_types.len()];
    for &(p, _) in &f.params {
        def_count[p] += 1;
    }
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                def_count[d] += 1;
            }
        }
    }
    // Each single-definition value holding an address in a slot, and its slot.
    let mut slot_of: HashMap<VReg, SlotId> = HashMap::default();
    loop {
        let before = slot_of.len();
        for bb in &f.blocks {
            for ins in &bb.instrs {
                match *ins {
                    Instr::SlotAddr { dst, slot } if def_count[dst] == 1 => {
                        slot_of.insert(dst, slot);
                    }
                    Instr::AddImm { dst, src, .. } if def_count[dst] == 1 => {
                        if let Some(&slot) = slot_of.get(&src) {
                            slot_of.insert(dst, slot);
                        }
                    }
                    _ => {}
                }
            }
        }
        if slot_of.len() == before {
            break;
        }
    }
    if slot_of.is_empty() {
        return false;
    }
    // A slot is read when an address in it is used for anything but writing through it, or for
    // working out another address in it.
    // A named local of a `--debug` build is read by a debugger at any moment: kept, as the other
    // passes keep it.
    let mut read: HashSet<SlotId> = f.slots.iter().filter(|s| s.local.is_some()).map(|s| s.id).collect();
    // Slots some of whose addresses are not known values: left alone.
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::SlotAddr { dst, slot } = *ins
                && def_count[dst] != 1
            {
                read.insert(slot);
            }
        }
    }
    let mut used = Few::<4>::new();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            used.clear();
            collect_used_vregs(ins, &mut used);
            match *ins {
                Instr::Store { addr, .. } => {
                    used.remove(&addr);
                }
                Instr::MemCopy { dst, .. } | Instr::MemZero { dst, .. } => {
                    used.remove(&dst);
                }
                Instr::AddImm { dst, src, .. } if slot_of.contains_key(&dst) => {
                    used.remove(&src);
                }
                _ => {}
            }
            for u in &used {
                if let Some(&slot) = slot_of.get(u) {
                    read.insert(slot);
                }
            }
        }
        let term_uses: Vec<VReg> = match bb.term {
            Terminator::Branch { cond, .. } => vec![cond],
            Terminator::Ret(Some((r, _))) => vec![r],
            _ => Vec::new(),
        };
        for u in term_uses {
            if let Some(&slot) = slot_of.get(&u) {
                read.insert(slot);
            }
        }
    }
    let unread = |v: VReg| slot_of.get(&v).is_some_and(|slot| !read.contains(slot));
    let mut removed = false;
    for bb in &mut f.blocks {
        let before = bb.instrs.len();
        bb.instrs.retain(|ins| match *ins {
            Instr::Store { addr, .. } => !unread(addr),
            Instr::MemCopy { dst, .. } | Instr::MemZero { dst, .. } => !unread(dst),
            _ => true,
        });
        removed |= bb.instrs.len() != before;
    }
    removed
}

fn ranges_overlap(a_off: i64, a_sz: i64, b_off: i64, b_sz: i64) -> bool {
    a_off < b_off + b_sz && b_off < a_off + a_sz
}

fn resolve_mem_key(v: VReg, slot_loc: &HashMap<VReg, (SlotId, i64)>) -> MemKey {
    if let Some(&(slot, off)) = slot_loc.get(&v) {
        MemKey::Slot(slot, off)
    } else {
        MemKey::Ptr(v)
    }
}

fn redundant_load_and_dead_store_elim(f: &mut IrFn, def_count: &[usize]) {
    // 1. Resolve single-def VRegs that point to exact (SlotId, offset)
    let mut slot_loc: HashMap<VReg, (SlotId, i64)> = HashMap::default();
    loop {
        let mut changed = false;
        for bb in &f.blocks {
            for ins in &bb.instrs {
                match *ins {
                    // Keep the insert out of the guard: a guard with side effects is easy to misread.
                    #[allow(clippy::collapsible_match)]
                    Instr::SlotAddr { dst, slot } if def_count[dst] == 1 => {
                        if slot_loc.insert(dst, (slot, 0)).is_none() {
                            changed = true;
                        }
                    }
                    Instr::AddImm { dst, src, imm } if def_count[dst] == 1 => {
                        if let Some(&(slot, off)) = slot_loc.get(&src)
                            && slot_loc.insert(dst, (slot, off.wrapping_add(imm))).is_none() {
                                changed = true;
                            }
                    }
                    Instr::Copy { dst, src } if def_count[dst] == 1 => {
                        if let Some(&loc) = slot_loc.get(&src)
                            && slot_loc.insert(dst, loc).is_none() {
                                changed = true;
                            }
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            break;
        }
    }

    // 2. Determine which slots have their address escape to pointers, calls, or dynamic indexing
    // A named local of a `--debug` build is read by a debugger at any moment, as if it had
    // escaped: every store to it is kept.
    let mut escaped_slots: HashSet<SlotId> = f.slots.iter().filter(|s| s.local.is_some()).map(|s| s.id).collect();
    let mark_if_slot = |v: VReg, slot_loc: &HashMap<VReg, (SlotId, i64)>, escaped: &mut HashSet<SlotId>| {
        if let Some(&(slot, _)) = slot_loc.get(&v) {
            escaped.insert(slot);
        }
    };
    for bb in &f.blocks {
        for ins in &bb.instrs {
            match ins {
                Instr::Load { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } | Instr::Pos { .. } | Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } => {}
                Instr::WideLoad { .. } | Instr::WideStore { .. } | Instr::LoadWhere { .. } | Instr::StoreWhere { .. } | Instr::WideOp { .. } | Instr::WideMath { .. } | Instr::Splat { .. } | Instr::Shuffle { .. } | Instr::WideSelect { .. } | Instr::WideMask { .. } => {
                    let mut used = Few::<4>::new();
                    collect_used_vregs(ins, &mut used);
                    used.iter().for_each(|&u| mark_if_slot(u, &slot_loc, &mut escaped_slots));
                }
                Instr::Store { val, .. } => {
                    mark_if_slot(*val, &slot_loc, &mut escaped_slots);
                }
                Instr::AddImm { dst, src, .. } | Instr::Copy { dst, src } => {
                    if def_count[*dst] != 1 {
                        mark_if_slot(*src, &slot_loc, &mut escaped_slots);
                    }
                }
                Instr::Call { args, .. } | Instr::CallExtern { args, .. } => {
                    for &(a, _) in args {
                        mark_if_slot(a, &slot_loc, &mut escaped_slots);
                    }
                }
                Instr::CallIndirect { callee, args, .. } => {
                    mark_if_slot(*callee, &slot_loc, &mut escaped_slots);
                    for &(a, _) in args {
                        mark_if_slot(a, &slot_loc, &mut escaped_slots);
                    }
                }
                Instr::Intrinsic { args, .. } => {
                    for &a in args {
                        mark_if_slot(a, &slot_loc, &mut escaped_slots);
                    }
                }
                Instr::Math { args, .. } => args.iter().for_each(|&a| mark_if_slot(a, &slot_loc, &mut escaped_slots)),
                Instr::BinOp { lhs, rhs, .. } => {
                    mark_if_slot(*lhs, &slot_loc, &mut escaped_slots);
                    mark_if_slot(*rhs, &slot_loc, &mut escaped_slots);
                }
                Instr::UnOp { src, .. }
                | Instr::MulImm { src, .. }
                | Instr::DivImm { src, .. }
                | Instr::ShlImm { src, .. }
                | Instr::ShrImm { src, .. }
                | Instr::IntToFloat { src, .. }
                | Instr::FloatToInt { src, .. }
                | Instr::FloatCast { src, .. }
                | Instr::Trunc { src, .. } => {
                    mark_if_slot(*src, &slot_loc, &mut escaped_slots);
                }
                Instr::Select { yes, no, .. } => {
                    mark_if_slot(*yes, &slot_loc, &mut escaped_slots);
                    mark_if_slot(*no, &slot_loc, &mut escaped_slots);
                }
                Instr::ConstInt { .. }
                | Instr::ConstFloat { .. }
                | Instr::StringAddr { .. }
                | Instr::GlobalAddr { .. }
                | Instr::FnAddr { .. }
                | Instr::ExternAddr { .. }
                | Instr::SlotAddr { .. }
                | Instr::Taken { .. } => {}
                Instr::Give { vals } => vals.iter().for_each(|v| mark_if_slot(v.0, &slot_loc, &mut escaped_slots)),
            }
        }
        match bb.term {
            Terminator::Branch { cond, .. } => mark_if_slot(cond, &slot_loc, &mut escaped_slots),
            Terminator::Ret(Some((r, _))) => mark_if_slot(r, &slot_loc, &mut escaped_slots),
            _ => {}
        }
    }

    // 3. Per-basic-block Store-to-Load Forwarding, Redundant-Load Elimination, and Dead-Store Elimination
    for bb in &mut f.blocks {
        let mut known_store: MemCache<(), (VReg, IrTy)> = MemCache::default();
        let mut known_load: MemCache<bool, VReg> = MemCache::default();
        // Stores to slots that do not escape, not yet read: (slot, offset, tag) -> index.
        let mut pending_store: MemCache<(), usize> = MemCache::default();
        let mut dead_indices: HashSet<usize> = HashSet::default();

        for (idx, ins) in bb.instrs.iter_mut().enumerate() {
            // A promoted pointer variable is a multi-def vreg. Once it is redefined, anything
            // cached under it as an address describes the memory the old pointer named.
            if let Some(d) = instr_def_any(ins)
                && def_count[d] != 1 {
                    known_store.forget_ptr(d);
                    known_load.forget_ptr(d);
                }
            match *ins {
                Instr::Load {
                    dst,
                    addr,
                    size,
                    signed,
                } => {
                    let key = resolve_mem_key(addr, &slot_loc);
                    let sz_tag = mem_size_tag(size);
                    let sz_bytes = mem_size_bytes(size);

                    // Reading a slot makes any overlapping pending stores live
                    if let MemKey::Slot(s, off) = key {
                        pending_store.forget_range(s, off, sz_bytes);
                    }

                    // Store-to-load forwarding
                    if let Some((val, val_ty)) = known_store.get(&(key, sz_tag, ()))
                        && f.vreg_types[dst] == val_ty {
                            *ins = match size {
                                MemSize::B8 | MemSize::F32 | MemSize::F64 | MemSize::Row { .. } => {
                                    Instr::Copy { dst, src: val }
                                }
                                MemSize::B1 | MemSize::B2 | MemSize::B4 => Instr::Trunc {
                                    dst,
                                    src: val,
                                    size,
                                    signed,
                                },
                            };
                            if def_count[dst] == 1 {
                                known_load.insert((key, sz_tag, signed), dst, &escaped_slots);
                            }
                            continue;
                        }

                    // A union read as the other kind of number than was put in it: the same bits.
                    let (other, op, float) = match size {
                        MemSize::B8 => (MemSize::F64, MathOp::Bits, IrTy::F64),
                        MemSize::B4 if !signed => (MemSize::F32, MathOp::Bits, IrTy::F32),
                        MemSize::F64 => (MemSize::B8, MathOp::FromBits, IrTy::F64),
                        MemSize::F32 => (MemSize::B4, MathOp::FromBits, IrTy::F32),
                        _ => (size, MathOp::Bits, IrTy::I64),
                    };
                    if float != IrTy::I64
                        && let Some((val, _)) = known_store.get(&(key, mem_size_tag(other), ()))
                        && f.vreg_types[dst] == op.gives(float)
                    {
                        *ins = Instr::Math { dst, op, args: [val; 3], ty: float };
                        if def_count[dst] == 1 {
                            known_load.insert((key, sz_tag, signed), dst, &escaped_slots);
                        }
                        continue;
                    }

                    // Redundant-load elimination
                    if let Some(prev_dst) = known_load.get(&(key, sz_tag, signed))
                        && f.vreg_types[dst] == f.vreg_types[prev_dst] {
                            *ins = Instr::Copy { dst, src: prev_dst };
                            continue;
                        }

                    if def_count[dst] == 1 {
                        known_load.insert((key, sz_tag, signed), dst, &escaped_slots);
                    }
                }
                Instr::Store { addr, val, size } => {
                    let key = resolve_mem_key(addr, &slot_loc);
                    let sz_tag = mem_size_tag(size);
                    let sz_bytes = mem_size_bytes(size);

                    match key {
                        MemKey::Slot(s, off) if !escaped_slots.contains(&s) => {
                            // Dead-store elimination: overwriting exact same unread non-escaped slot
                            if let Some(prev_idx) = pending_store.take(&(key, sz_tag, ())) {
                                dead_indices.insert(prev_idx);
                            }
                            // Remove any overlapping pending stores on this slot
                            pending_store.forget_range(s, off, sz_bytes);
                            pending_store.insert((key, sz_tag, ()), idx, &escaped_slots);

                            // Invalidate overlapping cached loads/stores on this slot
                            known_store.forget_range(s, off, sz_bytes);
                            known_load.forget_range(s, off, sz_bytes);
                        }
                        // An escaped slot may alias pointers, and a pointer store may write
                        // any memory but a slot that does not escape.
                        _ => {
                            known_store.forget_volatile();
                            known_load.forget_volatile();
                        }
                    }

                    if def_count[val] == 1 {
                        known_store.insert((key, sz_tag, ()), (val, f.vreg_types[val]), &escaped_slots);
                    }
                }
                Instr::MemCopy { dst, src, size, .. } => {
                    let sz_bytes = size as i64;
                    if let MemKey::Slot(s, off) = resolve_mem_key(src, &slot_loc) {
                        pending_store.forget_range(s, off, sz_bytes);
                    }
                    match resolve_mem_key(dst, &slot_loc) {
                        MemKey::Slot(s, off) if !escaped_slots.contains(&s) => {
                            pending_store.forget_range(s, off, sz_bytes);
                            known_store.forget_range(s, off, sz_bytes);
                            known_load.forget_range(s, off, sz_bytes);
                        }
                        _ => {
                            known_store.forget_volatile();
                            known_load.forget_volatile();
                        }
                    }
                }
                Instr::MemZero { dst, size } => {
                    let sz_bytes = size as i64;
                    match resolve_mem_key(dst, &slot_loc) {
                        MemKey::Slot(s, off) if !escaped_slots.contains(&s) => {
                            pending_store.forget_range(s, off, sz_bytes);
                            known_store.forget_range(s, off, sz_bytes);
                            known_load.forget_range(s, off, sz_bytes);
                        }
                        _ => {
                            known_store.forget_volatile();
                            known_load.forget_volatile();
                        }
                    }
                }
                // A prefetch changes nothing a program can see.
                Instr::Intrinsic { op: crate::builtins::Intrinsic::Prefetch, .. } => {}
                _ if crate::joined::writes_memory(ins) => {
                    // Calls, atomics and stores of some lanes of a row may mutate pointers and escaped slots, but not
                    // non-escaped locals
                    known_store.forget_volatile();
                    known_load.forget_volatile();
                }
                _ => {}
            }
        }

        // Non-escaped local stores that are never read before `ret` are dead
        if matches!(bb.term, Terminator::Ret(_)) {
            for &prev_idx in pending_store.map.values() {
                dead_indices.insert(prev_idx);
            }
        }

        if !dead_indices.is_empty() {
            let mut cur = 0usize;
            bb.instrs.retain(|_| {
                let keep = !dead_indices.contains(&cur);
                cur += 1;
                keep
            });
        }
    }
}

/// What one block knows is in memory: the value a store left or a load read, under its
/// address, size tag and one more part `X` of the key. Each entry is also listed where it can
/// be forgotten from, so that forgetting touches only the entries it can affect: under its
/// slot and offset for a slot that does not escape (only a write to that slot changes it),
/// and otherwise in `volatile` (a call or a store through a pointer may change it), and under
/// its vreg for a pointer address (redefining the vreg changes what it names). Scanning every
/// entry on each store or call costs the square of the block's length.
struct MemCache<X, V> {
    map: HashMap<MemCacheKey<X>, V>,
    by_slot: HashMap<SlotId, BTreeMap<i64, Vec<MemCacheKey<X>>>>,
    by_ptr: HashMap<VReg, Vec<MemCacheKey<X>>>,
    volatile: Vec<MemCacheKey<X>>,
}

/// An address, a size tag and the rest of a `MemCache` key.
type MemCacheKey<X> = (MemKey, u8, X);

impl<X, V> Default for MemCache<X, V> {
    fn default() -> Self {
        MemCache { map: HashMap::default(), by_slot: HashMap::default(), by_ptr: HashMap::default(), volatile: Vec::new() }
    }
}

impl<X: Copy + Eq + std::hash::Hash, V: Copy> MemCache<X, V> {
    fn get(&self, k: &MemCacheKey<X>) -> Option<V> {
        self.map.get(k).copied()
    }

    fn insert(&mut self, k: MemCacheKey<X>, v: V, escaped: &HashSet<SlotId>) {
        // An entry already there is already listed.
        if self.map.insert(k, v).is_some() {
            return;
        }
        match k.0 {
            MemKey::Slot(s, off) if !escaped.contains(&s) => {
                self.by_slot.entry(s).or_default().entry(off).or_default().push(k)
            }
            MemKey::Slot(..) => self.volatile.push(k),
            MemKey::Ptr(p) => {
                self.volatile.push(k);
                self.by_ptr.entry(p).or_default().push(k);
            }
        }
    }

    /// Remove and return the entry under `k`, of a slot that does not escape.
    fn take(&mut self, k: &MemCacheKey<X>) -> Option<V> {
        let v = self.map.remove(k)?;
        if let MemKey::Slot(s, off) = k.0
            && let Some(at) = self.by_slot.get_mut(&s)
            && let Some(list) = at.get_mut(&off)
        {
            list.retain(|e| e != k);
            if list.is_empty() {
                at.remove(&off);
            }
        }
        Some(v)
    }

    /// Forget the entries of the slot `s`, which does not escape, that overlap `len` bytes at
    /// `off`.
    fn forget_range(&mut self, s: SlotId, off: i64, len: i64) {
        let MemCache { map, by_slot, .. } = self;
        let Some(at) = by_slot.get_mut(&s) else { return };
        // An entry is at most `WIDEST` bytes long, so one that overlaps starts after `off - WIDEST`.
        let hit: Vec<i64> = at.range(off.saturating_sub(WIDEST - 1)..off.saturating_add(len)).map(|(&o, _)| o).collect();
        for o in hit {
            let list = at.get_mut(&o).unwrap();
            list.retain(|k| {
                let overlaps = ranges_overlap(o, tag_bytes(k.1), off, len);
                if overlaps {
                    map.remove(k);
                }
                !overlaps
            });
            if list.is_empty() {
                at.remove(&o);
            }
        }
    }

    /// Forget everything a call or a store through a pointer may change: entries under a
    /// pointer and in slots that escape.
    fn forget_volatile(&mut self) {
        for k in self.volatile.drain(..) {
            self.map.remove(&k);
        }
        self.by_ptr.clear();
    }

    /// Forget the entries addressed through the vreg `p`, which is being redefined.
    fn forget_ptr(&mut self, p: VReg) {
        // Their places in `volatile` stay; removing an absent key there later does nothing.
        for k in self.by_ptr.remove(&p).unwrap_or_default() {
            self.map.remove(&k);
        }
    }
}

/// Remove a `MemZero` whose every byte is stored again later in the same block before
/// anything could read it. A result built in memory is zeroed first and then has every field
/// written (an error union's tag and payload, a struct literal), so the zeroing is dead.
/// Addresses are compared as a base value written once plus a constant offset; any load,
/// copy, call or other instruction that might read memory ends the search, so the zeroing is
/// kept unless it is certainly overwritten.
fn remove_overwritten_zeroing(f: &mut IrFn, def_count: &[usize]) {
    // Each single-definition `AddImm` address as (base, offset).
    let mut base: HashMap<VReg, (VReg, i64)> = HashMap::default();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::AddImm { dst, src, imm } = *ins
                && def_count.get(dst) == Some(&1) {
                    let (b, o) = base.get(&src).copied().unwrap_or((src, 0));
                    base.insert(dst, (b, o + imm));
                }
        }
    }
    let resolve = |v: VReg| base.get(&v).copied().unwrap_or((v, 0));
    for bb in &mut f.blocks {
        let mut dead: Vec<usize> = Vec::new();
        for (k, ins) in bb.instrs.iter().enumerate() {
            let Instr::MemZero { dst, size } = *ins else { continue };
            if size == 0 || size > 64 {
                continue;
            }
            let (zb, zo) = resolve(dst);
            // A variable may be assigned more than once, and an address worked out from an
            // earlier value of it names other memory; only a base written once is the same
            // address wherever it is used.
            if def_count.get(zb) != Some(&1) {
                continue;
            }
            let full: u64 = if size == 64 { u64::MAX } else { (1u64 << size) - 1 };
            let mut covered = 0u64;
            // The stores that fill a value follow its zeroing closely: 64 one-byte fields take
            // about 200 instructions. Looking further would cost the square of the block's
            // length when padding is never written, and keeping a zeroing is always safe.
            for later in bb.instrs[k + 1..].iter().filter(|i| !i.is_mark()).take(256) {
                // The base must still hold the same address.
                if instr_def_any(later) == Some(zb) {
                    break;
                }
                match *later {
                    Instr::Store { addr, size: s, .. } => {
                        let (b, o) = resolve(addr);
                        if b != zb {
                            continue;
                        }
                        let len = match s {
                            MemSize::Row { .. } => mem_size_bytes(s),
                            MemSize::B1 => 1,
                            MemSize::B2 => 2,
                            MemSize::B4 | MemSize::F32 => 4,
                            MemSize::B8 | MemSize::F64 => 8,
                        };
                        for byte in o..o + len {
                            let rel = byte - zo;
                            if (0..size as i64).contains(&rel) {
                                covered |= 1u64 << rel;
                            }
                        }
                        if covered == full {
                            dead.push(k);
                            break;
                        }
                    }
                    Instr::MemZero { dst: d2, size: s2 } => {
                        let (b, o) = resolve(d2);
                        if b != zb {
                            continue;
                        }
                        for byte in o..o + s2 as i64 {
                            let rel = byte - zo;
                            if (0..size as i64).contains(&rel) {
                                covered |= 1u64 << rel;
                            }
                        }
                        if covered == full {
                            dead.push(k);
                            break;
                        }
                    }
                    // Instructions that read no memory.
                    Instr::ConstInt { .. }
                    | Instr::ConstFloat { .. }
                    | Instr::Copy { .. }
                    | Instr::StringAddr { .. }
                    | Instr::GlobalAddr { .. }
                    | Instr::FnAddr { .. }
                    | Instr::ExternAddr { .. }
                    | Instr::SlotAddr { .. }
                    | Instr::AddImm { .. }
                    | Instr::MulImm { .. }
                    | Instr::DivImm { .. }
                    | Instr::ShlImm { .. }
                    | Instr::ShrImm { .. }
                    | Instr::UnOp { .. }
                    | Instr::Math { .. }
                    | Instr::BinOp { .. }
                    | Instr::IntToFloat { .. }
                    | Instr::FloatToInt { .. }
                    | Instr::FloatCast { .. }
                    | Instr::Splat { .. }
                    | Instr::WideSelect { .. }
                    | Instr::WideMask { .. }
                    | Instr::Trunc { .. } => {}
                    _ => break,
                }
            }
        }
        // One pass: removing them one at a time moves the rest of the block each time.
        if !dead.is_empty() {
            let mut k = 0;
            let mut next = dead.iter().peekable();
            bb.instrs.retain(|_| {
                let drop = next.peek() == Some(&&k);
                if drop {
                    next.next();
                }
                k += 1;
                !drop
            });
        }
    }
}

fn is_worth_hoisting(ins: &Instr) -> bool {
    // A constant too wide for an instruction to hold takes one of its own, ten bytes; where
    // no register is left for it, the emitter makes it where it is used, as it would have.
    matches!(ins, Instr::ConstInt { val, .. } if i32::try_from(*val).is_err()) || matches!(
        ins,
        Instr::BinOp { op, .. } if !matches!(op, BinaryOp::Div | BinaryOp::Mod)
    ) || matches!(ins, Instr::Math { op, .. } if *op != MathOp::DivWide) || matches!(
        ins,
        Instr::UnOp { .. }
            | Instr::AddImm { .. }
            | Instr::MulImm { .. }
            | Instr::DivImm { .. }
            | Instr::ShlImm { .. }
            | Instr::ShrImm { .. }
            | Instr::IntToFloat { .. }
            | Instr::FloatToInt { .. }
            | Instr::FloatCast { .. }
            | Instr::Trunc { .. }
            | Instr::Splat { .. }
            | Instr::StringAddr { .. }
            | Instr::GlobalAddr { .. }
            | Instr::FnAddr { .. }
            | Instr::ExternAddr { .. }
            | Instr::Call { .. }
    )
}

/// Pass 2.6: Loop-Invariant Code Motion (LICM).
/// Finds natural loops via dominators + back-edges, identifies single-def pure
/// instructions whose operands are loop-invariant and dominate the loop header,
/// and hoists non-trivial computations (plus their invariant operand defs) into
/// a dedicated or existing preheader block.
fn licm_fn(f: &mut IrFn, calls: &dyn Fn(FnId) -> Calls) {
    let n = f.blocks.len();
    if n < 2 {
        return;
    }

    // 1. Reachability & predecessor lists
    let mut reachable = vec![false; n];
    let mut preds: Vec<Few> = vec![Few::new(); n];
    let mut q = VecDeque::new();
    reachable[0] = true;
    q.push_back(0);
    while let Some(u) = q.pop_front() {
        let mut add_edge = |v: usize| {
            if v < n {
                preds[v].push(u);
                if !reachable[v] {
                    reachable[v] = true;
                    q.push_back(v);
                }
            }
        };
        match f.blocks[u].term {
            Terminator::Jump(t) => add_edge(t),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                add_edge(then_bb);
                add_edge(else_bb);
            }
            Terminator::Ret(_) | Terminator::None | Terminator::TailCall { .. } => {}
            Terminator::Switch { .. } => unreachable!("switches are formed after every other pass"),
        }
    }

    // 2. Dominators of the reachable blocks
    let doms = DomTree::build(n, &preds);

    // 3. Collect natural loops grouped by header `h` (back-edge u -> h where h dominates u)
    let mut loops_by_header: HashMap<usize, HashSet<usize>> = HashMap::default();
    for u in 0..n {
        if !reachable[u] {
            continue;
        }
        let mut succs = Vec::new();
        match f.blocks[u].term {
            Terminator::Jump(t) => succs.push(t),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                succs.push(then_bb);
                succs.push(else_bb);
            }
            Terminator::Ret(_) | Terminator::None | Terminator::TailCall { .. } => {}
            Terminator::Switch { .. } => unreachable!("switches are formed after every other pass"),
        }
        for h in succs {
            if h < n && reachable[h] && doms.dominates(h, u) {
                let body = loops_by_header.entry(h).or_default();
                body.insert(h);
                if body.insert(u) {
                    let mut work = VecDeque::new();
                    work.push_back(u);
                    while let Some(cur) = work.pop_front() {
                        for &p in &preds[cur] {
                            if reachable[p] && body.insert(p) {
                                work.push_back(p);
                            }
                        }
                    }
                }
            }
        }
    }
    if loops_by_header.is_empty() {
        return;
    }

    // Process innermost (smallest) loops first
    let mut loops: Vec<(usize, HashSet<usize>)> = loops_by_header.into_iter().collect();
    loops.sort_by_key(|(h, body)| (body.len(), *h));

    // How many times each value is written, and in which blocks (parameters in block 0).
    let mut def_count = vec![0usize; f.vreg_types.len()];
    let mut def_blocks: Vec<Few> = vec![Few::new(); f.vreg_types.len()];
    for &(p, _) in &f.params {
        def_count[p] += 1;
        def_blocks[p].push(0);
    }
    for (bi, bb) in f.blocks.iter().enumerate() {
        for ins in &bb.instrs {
            if let Some(d) = instr_def_any(ins) {
                def_count[d] += 1;
                def_blocks[d].push(bi);
            }
        }
    }

    for (header, body) in loops {
        if header == 0 {
            continue;
        }
        // Outside predecessors of the loop header
        let outside_preds: Vec<usize> = preds[header]
            .iter()
            .copied()
            .filter(|p| reachable[*p] && !body.contains(p))
            .collect();
        if outside_preds.is_empty() {
            continue;
        }

        // All VRegs defined anywhere inside this loop
        let mut loop_defs: HashSet<VReg> = HashSet::default();
        for &bi in &body {
            for ins in &f.blocks[bi].instrs {
                if let Some(d) = instr_def_any(ins) {
                    loop_defs.insert(d);
                }
            }
        }

        // Phase A: fixed-point discovery of loop-invariant pure single-def instructions
        let mut invariant_vregs: HashSet<VReg> = HashSet::default();
        let mut invariant_order: Vec<(usize, usize, VReg)> = Vec::new();
        let mut invariant_loc: HashMap<VReg, (usize, usize)> = HashMap::default();
        let mut body_sorted: Vec<usize> = body.iter().copied().collect();
        body_sorted.sort_unstable();

        // The blocks every turn passes: those over each block that goes back to the header.
        let back: Vec<usize> = preds[header].iter().copied().filter(|p| body.contains(p)).collect();
        let turns_through = |b: usize| back.iter().all(|&p| doms.dominates(b, p));

        loop {
            let mut progress = false;
            for &bi in &body_sorted {
                for (ii, ins) in f.blocks[bi].instrs.iter().enumerate() {
                    // A call is made once before the loop only where every turn makes it.
                    let called = match *ins {
                        Instr::Call { dst, fn_id, .. } if calls(fn_id) == Calls::AnswersSurely && turns_through(bi) => dst,
                        _ => None,
                    };
                    let Some(dst) = pure_dst(ins).or(called) else {
                        continue;
                    };
                    if def_count[dst] != 1 || invariant_vregs.contains(&dst) {
                        continue;
                    }
                    let mut uses = Few::<4>::new();
                    collect_used_vregs(ins, &mut uses);
                    let all_ok = uses.iter().all(|&u| {
                        if loop_defs.contains(&u) {
                            invariant_vregs.contains(&u)
                        } else {
                            // Written nowhere in the loop, and on every way to it: the count of a
                            // loop round this one is, though it is written twice.
                            def_blocks[u].iter().any(|&db| db < n && doms.dominates(db, header))
                        }
                    });
                    if all_ok {
                        invariant_vregs.insert(dst);
                        invariant_order.push((bi, ii, dst));
                        invariant_loc.insert(dst, (bi, ii));
                        progress = true;
                    }
                }
            }
            if !progress {
                break;
            }
        }

        // Phase B: select non-trivial invariant computations + their invariant dependencies
        let mut hoist_vregs: HashSet<VReg> = HashSet::default();
        let is_call = |i: &Instr| matches!(i, Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. });
        let mut calls_in_it = None;
        let mut work = VecDeque::new();
        for &(bi, ii, dst) in &invariant_order {
            // A row that lasts past a call is kept in the frame, and put together again as soon.
            if matches!(f.blocks[bi].instrs[ii], Instr::Splat { .. }) && *calls_in_it.get_or_insert_with(|| body.iter().any(|&b| f.blocks[b].instrs.iter().any(is_call))) {
                continue;
            }
            if is_worth_hoisting(&f.blocks[bi].instrs[ii]) && hoist_vregs.insert(dst) {
                work.push_back(dst);
            }
        }
        while let Some(v) = work.pop_front() {
            let (bi, ii) = invariant_loc[&v];
            let mut uses = Few::<4>::new();
            collect_used_vregs(&f.blocks[bi].instrs[ii], &mut uses);
            for u in uses {
                if invariant_vregs.contains(&u) && hoist_vregs.insert(u) {
                    work.push_back(u);
                }
            }
        }
        if hoist_vregs.is_empty() {
            continue;
        }

        // Collect hoisted instructions in dependency-safe discovery order
        let mut hoisted_instrs: Vec<Instr> = Vec::new();
        let mut to_remove: HashMap<usize, HashSet<usize>> = HashMap::default();
        for &(bi, ii, dst) in &invariant_order {
            if hoist_vregs.contains(&dst) {
                hoisted_instrs.push(f.blocks[bi].instrs[ii].clone());
                to_remove.entry(bi).or_default().insert(ii);
            }
        }

        // Determine or create preheader block
        let preheader = if outside_preds.len() == 1
            && matches!(f.blocks[outside_preds[0]].term, Terminator::Jump(t) if t == header)
        {
            outside_preds[0]
        } else {
            let new_id = f.blocks.len();
            f.blocks.push(BasicBlock {
                id: new_id,
                instrs: Vec::new(),
                term: Terminator::Jump(header),
            });
            for &op in &outside_preds {
                match &mut f.blocks[op].term {
                    Terminator::Jump(t) if *t == header => *t = new_id,
                    Terminator::Branch {
                        then_bb, else_bb, ..
                    } => {
                        if *then_bb == header {
                            *then_bb = new_id;
                        }
                        if *else_bb == header {
                            *else_bb = new_id;
                        }
                    }
                    _ => {}
                }
            }
            new_id
        };

        // Remove hoisted instructions from loop blocks and append to preheader
        for (bi, idxs) in to_remove {
            let mut cur = 0usize;
            f.blocks[bi].instrs.retain(|_| {
                let keep = !idxs.contains(&cur);
                cur += 1;
                keep
            });
        }
        for ins in &hoisted_instrs {
            if let Some(d) = instr_def_any(ins) {
                def_blocks[d] = [preheader].into_iter().collect();
            }
        }
        f.blocks[preheader].instrs.extend(hoisted_instrs);
    }
}

/// Whether a path goes from just after the copy at `copy`, through the definition of its source
/// at `def`, to one of the copy's `uses`, without the copy running again: there the use would
/// read the source's new value in place of the copied one.
fn copy_may_read_stale(
    f: &IrFn,
    succs: &[Vec<BlockId>],
    copy: (BlockId, usize),
    def: (BlockId, usize),
    uses: &[(BlockId, usize)],
) -> bool {
    // (block, first position to look at, whether the source has been defined again)
    let mut stack = vec![(copy.0, copy.1 + 1, false)];
    let mut seen: HashSet<(BlockId, bool)> = HashSet::default();
    while let Some((b, from, mut redefined)) = stack.pop() {
        let end = f.blocks[b].instrs.len();
        let mut stopped = false;
        for pos in from..=end {
            // An instruction reads before it writes.
            if redefined && uses.contains(&(b, pos)) {
                return true;
            }
            if (b, pos) == copy {
                stopped = true;
                break;
            }
            if (b, pos) == def {
                redefined = true;
            }
        }
        if stopped {
            continue;
        }
        for &s in &succs[b] {
            if seen.insert((s, redefined)) {
                stack.push((s, 0, redefined));
            }
        }
    }
    false
}

/// `copies` holds copies, by what they write, of a value written once into another written once. For
/// each, the furthest value back along them that every read of it may read in its place.
///
/// The IR is not in SSA form: a variable assigned once may be read on a path its one assignment is not
/// on, as a loop's next turn reads what an earlier turn kept, by when what it was copied from may have
/// been defined again (BUG 206: a `?str` kept from a loop's first turn was read as the current turn's).
/// So no path may go from the copy, through a definition of the value read instead, to a read, without
/// passing the copy again. That is asked of each value back along the copies: that each copy of a run
/// holds what it was made from does not say the last holds what the first was made from.
fn copies_that_hold(f: &IrFn, copies: HashMap<VReg, VReg>) -> HashMap<VReg, VReg> {
    if copies.is_empty() {
        return copies;
    }
    let (preds, doms) = reachable_preds_and_doms(f);
    let mut succs: Vec<Vec<BlockId>> = vec![Vec::new(); f.blocks.len()];
    for (b, ps) in preds.iter().enumerate() {
        for &p in ps {
            succs[p].push(b);
        }
    }
    // Where each copied value and each copy is defined, and where each copy is read.
    let mut def_at: HashMap<VReg, (BlockId, usize)> = HashMap::default();
    let mut uses_at: HashMap<VReg, Vec<(BlockId, usize)>> = HashMap::default();
    let wanted: HashSet<VReg> = copies.iter().flat_map(|(&dst, &src)| [dst, src]).collect();
    let mut used = Few::<4>::new();
    for (bi, bb) in f.blocks.iter().enumerate().filter(|b| doms.reachable(b.0)) {
        for (ii, ins) in bb.instrs.iter().enumerate() {
            if let Some(d) = instr_def_any(ins)
                && wanted.contains(&d)
            {
                def_at.insert(d, (bi, ii));
            }
            used.clear();
            collect_used_vregs(ins, &mut used);
            for &v in used.iter().filter(|v| copies.contains_key(v)) {
                uses_at.entry(v).or_default().push((bi, ii));
            }
        }
        crate::codegen::emit::for_each_term_use(&bb.term, |v| {
            if copies.contains_key(&v) {
                uses_at.entry(v).or_default().push((bi, bb.instrs.len()));
            }
        });
    }
    let before = |a: (BlockId, usize), b: (BlockId, usize)| if a.0 == b.0 { a.1 < b.1 } else { doms.dominates(a.0, b.0) };
    let mut held = HashMap::default();
    for (&dst, &src) in &copies {
        // One no path reaches is read nowhere.
        let Some(&copy) = def_at.get(&dst) else { continue };
        let uses = uses_at.get(&dst).map(Vec::as_slice).unwrap_or(&[]);
        let after_it = uses.iter().all(|&u| before(copy, u));
        let holds = |src: VReg| {
            // A parameter is defined once, before everything. In SSA's case the source is defined
            // before the copy, and the copy before every use.
            def_at.get(&src).is_none_or(|&def| before(def, copy) && after_it || !copy_may_read_stale(f, &succs, copy, def, uses))
        };
        let mut back = Some(src);
        for _ in 0..32 {
            let Some(src) = back.filter(|&s| s != dst && holds(s)) else { break };
            held.insert(dst, src);
            back = copies.get(&src).copied();
        }
    }
    held
}

/// Pass 2.55: Cross-Block Single-Def Copy Propagation & Fixed-Point Constant Propagation.
/// Eliminates redundant SSA `Copy` chains spanning multiple basic blocks and folds
/// multi-block constant expressions & constant branches to a fixed point.
fn global_copy_and_const_prop(f: &mut IrFn, def_count: &[usize]) {
    // 1. A copy of a value written once, itself written once, is that value wherever it still holds it.
    let mut copies: HashMap<VReg, VReg> = HashMap::default();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::Copy { dst, src } = *ins
            && dst != src
            && def_count.get(dst) == Some(&1)
            && def_count.get(src) == Some(&1)
            && f.vreg_types.get(dst) == f.vreg_types.get(src)
        {
            copies.insert(dst, src);
        }
    }
    let copies = copies_that_hold(f, copies);
    if !copies.is_empty() {
        let resolve = |v: VReg| copies.get(&v).copied().unwrap_or(v);
        for bb in &mut f.blocks {
            for ins in &mut bb.instrs {
                remap_uses(ins, &resolve);
            }
            match &mut bb.term {
                Terminator::Branch { cond, .. } => *cond = resolve(*cond),
                Terminator::Ret(Some((r, _))) => *r = resolve(*r),
                _ => {}
            }
        }
    }

    // 2. Fixed-point cross-block constant folding for single-def VRegs
    let mut const_ints: HashMap<VReg, i64> = HashMap::default();
    let mut const_floats: HashMap<VReg, f64> = HashMap::default();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            match *ins {
                Instr::ConstInt { dst, val }
                    if def_count.get(dst).copied().unwrap_or(2) == 1 =>
                {
                    const_ints.insert(dst, val);
                }
                Instr::ConstFloat { dst, val }
                    if def_count.get(dst).copied().unwrap_or(2) == 1 =>
                {
                    const_floats.insert(dst, val);
                }
                _ => {}
            }
        }
    }

    loop {
        let mut progress = false;
        for bb in &mut f.blocks {
            for ins in &mut bb.instrs {
                let Some(d) = pure_dst(ins) else {
                    continue;
                };
                if def_count.get(d).copied().unwrap_or(2) != 1
                    || const_ints.contains_key(&d)
                    || const_floats.contains_key(&d)
                {
                    continue;
                }
                match *ins {
                    Instr::Copy { src, .. } => {
                        if let Some(&v) = const_ints.get(&src) {
                            *ins = Instr::ConstInt { dst: d, val: v };
                            const_ints.insert(d, v);
                            progress = true;
                        } else if let Some(&v) = const_floats.get(&src) {
                            *ins = Instr::ConstFloat { dst: d, val: v };
                            const_floats.insert(d, v);
                            progress = true;
                        }
                    }
                    Instr::AddImm { src, imm, .. } => {
                        if let Some(&v) = const_ints.get(&src) {
                            let r = v.wrapping_add(imm);
                            *ins = Instr::ConstInt { dst: d, val: r };
                            const_ints.insert(d, r);
                            progress = true;
                        }
                    }
                    Instr::MulImm { src, imm, .. } => {
                        if let Some(&v) = const_ints.get(&src) {
                            let r = v.wrapping_mul(imm as i64);
                            *ins = Instr::ConstInt { dst: d, val: r };
                            const_ints.insert(d, r);
                            progress = true;
                        }
                    }
                    Instr::DivImm { src, divisor, signed, rem, .. } => {
                        if let Some(r) = const_ints.get(&src).and_then(|&v| fold_div_imm(v, divisor, signed, rem)) {
                            *ins = Instr::ConstInt { dst: d, val: r };
                            const_ints.insert(d, r);
                            progress = true;
                        }
                    }
                    Instr::ShlImm { src, shift, .. } => {
                        if let Some(&v) = const_ints.get(&src) {
                            let r = v.wrapping_shl(shift as u32);
                            *ins = Instr::ConstInt { dst: d, val: r };
                            const_ints.insert(d, r);
                            progress = true;
                        }
                    }
                    Instr::ShrImm {
                        src, shift, signed, ..
                    } => {
                        if let Some(&v) = const_ints.get(&src) {
                            let r = if signed {
                                v.wrapping_shr(shift as u32)
                            } else {
                                ((v as u64).wrapping_shr(shift as u32)) as i64
                            };
                            *ins = Instr::ConstInt { dst: d, val: r };
                            const_ints.insert(d, r);
                            progress = true;
                        }
                    }
                    Instr::BinOp {
                        op,
                        lhs,
                        rhs,
                        ty: IrTy::I64,
                        signed,
                        ..
                    } => {
                        if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs))
                            && let Some(r) = fold_int_binop(op, a, b, signed) {
                                *ins = Instr::ConstInt { dst: d, val: r };
                                const_ints.insert(d, r);
                                progress = true;
                            }
                    }
                    Instr::Math { op, args, ty: IrTy::I64, .. } => {
                        let known = |v: VReg| const_ints.get(&v).map(|&i| i as u64);
                        if let Some(bits) = math_of_constants(op, &args, IrTy::I64, &known) {
                            *ins = Instr::ConstInt { dst: d, val: bits as i64 };
                            const_ints.insert(d, bits as i64);
                            progress = true;
                        }
                    }
                    Instr::UnOp {
                        op,
                        src,
                        ty: IrTy::I64,
                        ..
                    } => {
                        if let Some(&v) = const_ints.get(&src) {
                            let folded = match op {
                                UnaryOp::Neg => Some(v.wrapping_neg()),
                                UnaryOp::BitNot => Some(!v),
                                UnaryOp::Not => Some(if v == 0 { 1 } else { 0 }),
                            };
                            if let Some(r) = folded {
                                *ins = Instr::ConstInt { dst: d, val: r };
                                const_ints.insert(d, r);
                                progress = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !progress {
            break;
        }
    }

    // 3. Fold any newly-constant branches
    for bb in &mut f.blocks {
        if let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = bb.term
            && let Some(&c) = const_ints.get(&cond) {
                bb.term = Terminator::Jump(if c != 0 { then_bb } else { else_bb });
            }
    }
}

// ------------------------------------------------------------------ switches

/// A set of `i64` values: sorted, disjoint, inclusive ranges.
type ValueSet = Vec<(i64, i64)>;

/// The values `lo..=hi` and the block they go to.
type Segment = (i64, i64, BlockId);

fn set_intersect(a: &[(i64, i64)], b: &[(i64, i64)]) -> ValueSet {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if lo <= hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn set_complement(a: &[(i64, i64)]) -> ValueSet {
    let mut out = Vec::new();
    let mut next = Some(i64::MIN);
    for &(lo, hi) in a {
        if let Some(n) = next
            && n < lo
        {
            out.push((n, lo - 1));
        }
        next = hi.checked_add(1);
    }
    if let Some(n) = next {
        out.push((n, i64::MAX));
    }
    out
}

/// The values from `a` to `b` in unsigned order, as signed values.
fn unsigned_range(a: u64, b: u64) -> ValueSet {
    const TOP: u64 = i64::MAX as u64;
    if b <= TOP || a > TOP {
        vec![(a as i64, b as i64)]
    } else {
        vec![(i64::MIN, b as i64), (a as i64, i64::MAX)]
    }
}

/// The values `x` for which `x op c` holds, compared as 64-bit integers.
fn compare_set(op: BinaryOp, c: i64, signed: bool) -> Option<ValueSet> {
    use BinaryOp::*;
    let u = c as u64;
    Some(match (op, signed) {
        (Eq, _) => vec![(c, c)],
        (Ne, _) => set_complement(&[(c, c)]),
        (Lt, true) => c.checked_sub(1).map_or(Vec::new(), |h| vec![(i64::MIN, h)]),
        (Le, true) => vec![(i64::MIN, c)],
        (Gt, true) => c.checked_add(1).map_or(Vec::new(), |l| vec![(l, i64::MAX)]),
        (Ge, true) => vec![(c, i64::MAX)],
        (Lt, false) => u.checked_sub(1).map_or(Vec::new(), |h| unsigned_range(0, h)),
        (Le, false) => unsigned_range(0, u),
        (Gt, false) => u.checked_add(1).map_or(Vec::new(), |l| unsigned_range(l, u64::MAX)),
        (Ge, false) => unsigned_range(u, u64::MAX),
        _ => return None,
    })
}

/// A block that ends by comparing a value with a constant and branching on the result.
struct ChainTest {
    x: VReg,
    /// The values of `x` that go to `then_bb`.
    set: ValueSet,
    then_bb: BlockId,
    else_bb: BlockId,
}

/// Where a value is read: nowhere, in one block only, or in more than one.
#[derive(Clone, Copy, PartialEq)]
enum UseSite {
    Unused,
    One(BlockId),
    Many,
}

/// What `form_switches` knows about a function's values.
struct SwitchFacts {
    use_site: Vec<UseSite>,
    /// Values written once in the function, by a constant.
    single_const: HashMap<VReg, i64>,
    /// Values written once, by a byte with zeros above it.
    single_byte: HashSet<VReg>,
    written_once: Vec<bool>,
    /// What a copy is read as (`copies_that_hold`): tests of the two are tests of one value.
    copied: HashMap<VReg, VReg>,
}

impl SwitchFacts {
    fn of(f: &IrFn) -> Self {
        let n = f.vreg_types.len();
        let mut use_site = vec![UseSite::Unused; n];
        let mut def_count = vec![0usize; n];
        let mut const_val: HashMap<VReg, i64> = HashMap::default();
        let mut single_byte = HashSet::default();
        let mut copied = HashMap::default();
        for &(p, _) in &f.params {
            def_count[p] += 1;
        }
        let mut used = Few::<4>::new();
        for bb in &f.blocks {
            used.clear();
            for ins in &bb.instrs {
                collect_used_vregs(ins, &mut used);
                if let Some(d) = instr_def_any(ins) {
                    def_count[d] += 1;
                    match ins {
                        Instr::ConstInt { val, .. } => {
                            const_val.insert(d, *val);
                        }
                        Instr::Load { size: MemSize::B1, signed: false, .. } | Instr::Trunc { size: MemSize::B1, signed: false, .. } => {
                            single_byte.insert(d);
                        }
                        Instr::Copy { dst, src } if dst != src => {
                            copied.insert(*dst, *src);
                        }
                        _ => {}
                    }
                }
            }
            match &bb.term {
                Terminator::Branch { cond, .. } => {
                    used.insert(*cond);
                }
                Terminator::Ret(Some((v, _))) => {
                    used.insert(*v);
                }
                Terminator::TailCall { target, args } => {
                    if let TailTarget::Indirect(c) = target {
                        used.insert(*c);
                    }
                    used.extend(args.iter().map(|&(a, _)| a));
                }
                Terminator::Switch { val, .. } => {
                    used.insert(*val);
                }
                Terminator::Jump(_) | Terminator::Ret(None) | Terminator::None => {}
            }
            for &v in &used {
                use_site[v] = match use_site[v] {
                    UseSite::Unused => UseSite::One(bb.id),
                    UseSite::One(b) if b == bb.id => UseSite::One(b),
                    _ => UseSite::Many,
                };
            }
        }
        let single_const = const_val.into_iter().filter(|&(v, _)| def_count[v] == 1).collect();
        single_byte.retain(|&v| def_count[v] == 1);
        copied.retain(|&d, &mut s| def_count[d] == 1 && def_count[s] == 1);
        // (BUG 485: a value kept from an earlier turn of a loop was tested as the current turn's.)
        let copied = copies_that_hold(f, copied);
        SwitchFacts { use_site, single_const, single_byte, written_once: def_count.iter().map(|&n| n == 1).collect(), copied }
    }

    /// Read block `bb`'s ending as a `ChainTest`. Any block may be the head of a chain:
    /// only its last instruction and its ending are looked at. A block further along has
    /// to hold nothing but the test, so that going around it changes nothing else.
    fn test(&self, bb: &BasicBlock, head: bool) -> Option<ChainTest> {
        let Terminator::Branch { cond, then_bb, else_bb } = bb.term else {
            return None;
        };
        let (last, before) = bb.instrs[..=bb.instrs.iter().rposition(|i| !i.is_mark())?].split_last()?;
        let Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed } = *last else {
            return None;
        };
        if dst != cond {
            return None;
        }
        if !head {
            let only_constants = before.iter().all(|i| i.is_mark() || matches!(i, Instr::ConstInt { .. }));
            let all_local = bb.instrs.iter().filter_map(instr_def_any).all(|d| {
                matches!(self.use_site[d], UseSite::Unused) || self.use_site[d] == UseSite::One(bb.id)
            });
            if !only_constants || !all_local {
                return None;
            }
        }
        let constant = |v: VReg| -> Option<i64> {
            match before.iter().rev().find(|i| instr_def_any(i) == Some(v)) {
                Some(Instr::ConstInt { val, .. }) => Some(*val),
                Some(_) => None,
                None => self.single_const.get(&v).copied(),
            }
        };
        let defined_here = |v: VReg| before.iter().any(|i| instr_def_any(i) == Some(v));
        let (x, c, op) = match (constant(lhs), constant(rhs)) {
            (None, Some(c)) => (lhs, c, op),
            (Some(c), None) => {
                let flipped = match op {
                    BinaryOp::Lt => BinaryOp::Gt,
                    BinaryOp::Le => BinaryOp::Ge,
                    BinaryOp::Gt => BinaryOp::Lt,
                    BinaryOp::Ge => BinaryOp::Le,
                    other => other,
                };
                (rhs, c, flipped)
            }
            _ => return None,
        };
        // A test that writes over what it asks about leaves later tests of it another value.
        if x == dst || !head && defined_here(x) {
            return None;
        }
        let x = self.copied.get(&x).copied().unwrap_or(x);
        Some(ChainTest { x, set: compare_set(op, c, signed)?, then_bb, else_bb })
    }
}

/// The fewest blocks of compares worth turning into a switch.
const SWITCH_MIN_TESTS: usize = 4;
/// The most entries a jump table may have.
const SWITCH_MAX_TABLE: i128 = 1 << 16;

/// A run of blocks that compare one value with constants and branch on the results (what a
/// `match` on an integer, a `bool` or a union tag lowers to) becomes a jump table, or a
/// binary search where the values are too spread out for one, or both.
///
/// The run is read as a map from values to the blocks it ends in: following it from its
/// first block with every value at once, each test splits the values between its two
/// targets, until they reach a block that is not one more test of the same value. The
/// map is exact whatever order the tests come in and however they overlap, so ranges, `|`
/// patterns and unsigned compares need no special care. Blocks of the run that nothing
/// else reaches are emptied. Runs after every other pass, so no other pass sees `Switch`.
///
/// Where every block a table would jump to only writes constants and then ends the same
/// way (a `match` whose arms are all values), the table holds the values instead: see
/// `value_lookup`. Those tables are added to the program's read-only data.
/// `share`: arms that do the same are made one. Not in a `--debug` build, where a stack trace would
/// then name the line of another arm.
fn form_switches(prog: &mut IrProgram, share: bool) {
    let IrProgram { functions, globals, .. } = prog;
    for f in functions {
        form_switches_fn(f, globals, share);
    }
}

fn form_switches_fn(f: &mut IrFn, globals: &mut Vec<IrGlobal>, share: bool) {
    let tags = Tags::of(f);
    for b in &mut f.blocks {
        b.instrs.retain(|i| !matches!(i, Instr::Below { .. }));
    }
    if f.blocks.len() < SWITCH_MIN_TESTS {
        return;
    }
    let facts = SwitchFacts::of(f);
    let mut vt = ValueTables { use_site: &facts.use_site, globals };
    let mut tests: Vec<Option<ChainTest>> = f.blocks.iter().map(|bb| facts.test(bb, false)).collect();
    let mut absorbed = vec![false; f.blocks.len()];
    // The blocks each new dispatch added, in the order they were made.
    let mut added: Vec<(BlockId, std::ops::Range<BlockId>)> = Vec::new();
    for head in reverse_postorder(f) {
        if absorbed[head] {
            continue;
        }
        let Some(first) = facts.test(&f.blocks[head], true) else {
            continue;
        };
        let Some((mut segs, run)) = map_chain(&tests, head, &first) else {
            continue;
        };
        let below = tags.bound(f, &facts, first.x, head);
        if run.len() < if below.is_some() { FEW_TESTS } else { FEW_TESTS + 1 } {
            continue;
        }
        if share {
            let own = |v: VReg, b: BlockId| matches!(facts.use_site.get(v), Some(UseSite::Unused)) || facts.use_site.get(v) == Some(&UseSite::One(b));
            let same = crate::alike::same_as(f, segs.iter().map(|s| s.2), &own);
            for s in &mut segs {
                s.2 = same.get(&s.2).copied().unwrap_or(s.2);
            }
            segs.dedup_by(|next, last| {
                let one = next.2 == last.2;
                if one {
                    last.1 = next.1;
                }
                one
            });
        }
        if let Some(n) = below {
            segs.retain_mut(|s| {
                (s.0, s.1) = (s.0.max(0), s.1.min(n - 1));
                s.0 <= s.1
            });
        }
        let before = f.blocks.len();
        let one_way = matches!(segs[..], [_]).then(|| (Vec::new(), Terminator::Jump(segs[0].2)));
        let made = one_way.or_else(|| bit_test(f, &facts.use_site, first.x, &segs, below)).or_else(|| whole_table(f, &mut vt, first.x, &segs, below.filter(|_| run.len() > FEW_TESTS)?));
        let made = match made {
            Some(made) => made,
            None if run.len() < SWITCH_MIN_TESTS => continue,
            None if let Some(segs) = two_ways(f, &segs) => {
                let read = below.and_then(|n| whole_table(f, &mut vt, first.x, &segs, n));
                read.unwrap_or_else(|| build_dispatch(f, &mut vt, first.x, &segs))
            }
            None => build_dispatch(f, &mut vt, first.x, &segs),
        };
        for &b in &run {
            absorbed[b] = true;
        }
        // The head's compare goes when its ending was its only reader.
        if facts.use_site[first_cond(&f.blocks[head])] == UseSite::One(head) {
            let at = f.blocks[head].instrs.iter().rposition(|i| !i.is_mark()).expect("the test");
            f.blocks[head].instrs.remove(at);
        }
        let (instrs, term) = made;
        added.push((head, before..f.blocks.len()));
        f.blocks[head].instrs.extend(instrs);
        f.blocks[head].term = term;
        // Its ending is no longer the test it was; a later run must not follow it.
        tests[head] = None;
    }
    if added.is_empty() {
        return;
    }
    empty_unreachable_blocks(f);
    // Lay each dispatch's blocks out right after its head, each before the blocks it
    // passes to (they were made the other way round), so that none of its jumps goes
    // backwards: codegen reads a backward jump as a loop. Then number them as they lie: what
    // comes after finds a block by its number as often as by its place.
    let mut after: HashMap<BlockId, std::ops::Range<BlockId>> = added.into_iter().collect();
    let original = f.blocks.len() - after.values().map(|r| r.len()).sum::<usize>();
    let mut by_id: Vec<Option<BasicBlock>> = std::mem::take(&mut f.blocks).into_iter().map(Some).collect();
    for id in 0..original {
        f.blocks.push(by_id[id].take().expect("each block is laid out once"));
        if let Some(range) = after.remove(&id) {
            f.blocks.extend(range.rev().map(|b| by_id[b].take().expect("each block is laid out once")));
        }
    }
    let mut place = vec![0; f.blocks.len()];
    for (at, b) in f.blocks.iter().enumerate() {
        place[b.id] = at;
    }
    for (at, b) in f.blocks.iter_mut().enumerate() {
        b.id = at;
        match &mut b.term {
            Terminator::Jump(t) => *t = place[*t],
            Terminator::Branch { then_bb, else_bb, .. } => (*then_bb, *else_bb) = (place[*then_bb], place[*else_bb]),
            Terminator::Switch { targets, default, .. } => targets.iter_mut().chain([default]).for_each(|t| *t = place[*t]),
            Terminator::Ret(_) | Terminator::TailCall { .. } | Terminator::None => {}
        }
    }
}

fn first_cond(bb: &BasicBlock) -> VReg {
    match bb.term {
        Terminator::Branch { cond, .. } => cond,
        _ => unreachable!("a chain starts at a branch"),
    }
}

/// Follow the tests of `first.x` from block `head`. Returns the map from values to the
/// blocks they end in, as sorted ranges covering every `i64` with neighbours merged, and
/// the blocks whose tests were followed.
///
/// Two tests where the first passes to the second and both fail to the same place are one
/// test of both sets (`a..=b` is `x >= a` then `x <= b`); two where the first fails to
/// the second and both pass to the same place are one test of either set (`1 | 2`). What
/// is left is a list read in order, the first test that holds deciding, so painting the
/// tests' sets onto the map from last to first gives the map. A test met again, or one
/// that fits neither shape, is where its values go, like any other block: that is what it
/// does, so the map stays exact, and its blocks stay in place.
fn map_chain(
    tests: &[Option<ChainTest>],
    head: BlockId,
    first: &ChainTest,
) -> Option<(Vec<Segment>, Vec<BlockId>)> {
    struct Walk<'a> {
        tests: &'a [Option<ChainTest>],
        x: VReg,
        run: Vec<BlockId>,
        in_run: HashSet<BlockId>,
    }
    impl<'a> Walk<'a> {
        /// The test at `b`, when it is one more test of `x` not yet in the run.
        fn fresh(&self, b: BlockId) -> Option<&'a ChainTest> {
            let tests: &'a [Option<ChainTest>] = self.tests;
            tests.get(b)?.as_ref().filter(|t| t.x == self.x && !self.in_run.contains(&b))
        }
        /// Take the test `t` at `b` into the run, with the tests it passes to that fail
        /// where it does: their sets, where they pass to, and where they fail to.
        fn node(&mut self, b: BlockId, t: &ChainTest) -> (ValueSet, BlockId, BlockId) {
            if self.in_run.insert(b) {
                self.run.push(b);
            }
            let mut set = t.set.clone();
            let mut then_bb = t.then_bb;
            while let Some(u) = self.fresh(then_bb).filter(|u| u.else_bb == t.else_bb) {
                set = set_intersect(&set, &u.set);
                let next = u.then_bb;
                self.in_run.insert(then_bb);
                self.run.push(then_bb);
                then_bb = next;
            }
            (set, then_bb, t.else_bb)
        }
    }

    let mut walk = Walk { tests, x: first.x, run: Vec::new(), in_run: HashSet::default() };
    let mut list: Vec<(ValueSet, BlockId)> = Vec::new();
    let (mut set, mut then_bb, mut else_bb) = walk.node(head, first);
    loop {
        let next = walk.fresh(else_bb).map(|t| (else_bb, t));
        let Some((b, t)) = next else {
            list.push((set, then_bb));
            break;
        };
        let (n_set, n_then, n_else) = walk.node(b, t);
        if n_then == then_bb {
            set = set_union(&set, &n_set);
        } else {
            list.push((std::mem::replace(&mut set, n_set), then_bb));
            then_bb = n_then;
        }
        else_bb = n_else;
    }

    // Paint from the last test to the first over the block the last one fails to.
    let mut canvas: BTreeMap<i64, (i64, BlockId)> = BTreeMap::from([(i64::MIN, (i64::MAX, else_bb))]);
    for (set, target) in list.iter().rev() {
        for &(lo, hi) in set {
            paint(&mut canvas, lo, hi, *target);
        }
    }
    let mut segs: Vec<Segment> = Vec::with_capacity(canvas.len());
    for (lo, (hi, t)) in canvas {
        match segs.last_mut() {
            Some(last) if last.2 == t => last.1 = hi,
            _ => segs.push((lo, hi, t)),
        }
    }
    let covers = segs.first().is_some_and(|s| s.0 == i64::MIN)
        && segs.last().is_some_and(|s| s.1 == i64::MAX)
        && segs.windows(2).all(|w| w[0].1.checked_add(1) == Some(w[1].0));
    debug_assert!(covers, "a compare chain's values must cover every i64 once");
    covers.then_some((segs, walk.run))
}

fn set_union(a: &[(i64, i64)], b: &[(i64, i64)]) -> ValueSet {
    let mut all: Vec<(i64, i64)> = a.iter().chain(b).copied().collect();
    all.sort_unstable();
    let mut out: ValueSet = Vec::with_capacity(all.len());
    for (lo, hi) in all {
        match out.last_mut() {
            Some(last) if last.1.checked_add(1).is_none_or(|n| n >= lo) => last.1 = last.1.max(hi),
            _ => out.push((lo, hi)),
        }
    }
    out
}

/// Send the values `lo..=hi` to `target` in a map of disjoint ranges keyed by their start.
fn paint(canvas: &mut BTreeMap<i64, (i64, BlockId)>, lo: i64, hi: i64, target: BlockId) {
    if let Some((&s, &(e, t))) = canvas.range(..=lo).next_back()
        && s < lo
        && e >= lo
    {
        canvas.insert(s, (lo - 1, t));
        canvas.insert(lo, (e, t));
    }
    if let Some((&s, &(e, t))) = canvas.range(..=hi).next_back()
        && e > hi
    {
        canvas.insert(s, (hi, t));
        canvas.insert(hi + 1, (e, t));
    }
    let inside: Vec<i64> = canvas.range(lo..=hi).map(|(&k, _)| k).collect();
    for k in inside {
        canvas.remove(&k);
    }
    canvas.insert(lo, (hi, target));
}

/// How many tests of one value are worth one test of a bit, where the value is known to be small; one
/// more where it is not, or for a table read with no test before it.
const FEW_TESTS: usize = 2;
/// The bits one test can ask of.
const WORD: i64 = 64;

/// Which values are tags, and so below some number, from where in the function on.
struct Tags {
    /// The block it is said in, the value, the number, and whether that block does not write it after.
    said: Vec<(BlockId, VReg, i64, bool)>,
    doms: Option<DomTree>,
}

impl Tags {
    /// What `f` says of its tags (`Instr::Below`).
    fn of(f: &IrFn) -> Tags {
        let mut said = Vec::new();
        for b in &f.blocks {
            for (at, i) in b.instrs.iter().enumerate() {
                if let Instr::Below { val, n } = *i {
                    said.push((b.id, val, n, !b.instrs[at..].iter().any(|i| instr_def_any(i) == Some(val))));
                }
            }
        }
        let doms = (!said.is_empty()).then(|| reachable_preds_and_doms(f).1);
        Tags { said, doms }
    }

    /// What `x` is known to be below at the end of block `head`, and not negative.
    fn bound(&self, f: &IrFn, facts: &SwitchFacts, x: VReg, head: BlockId) -> Option<i64> {
        let holds = |&&(b, val, _, stays): &&(BlockId, VReg, i64, bool)| {
            val == x && (b == head && stays || facts.written_once[x] && self.doms.as_ref().is_some_and(|d| d.dominates(b, head)))
        };
        debug_assert!(head < f.blocks.len());
        self.said.iter().filter(holds).map(|s| s.2).chain(facts.single_byte.contains(&x).then_some(256)).min()
    }
}

/// The blocks of `f` that `form_switches` leaves nothing of, and how many runs of tests they are:
/// tests whose every end writes constants, which become a table read or a test of a bit.
pub(crate) fn blocks_of_tables(f: &IrFn) -> (HashSet<BlockId>, usize) {
    let (mut gone, mut runs) = (HashSet::default(), 0);
    if f.blocks.len() < SWITCH_MIN_TESTS {
        return (gone, runs);
    }
    let facts = SwitchFacts::of(f);
    let tags = Tags::of(f);
    let tests: Vec<Option<ChainTest>> = f.blocks.iter().map(|bb| facts.test(bb, false)).collect();
    for head in reverse_postorder(f) {
        if gone.contains(&head) {
            continue;
        }
        let Some(first) = facts.test(&f.blocks[head], true) else { continue };
        let Some((segs, run)) = map_chain(&tests, head, &first) else { continue };
        if run.len() < if tags.bound(f, &facts, first.x, head).is_some() { FEW_TESTS + 1 } else { SWITCH_MIN_TESTS } {
            continue;
        }
        let mut ends = segs.iter().map(|s| constant_block(&f.blocks[s.2], &facts.use_site));
        let Some(Some(one)) = ends.next() else { continue };
        if ends.all(|e| e.is_some_and(|e| e.ending == one.ending && e.outs.iter().map(|o| o.0).eq(one.outs.iter().map(|o| o.0)))) {
            runs += 1;
            gone.extend(run.into_iter().filter(|&b| b != head).chain(segs.iter().map(|s| s.2)));
        }
    }
    (gone, runs)
}

/// `answer`, 0 or 1, given as the blocks tested for gave it: written `to`, or given back.
fn answered(code: &mut Vec<Instr>, answer: VReg, to: Option<VReg>, ending: Ending) -> Terminator {
    if let Some(dst) = to {
        code.push(Instr::Copy { dst, src: answer });
    }
    match ending {
        Ending::Jump(t) => Terminator::Jump(t),
        Ending::Ret(r) => Terminator::Ret(r),
        Ending::RetConst(ty) => Terminator::Ret(Some((answer, ty))),
        Ending::GiveConst(types) => {
            code.push(Instr::Give { vals: vec![(answer, types[0])] });
            Terminator::Ret(None)
        }
        Ending::Give(vals) => {
            code.push(Instr::Give { vals });
            Terminator::Ret(None)
        }
    }
}

/// `x` tested once for all of `segs`, where they go to two places: whether its bit is set in a word
/// that has one for each value going to the one. `below` is what `x` is known to be below.
fn bit_test(f: &mut IrFn, use_site: &[UseSite], x: VReg, segs: &[Segment], below: Option<i64>) -> Option<(Vec<Instr>, Terminator)> {
    let out = segs.first()?.2;
    let within = segs.iter().map(|s| s.2).find(|&t| t != out)?;
    if segs.iter().any(|s| s.2 != out && s.2 != within) {
        return None;
    }
    let of_out = constant_block(&f.blocks[out], use_site);
    let of_within = constant_block(&f.blocks[within], use_site);
    // What the two places write, where it is a `bool` or a number that is 0 or 1 and nothing else.
    let value = match (&of_out, &of_within) {
        (Some(p), Some(q)) if p.ending == q.ending => match (&p.outs[..], &q.outs[..], &p.ret[..], &q.ret[..]) {
            (&[(r, Konst::Int(a))], &[(s, Konst::Int(b))], [], []) if r == s => Some((Some(r), a, b, p.ending.clone())),
            (&[], &[], &[Konst::Int(a)], &[Konst::Int(b)]) => Some((None, a, b, p.ending.clone())),
            _ => None,
        },
        _ => None,
    }
    .filter(|&(_, a, b, _)| (a, b) == (0, 1) || (a, b) == (1, 0));
    // A table of the constants answers at once, where nothing has to be asked first.
    if value.is_none() && of_out.is_some() && of_within.is_some() {
        return None;
    }
    // One unbroken run of values between two that go elsewhere is one comparison, counted from its
    // first.
    if let [_, (lo, hi, _), last] = *segs
        && last.2 == out
    {
        let (from, most) = (new_i64_vreg(f), new_i64_vreg(f));
        let (index, held) = (new_i64_vreg(f), new_i64_vreg(f));
        let turned = value.as_ref().is_some_and(|v| v.1 == 1);
        let mut code = vec![
            Instr::ConstInt { dst: from, val: lo },
            Instr::BinOp { dst: index, op: BinaryOp::Sub, lhs: x, rhs: from, ty: IrTy::I64, signed: false },
            Instr::ConstInt { dst: most, val: hi.wrapping_sub(lo) },
            Instr::BinOp { dst: held, op: if turned { BinaryOp::Gt } else { BinaryOp::Le }, lhs: index, rhs: most, ty: IrTy::I64, signed: false },
        ];
        let term = match value {
            None => Terminator::Branch { cond: held, then_bb: within, else_bb: out },
            Some((to, _, _, ending)) => answered(&mut code, held, to, ending),
        };
        return Some((code, term));
    }
    // The first value the word has a bit for, and whether `x` may be one it has none for.
    let (lo, asked) = if below.is_some_and(|n| n <= WORD) {
        (0, false)
    } else {
        let inner = &segs[1..];
        let inner = if segs.last()?.2 == out { &inner[..inner.len() - 1] } else { return None };
        let (lo, hi) = (inner.first()?.0, inner.last()?.1);
        if hi as i128 - lo as i128 >= WORD as i128 {
            return None;
        }
        (if lo >= 0 && hi < WORD { 0 } else { lo }, true)
    };
    let mut word = 0u64;
    for s in segs.iter().filter(|s| s.2 == within) {
        (s.0..=s.1).for_each(|v| word |= 1 << (v - lo));
    }
    let mut code = Vec::new();
    let mut number = |f: &mut IrFn, val: i64| {
        let c = new_i64_vreg(f);
        code.push(Instr::ConstInt { dst: c, val });
        c
    };
    let zero_is_one = value.as_ref().is_some_and(|v| v.1 == 1);
    if zero_is_one && !asked {
        word = !word;
    }
    let (from, bits, one) = (number(f, lo), number(f, word as i64), number(f, 1));
    let index = if lo == 0 {
        x
    } else {
        let d = new_i64_vreg(f);
        code.push(Instr::BinOp { dst: d, op: BinaryOp::Sub, lhs: x, rhs: from, ty: IrTy::I64, signed: false });
        d
    };
    let ask = |f: &mut IrFn, op, lhs, rhs| {
        let dst = new_i64_vreg(f);
        (dst, Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed: false })
    };
    let (moved, shift) = ask(f, BinaryOp::Shr, bits, index);
    let (set, and) = ask(f, BinaryOp::BitAnd, moved, one);
    if lo == 0 {
        code.remove(0);
    }
    let few = asked.then(|| {
        let many = new_i64_vreg(f);
        let (few, less) = ask(f, BinaryOp::Lt, index, many);
        (few, [Instr::ConstInt { dst: many, val: WORD }, less])
    });
    let Some((to, _, _, ending)) = value else {
        let test = Terminator::Branch { cond: set, then_bb: within, else_bb: out };
        let Some((few, less)) = few else {
            code.extend([shift, and]);
            return Some((code, test));
        };
        let word = code.iter().position(|i| matches!(i, Instr::ConstInt { dst, .. } if *dst == bits))?;
        let mut then = vec![code.remove(word)];
        let one = code.iter().position(|i| matches!(i, Instr::ConstInt { dst, .. } if *dst == one))?;
        then.extend([code.remove(one), shift, and]);
        code.extend(less);
        let id = f.blocks.len();
        f.blocks.push(BasicBlock { id, instrs: then, term: test });
        return Some((code, Terminator::Branch { cond: few, then_bb: id, else_bb: out }));
    };
    code.extend([shift, and]);
    let mut answer = set;
    if let Some((few, less)) = few {
        code.extend(less);
        let (both, and) = ask(f, BinaryOp::BitAnd, answer, few);
        code.push(and);
        answer = both;
        if zero_is_one {
            let (other, xor) = ask(f, BinaryOp::BitXor, answer, one);
            code.push(xor);
            answer = other;
        }
    }
    let term = answered(&mut code, answer, to, ending);
    Some((code, term))
}

/// `segs`, where they go to two places and are for one table, sent to write which of the two it is: a
/// byte for each value and one branch are less than an address for each and a jump there.
fn two_ways(f: &mut IrFn, segs: &[Segment]) -> Option<Vec<Segment>> {
    let (one, other) = (segs[0].2, segs.iter().map(|s| s.2).find(|&t| t != segs[0].2)?);
    if segs.iter().any(|s| s.2 != one && s.2 != other) || choose_table(segs).is_none() {
        return None;
    }
    let which = new_i64_vreg(f);
    let goes = f.blocks.len();
    f.blocks.push(BasicBlock { id: goes, instrs: Vec::new(), term: Terminator::Branch { cond: which, then_bb: other, else_bb: one } });
    for val in [0, 1] {
        f.blocks.push(BasicBlock { id: goes + 1 + val as usize, instrs: vec![Instr::ConstInt { dst: which, val }], term: Terminator::Jump(goes) });
    }
    Some(segs.iter().map(|&(lo, hi, t)| (lo, hi, goes + 1 + usize::from(t == other))).collect())
}

/// A table of what every value of `x` gives, all below `n`: read with nothing asked of `x` first. Not
/// one much larger than the values that differ need.
fn whole_table(f: &mut IrFn, vt: &mut ValueTables, x: VReg, segs: &[Segment], n: i64) -> Option<(Vec<Instr>, Terminator)> {
    let inner = segs.last()?.0 - segs.first()?.1;
    if n > WORD && n > 4 * inner {
        return None;
    }
    let targets: Vec<BlockId> = segs.iter().flat_map(|s| std::iter::repeat_n(s.2, (s.1 - s.0 + 1) as usize)).collect();
    value_lookup(f, vt, x, 0, &targets, None)
}

/// Code for block-ending dispatch on `x`, whose value lies in the ranges `segs` cover:
/// instructions to add to the block, and its new ending. Blocks it needs are added to `f`.
fn build_dispatch(f: &mut IrFn, vt: &mut ValueTables, x: VReg, segs: &[Segment]) -> (Vec<Instr>, Terminator) {
    if segs.len() == 1 {
        return (Vec::new(), Terminator::Jump(segs[0].2));
    }
    if let Some((i, j, default)) = choose_table(segs) {
        let lo = segs[i].0;
        let mut targets = Vec::new();
        for &(a, b, t) in &segs[i..=j] {
            let count = (b as i128 - a as i128 + 1) as usize;
            targets.extend(std::iter::repeat_n(t, count));
        }
        if let Some(lookup) = value_lookup(f, vt, x, lo, &targets, Some(default)) {
            return lookup;
        }
        if targets.len() <= SWITCH_MOST_SPREAD * (j - i + 1) {
            return (Vec::new(), Terminator::Switch { val: x, lo, targets, default });
        }
    }
    // Split off what lies below or above the densest cluster, so that it gets a table of
    // its own; with no cluster worth a table, halve.
    let cut = match densest_cluster(segs) {
        Some((i, _)) if i > 0 => i,
        Some((_, j)) if j + 1 < segs.len() => j + 1,
        _ => segs.len() / 2,
    };
    let below = dispatch_block(f, vt, x, &segs[..cut]);
    let above = dispatch_block(f, vt, x, &segs[cut..]);
    let c = new_i64_vreg(f);
    let lt = new_i64_vreg(f);
    let instrs = vec![
        Instr::ConstInt { dst: c, val: segs[cut].0 },
        Instr::BinOp { dst: lt, op: BinaryOp::Lt, lhs: x, rhs: c, ty: IrTy::I64, signed: true },
    ];
    (instrs, Terminator::Branch { cond: lt, then_bb: below, else_bb: above })
}

/// The most values a table of jumps has for each of its ranges. Fewer ranges over more are told apart
/// by a test or two.
const SWITCH_MOST_SPREAD: usize = 32;

/// The run `segs[i..=j]` with the most ranges whose values fit one jump table, if it has
/// enough ranges to be worth one.
fn densest_cluster(segs: &[Segment]) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    let mut i = 0;
    for j in 0..segs.len() {
        while i < j && segs[j].1 as i128 - segs[i].0 as i128 + 1 > 1024 {
            i += 1;
        }
        if i < j && best.is_none_or(|(bi, bj)| j - i > bj - bi) {
            best = Some((i, j));
        }
    }
    best.filter(|&(i, j)| j - i + 1 >= SWITCH_MIN_TESTS)
}

/// A block that dispatches on `x` over `segs`, or the only target when there is one.
fn dispatch_block(f: &mut IrFn, vt: &mut ValueTables, x: VReg, segs: &[Segment]) -> BlockId {
    if segs.len() == 1 {
        return segs[0].2;
    }
    let (instrs, term) = build_dispatch(f, vt, x, segs);
    let id = f.blocks.len();
    f.blocks.push(BasicBlock { id, instrs, term });
    id
}

fn new_i64_vreg(f: &mut IrFn) -> VReg {
    f.vreg_types.push(IrTy::I64);
    f.vreg_types.len() - 1
}

/// The ranges `segs[i..=j]` a jump table should cover, and where values outside it go:
/// the narrowest choice that leaves only one target outside and is dense enough.
fn choose_table(segs: &[Segment]) -> Option<(usize, usize, BlockId)> {
    let n = segs.len();
    let mut options = vec![(0, n - 1, segs[0].2), (0, n - 2, segs[n - 1].2), (1, n - 1, segs[0].2)];
    if n >= 3 && segs[0].2 == segs[n - 1].2 {
        options.push((1, n - 2, segs[0].2));
    }
    options
        .into_iter()
        .filter(|&(i, j, _)| i <= j)
        .map(|(i, j, d)| (segs[j].1 as i128 - segs[i].0 as i128 + 1, i, j, d))
        .filter(|&(width, i, j, _)| {
            let ranges = (j - i + 1) as i128;
            ranges >= SWITCH_MIN_TESTS as i128 && width <= SWITCH_MAX_TABLE && width <= 1024.max(16 * ranges)
        })
        .min_by_key(|o| o.0)
        .map(|(_, i, j, d)| (i, j, d))
}

/// The most values one lookup may write: each is one more table and one more load.
const VALUE_TABLE_MAX_OUTPUTS: usize = 4;
/// The most bytes the tables of one lookup may take, as much as the largest jump table.
const VALUE_TABLE_MAX_BYTES: usize = 4 << 16;
/// The most where every value has a place, to save asking whether one is in range.
const WHOLE_TABLE_MAX_BYTES: usize = 512;

/// What `value_lookup` needs beyond the function: where values are read, and the
/// program's module-level data, which its tables join.
struct ValueTables<'a> {
    use_site: &'a [UseSite],
    globals: &'a mut Vec<IrGlobal>,
}

/// A constant a block writes; a float as its `f64` bits.
#[derive(Clone, Copy, PartialEq)]
enum Konst {
    Int(i64),
    Float(u64),
}

/// How a block that only writes constants ends.
#[derive(Clone, PartialEq)]
enum Ending {
    Jump(BlockId),
    /// Returns nothing, or a value: one the block does not write, or one it writes that
    /// later code also reads (and so is one of its `outs`).
    Ret(Option<(VReg, IrTy)>),
    /// Returns a constant the block writes that nothing else reads (`ConstBlock::ret`):
    /// blocks returning different constants from different registers end alike.
    RetConst(IrTy),
    /// The same for a record given back in registers.
    GiveConst(Vec<IrTy>),
    /// Gives back values other blocks write and give back as well: they are among its `outs`.
    Give(Vec<(VReg, IrTy)>),
}

/// What a block that only writes constants does.
struct ConstBlock {
    /// The values it leaves for later code, by register, in register order.
    outs: Vec<(VReg, Konst)>,
    ending: Ending,
    /// The constants it returns, for `Ending::RetConst` and `Ending::GiveConst`.
    ret: Vec<Konst>,
}

/// When `bb` does nothing but write constants (directly, or by copying ones it wrote) and
/// then returns or jumps on, what it does. A value nothing outside `bb` reads is left out
/// of its `outs`: only `bb` sees it, and going around `bb` loses nothing.
fn constant_block(bb: &BasicBlock, use_site: &[UseSite]) -> Option<ConstBlock> {
    // A value made since `use_site` was taken counts as read elsewhere.
    let read_outside = |v: VReg| match use_site.get(v) {
        Some(UseSite::Unused) => false,
        Some(&UseSite::One(b)) => b != bb.id,
        _ => true,
    };
    let mut env: Vec<(VReg, Konst)> = Vec::new();
    let mut given = None;
    for ins in bb.instrs.iter().filter(|i| !i.is_mark()) {
        let (dst, k) = match *ins {
            // The last of its block.
            Instr::Give { ref vals } => {
                given = Some(vals);
                continue;
            }
            Instr::ConstInt { dst, val } => (dst, Konst::Int(val)),
            Instr::ConstFloat { dst, val } => (dst, Konst::Float(val.to_bits())),
            Instr::Copy { dst, src } => (dst, env.iter().find(|e| e.0 == src)?.1),
            _ => return None,
        };
        match env.iter_mut().find(|e| e.0 == dst) {
            Some(e) => e.1 = k,
            None => env.push((dst, k)),
        }
    }
    let mut ret = Vec::new();
    let ending = match bb.term {
        Terminator::Ret(None) if let Some(vals) = given => {
            let of: Vec<Konst> = vals.iter().map(|v| env.iter().find(|e| e.0 == v.0).map(|e| e.1)).collect::<Option<_>>()?;
            match vals.iter().filter(|v| read_outside(v.0)).count() {
                0 => {
                    ret = of;
                    Ending::GiveConst(vals.iter().map(|v| v.1).collect())
                }
                n if n == vals.len() => Ending::Give(vals.clone()),
                _ => return None,
            }
        }
        Terminator::Jump(t) => Ending::Jump(t),
        Terminator::Ret(Some((v, ty))) if !read_outside(v) && env.iter().any(|e| e.0 == v) => {
            ret.extend(env.iter().find(|e| e.0 == v).map(|e| e.1));
            Ending::RetConst(ty)
        }
        Terminator::Ret(r) => Ending::Ret(r),
        _ => return None,
    };
    env.retain(|&(v, _)| read_outside(v));
    env.sort_unstable_by_key(|e| e.0);
    Some(ConstBlock { outs: env, ending, ret })
}

/// How to store one value of each entry: its load, whether the load sign-extends, and its
/// width in bytes.
fn entry_layout(ty: IrTy, vals: &[Konst]) -> Option<(MemSize, bool, usize, Vec<u8>)> {
    let mut bytes = Vec::new();
    match ty {
        IrTy::Wide { .. } => None,
        IrTy::I64 => {
            let ints: Vec<i64> =
                vals.iter().map(|k| if let Konst::Int(v) = *k { Some(v) } else { None }).collect::<Option<_>>()?;
            let (lo, hi) = (*ints.iter().min()?, *ints.iter().max()?);
            let fits = |bits: u32, signed: bool| {
                if signed {
                    lo >= -(1i64 << (bits - 1)) && hi < 1i64 << (bits - 1)
                } else {
                    lo >= 0 && hi < 1i64 << bits
                }
            };
            let (size, signed, width) = [(MemSize::B1, 8), (MemSize::B2, 16), (MemSize::B4, 32)]
                .into_iter()
                .flat_map(|(size, bits)| [(size, bits, true), (size, bits, false)])
                .find(|&(_, bits, signed)| fits(bits, signed))
                .map(|(size, bits, signed)| (size, signed, bits as usize / 8))
                .unwrap_or((MemSize::B8, false, 8));
            for v in ints {
                bytes.extend_from_slice(&v.to_le_bytes()[..width]);
            }
            Some((size, signed, width, bytes))
        }
        IrTy::F64 | IrTy::F32 => {
            for k in vals {
                let Konst::Float(b) = *k else { return None };
                if ty == IrTy::F64 {
                    bytes.extend_from_slice(&b.to_le_bytes());
                } else {
                    // As `ConstFloat` writes an `f32`.
                    bytes.extend_from_slice(&(f64::from_bits(b) as f32).to_bits().to_le_bytes());
                }
            }
            let (size, width) = if ty == IrTy::F64 { (MemSize::F64, 8) } else { (MemSize::F32, 4) };
            Some((size, false, width, bytes))
        }
    }
}

/// A jump table on `x` (`targets[x - lo]`, else `default`) whose targets all only write
/// constants to the same values and then end the same way becomes a lookup: when
/// `x - lo`, taken as unsigned, is in range, a new block reads each value from a read-only
/// table indexed by it and ends as the targets did; otherwise control goes to `default`
/// as before. With no `default`, `x` is known to be in range and is not asked. No jump per entry, and no indirect jump to mispredict. Returns the
/// instructions to add to the dispatching block and its new ending.
fn value_lookup(
    f: &mut IrFn,
    vt: &mut ValueTables,
    x: VReg,
    lo: i64,
    targets: &[BlockId],
    default: Option<BlockId>,
) -> Option<(Vec<Instr>, Terminator)> {
    let mut blocks: HashMap<BlockId, ConstBlock> = HashMap::default();
    for &t in targets {
        if let crate::quick::hash_map::Entry::Vacant(e) = blocks.entry(t) {
            e.insert(constant_block(&f.blocks[t], vt.use_site)?);
        }
    }
    let first = &blocks[&targets[0]];
    let (ending, regs): (Ending, Vec<VReg>) = (first.ending.clone(), first.outs.iter().map(|e| e.0).collect());
    let alike = |b: &ConstBlock| b.ending == ending && b.outs.iter().map(|e| e.0).eq(regs.iter().copied());
    let columns = regs.len() + first.ret.len();
    if columns > VALUE_TABLE_MAX_OUTPUTS || !blocks.values().all(alike) {
        return None;
    }
    // One table per value written, and one for each value returned: (where it goes, layout). What is
    // the same in every row needs none.
    let mut tables = Vec::with_capacity(columns);
    let mut fixed = Vec::new();
    let mut column = |r: VReg, ty: IrTy, vals: Vec<Konst>| {
        if vals.iter().all(|&v| v == vals[0]) {
            fixed.push(match vals[0] {
                Konst::Int(val) => Instr::ConstInt { dst: r, val },
                Konst::Float(bits) => Instr::ConstFloat { dst: r, val: f64::from_bits(bits) },
            });
        } else {
            tables.push((r, entry_layout(ty, &vals)?));
        }
        Some(())
    };
    for (k, &r) in regs.iter().enumerate() {
        column(r, f.vreg_types[r], targets.iter().map(|t| blocks[t].outs[k].1).collect())?;
    }
    let types = match &ending {
        Ending::RetConst(ty) => vec![*ty],
        Ending::GiveConst(types) => types.clone(),
        _ => Vec::new(),
    };
    let mut returned = Vec::with_capacity(types.len());
    for (k, ty) in types.into_iter().enumerate() {
        let r = f.vreg_types.len() + k;
        column(r, ty, targets.iter().map(|t| blocks[t].ret[k]).collect())?;
        returned.push((r, ty));
    }
    let bytes = tables.iter().map(|(_, t)| t.3.len()).sum::<usize>();
    let most = if default.is_none() { WHOLE_TABLE_MAX_BYTES } else { VALUE_TABLE_MAX_BYTES };
    if bytes > most {
        return None;
    }
    f.vreg_types.extend(returned.iter().map(|r| r.1));
    let term = match ending {
        Ending::RetConst(_) => Terminator::Ret(Some(returned[0])),
        Ending::GiveConst(_) => Terminator::Ret(None),
        Ending::Give(vals) => {
            returned = vals;
            Terminator::Ret(None)
        }
        Ending::Jump(t) => Terminator::Jump(t),
        Ending::Ret(r) => Terminator::Ret(r),
    };
    let gives = matches!(term, Terminator::Ret(None)) && !returned.is_empty();

    // The index, `x - lo`, and the range check. The index has a register of its own when
    // `x` is one of the values written, so that writing it does not move later reads.
    let mut instrs = Vec::new();
    let index = if lo == 0 && !regs.contains(&x) {
        x
    } else if lo == 0 {
        let d = new_i64_vreg(f);
        instrs.push(Instr::Copy { dst: d, src: x });
        d
    } else {
        let d = new_i64_vreg(f);
        if i32::try_from(lo.wrapping_neg()).is_ok() {
            instrs.push(Instr::AddImm { dst: d, src: x, imm: lo.wrapping_neg() });
        } else {
            let c = new_i64_vreg(f);
            instrs.push(Instr::ConstInt { dst: c, val: lo });
            instrs.push(Instr::BinOp { dst: d, op: BinaryOp::Sub, lhs: x, rhs: c, ty: IrTy::I64, signed: false });
        }
        d
    };
    let len = new_i64_vreg(f);
    let in_range = new_i64_vreg(f);
    if default.is_some() {
        instrs.push(Instr::ConstInt { dst: len, val: targets.len() as i64 });
        instrs.push(Instr::BinOp { dst: in_range, op: BinaryOp::Lt, lhs: index, rhs: len, ty: IrTy::I64, signed: false });
    }

    // The lookup: per value, its table's address plus the scaled index, then the load
    // (in this order, which codegen folds into one indexed load).
    let mut body = Vec::new();
    for (r, (size, signed, width, bytes)) in tables {
        let global_id = vt.globals.len();
        vt.globals.push(IrGlobal {
            id: global_id,
            name: format!("__{}_values_{global_id}", f.name),
            size: bytes.len(),
            init_bytes: bytes,
            init_str: None,
            init_strs: Vec::new(),
            init_fns: Vec::new(),
            init_self: Vec::new(),
            read_only: true,
            align: 8,
            thread_local: false,
        });
        let base = new_i64_vreg(f);
        body.push(Instr::GlobalAddr { dst: base, global_id });
        let scaled = if width == 1 {
            index
        } else {
            let s = new_i64_vreg(f);
            body.push(Instr::ShlImm { dst: s, src: index, shift: width.trailing_zeros() as u8 });
            s
        };
        let addr = new_i64_vreg(f);
        body.push(Instr::BinOp { dst: addr, op: BinaryOp::Add, lhs: base, rhs: scaled, ty: IrTy::I64, signed: false });
        body.push(Instr::Load { dst: r, addr, size, signed });
    }
    body.extend(fixed);
    if gives {
        body.push(Instr::Give { vals: returned });
    }
    let Some(default) = default else {
        instrs.extend(body);
        return Some((instrs, term));
    };
    let id = f.blocks.len();
    f.blocks.push(BasicBlock { id, instrs: body, term });
    Some((instrs, Terminator::Branch { cond: in_range, then_bb: id, else_bb: default }))
}

/// The blocks control can reach, in reverse postorder.
pub(crate) fn reverse_postorder(f: &IrFn) -> Vec<BlockId> {
    let n = f.blocks.len();
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let mut stack: Vec<(BlockId, usize)> = vec![(0, 0)];
    seen[0] = true;
    while let Some(&mut (b, ref mut k)) = stack.last_mut() {
        let succs = ways_on(&f.blocks[b].term);
        if let Some(&s) = succs.get(*k) {
            *k += 1;
            if !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            order.push(b);
            stack.pop();
        }
    }
    order.reverse();
    order
}

/// Leave blocks nothing reaches any more empty, which codegen skips.
pub(crate) fn empty_unreachable_blocks(f: &mut IrFn) {
    let mut reached = vec![false; f.blocks.len()];
    for b in reverse_postorder(f) {
        reached[b] = true;
    }
    for (bb, r) in f.blocks.iter_mut().zip(reached) {
        if !r {
            bb.instrs.clear();
            bb.term = Terminator::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks 1..=4 each write `x` (v0) and v1 and go to block 5, which reads both.
    fn writes_its_own_scrutinee() -> IrFn {
        let mut blocks = vec![BasicBlock { id: 0, instrs: Vec::new(), term: Terminator::None }];
        for k in 0..4 {
            blocks.push(BasicBlock {
                id: k + 1,
                instrs: vec![
                    Instr::ConstInt { dst: 0, val: 50 + k as i64 },
                    Instr::ConstInt { dst: 1, val: 60 + k as i64 },
                ],
                term: Terminator::Jump(5),
            });
        }
        blocks.push(BasicBlock {
            id: 5,
            instrs: vec![Instr::BinOp { dst: 2, op: BinaryOp::Add, lhs: 0, rhs: 1, ty: IrTy::I64, signed: true }],
            term: Terminator::Ret(Some((2, IrTy::I64))),
        });
        IrFn {
pure_fn: false,
            ends: false, instead: None,
            id: 0,
            name: "f".into(),
            params: vec![(0, IrTy::I64)],
            ret_ty: Some(IrTy::I64),
            has_sret: false,
            gives: None,
            outside: false,
            slots: Vec::new(),
            scopes: Vec::new(),
            blocks,
            vreg_types: vec![IrTy::I64; 3],
        }
    }

    /// Tests of `x` for 0, 100, 200 and so on, each going to a block that calls a function: told apart
    /// by halves, whose blocks are laid out after the first test and before the arms.
    #[test]
    fn blocks_are_numbered_as_they_lie_once_dispatches_are_formed() {
        let mut f = writes_its_own_scrutinee();
        f.blocks.clear();
        let (tests, end) = (6, 12);
        for k in 0..tests {
            let (c, eq) = (new_i64_vreg(&mut f), new_i64_vreg(&mut f));
            let instrs = vec![
                Instr::ConstInt { dst: c, val: 1_000_000 * k as i64 },
                Instr::BinOp { dst: eq, op: BinaryOp::Eq, lhs: 0, rhs: c, ty: IrTy::I64, signed: true },
            ];
            let else_bb = if k + 1 < tests { k + 1 } else { end };
            f.blocks.push(BasicBlock { id: k, instrs, term: Terminator::Branch { cond: eq, then_bb: tests + k, else_bb } });
        }
        for id in tests..=end {
            let dst = new_i64_vreg(&mut f);
            let instrs = vec![Instr::Call { dst: Some(dst), fn_id: id, args: Vec::new(), ret_ty: Some(IrTy::I64) }];
            f.blocks.push(BasicBlock { id, instrs, term: Terminator::Ret(Some((dst, IrTy::I64))) });
        }
        form_switches_fn(&mut f, &mut Vec::new(), true);
        assert!(f.blocks.len() > end + 1, "the halves have blocks");
        assert!(f.blocks.iter().enumerate().all(|(at, b)| b.id == at));
        // Each value still comes to the call it did.
        for k in 0..=tests as i64 {
            let (x, mut at) = (if k < tests as i64 { k * 1_000_000 } else { 5 }, 0);
            let called = loop {
                let b = &f.blocks[at];
                if let Some(Instr::Call { fn_id, .. }) = b.instrs.last() {
                    break *fn_id;
                }
                let mut held = HashMap::from_iter([(0, x)]);
                for i in &b.instrs {
                    match *i {
                        Instr::ConstInt { dst, val } => held.insert(dst, val),
                        Instr::BinOp { dst, op, lhs, rhs, signed, .. } => held.insert(dst, fold_int_binop(op, held[&lhs], held[&rhs], signed).unwrap()),
                        _ => panic!("{i:?}"),
                    };
                }
                at = match b.term {
                    Terminator::Branch { cond, then_bb, else_bb } => if held[&cond] != 0 { then_bb } else { else_bb },
                    Terminator::Jump(t) => t,
                    ref t => panic!("{t:?}"),
                };
            };
            assert_eq!(called, tests + k as usize);
        }
    }

    #[test]
    fn value_lookup_keeps_its_index_when_the_scrutinee_is_written() {
        let mut f = writes_its_own_scrutinee();
        let facts = SwitchFacts::of(&f);
        let mut globals = Vec::new();
        let mut vt = ValueTables { use_site: &facts.use_site, globals: &mut globals };
        let (instrs, term) = value_lookup(&mut f, &mut vt, 0, 0, &[1, 2, 3, 4], Some(5)).expect("a lookup");
        assert_eq!(globals.len(), 2, "one table per value written");
        let Terminator::Branch { then_bb, else_bb: 5, .. } = term else { panic!("{term:?}") };
        // The index is a copy of `x` made before any load, and no address reads `x`.
        let Some(Instr::Copy { dst: index, src: 0 }) = instrs.first() else { panic!("{instrs:?}") };
        let body = &f.blocks[then_bb].instrs;
        assert!(body.iter().all(|i| !matches!(i, Instr::BinOp { lhs: 0, .. } | Instr::BinOp { rhs: 0, .. })), "{body:?}");
        assert!(body.iter().any(|i| matches!(i, Instr::BinOp { rhs, .. } if rhs == index)), "{body:?}");
        let loads: Vec<VReg> =
            body.iter().filter_map(|i| if let Instr::Load { dst, .. } = i { Some(*dst) } else { None }).collect();
        assert_eq!(loads, [0, 1]);
        assert_eq!(globals[0].init_bytes, [50, 51, 52, 53]);
        assert_eq!(globals[1].init_bytes, [60, 61, 62, 63]);
        assert!(globals.iter().all(|g| g.read_only));
    }

    #[test]
    fn dominators_are_the_same_by_either_method() {
        // Graphs of every shape a small generator makes: chains, a fan of arms meeting in one
        // block (a `match`), loops, blocks nothing reaches. The Semi-NCA tree is the tree that
        // meeting predecessors gives.
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = |below: usize| -> usize {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        for round in 0..3000 {
            let n = 1 + next(if round % 10 == 0 { 120 } else { 14 });
            let mut succs: Vec<Few> = vec![Few::new(); n];
            match round % 4 {
                // Anything to anything.
                0 => {
                    for to in &mut succs {
                        for _ in 0..next(4) {
                            to.push(next(n));
                        }
                    }
                }
                // A chain of tests, each with an arm to the last block.
                1 => {
                    for (b, to) in succs.iter_mut().enumerate().take(n - 1) {
                        to.push(b + 1);
                        if next(2) == 0 {
                            to.push(n - 1);
                        }
                    }
                }
                // Forward edges with a few back.
                _ => {
                    for (b, out) in succs.iter_mut().enumerate() {
                        for _ in 0..1 + next(2) {
                            let to = b + 1 + next(3);
                            if to < n {
                                out.push(to);
                            }
                        }
                        if next(5) == 0 {
                            out.push(next(b + 1));
                        }
                    }
                }
            }
            // The predecessors that block 0 reaches, as the passes give them.
            let mut seen = vec![false; n];
            let mut stack = vec![0];
            seen[0] = true;
            while let Some(b) = stack.pop() {
                for &t in &succs[b] {
                    if !seen[t] {
                        seen[t] = true;
                        stack.push(t);
                    }
                }
            }
            let mut preds: Vec<Few> = vec![Few::new(); n];
            let mut reached: Vec<Few> = vec![Few::new(); n];
            for b in 0..n {
                if seen[b] {
                    for &t in &succs[b] {
                        preds[t].push(b);
                        reached[b].push(t);
                    }
                }
            }
            let quick = DomTree::immediate(n, &preds, &reached);
            let slow = DomTree::immediate_by_meeting(n, &preds, &reached);
            assert_eq!(quick, slow, "round {round}: {succs:?}");
            let tree = DomTree::build(n, &preds);
            for b in 1..n {
                assert_eq!(tree.reachable(b), seen[b]);
                if seen[b] {
                    assert!(tree.dominates(0, b) && tree.dominates(quick[b], b));
                }
            }
        }
    }
}
