//! One walk of the program, callees first. Each function is optimized, has the functions it calls
//! written into it where that pays, and is optimized again if any was; only then do its own callers
//! look at it. So a helper's helpers are already in it, however deep they go, and a function nothing
//! was written into is optimized once.
//!
//! What is written into a caller:
//!
//! - a whole function, where it costs little more than the call (`cost`, against `PER_CALL`), or where
//!   it is called from one place alone and then goes (`ONLY_CALL`);
//! - a function's first test, where it begins by asking about what it was given and returns at once on
//!   one answer (`head`): the caller asks, and calls only for the rest. `fib` is called for half its
//!   calls only to say `n < 2`, and each such call was a whole entry and exit.
//!
//! A caller grows no further than `most_growth`, however many calls it has. LLVM's inliner, which
//! weighs each call and has no such limit, is known for what that does.
//!
//! In a `--debug` build only what stood in a function before anything was written into it is written
//! into others, and no first tests: a line of inlined code keeps the one call it was written in at,
//! so a stack trace would lose those between.
//!
//! The same walk works out which functions are pure (`is_pure`), which is kept in `IrFn::pure_fn`.

use crate::quick::HashMap;

use crate::ast::BinaryOp;
use crate::ir::{BasicBlock, BlockId, Instr, IrFn, IrGlobal, IrProgram, IrTy, PosAt, StackSlot, Terminator, VReg};
use crate::opt::{Calls, code_len, fold_and_optimize, last_code, remap_def_and_slot, remap_uses, use_callers_copy};
use crate::types::{ExternId, FnId, GlobalId};

/// The most a function may cost and be written in at a call.
const PER_CALL: usize = 24;
/// What a call costs inside a function that is written in. More than its few instructions: such a
/// function is mostly the calls it makes, and gains nothing by making them from elsewhere. (Tried on
/// ten programs: 3 made them 8% larger than 12, and no faster.)
const A_CALL: usize = 12;
/// What an argument that is a constant takes off the cost: what is done with it is done now.
const CONSTANT_ARGUMENT: usize = 2;
/// The most where the call is the only one there is.
const ONLY_CALL: usize = 60;
/// The most blocks a function may have and be written in, but for those of tests that become a table;
/// and with them.
const MOST_BLOCKS: usize = 12;
const MOST_TESTED: usize = 80;
/// What a table costs, or a test of a bit.
const TABLE: usize = 4;
/// The most its code may cost that only runs to stop the program.
const COLD: usize = 40;

/// The most bytes it may keep in its frame: in a caller's they are taken whether it runs or not.
const FRAME: usize = 1024;

/// How large a function may become, from how large it was.
fn most_growth(own: usize) -> usize {
    (own * 4).clamp(400, own + 4000)
}

/// What the walk knows of a function it has finished.
struct Finished {
    cost: Cost,
    head: Option<IrFn>,
    /// What is written in, where that is not the function as it stands.
    body: Option<IrFn>,
}

#[derive(Clone, Copy, PartialEq)]
enum Cost {
    Never,
    At(usize),
}

pub(crate) fn walk(prog: &mut IrProgram) {
    let exit_process = prog.externs.iter().find(|e| e.name == "ExitProcess").map(|e| e.id);
    let stops = Stops { exit_process, trace_stop: prog.trace_stop };
    let debug = prog.trace_stop.is_some();
    crate::layout::end_at_stops(prog, &stops);
    // A function the processor has instructions for is those, wherever it is called and as a value.
    for f in &mut prog.functions {
        f.put_instead();
    }
    let graph = Graph::of(prog);
    let read_only: HashMap<GlobalId, &IrGlobal> = prog.globals.iter().filter(|g| g.read_only).map(|g| (g.id, g)).collect();
    let mut functions: Vec<Option<IrFn>> = std::mem::take(&mut prog.functions).into_iter().map(Some).collect();
    let mut finished: Vec<Option<Finished>> = functions.iter().map(|_| None).collect();
    let mut through: Vec<Through> = vec![None; functions.len()];
    let one = |id: FnId, mut f: IrFn, functions: &[Option<IrFn>], finished: &[Option<Finished>], through: &[Through]| {
        use_callers_copy(&mut f);
        let calls = |id: FnId| functions[id].as_ref().map_or(Calls::Acts, Calls::of);
        // Small calls first: a loop is worked in rows, or written out turn by turn, as it is with them in it.
        let small_calls = |f: &IrFn| f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::Call { fn_id, .. } if finished[*fn_id].as_ref().is_some_and(|d| matches!(d.cost, Cost::At(_)))));
        let whole_loops = !debug && small_calls(&f);
        fold_and_optimize(&mut f, &read_only, whole_loops, &calls);
        // Writing one function in can make another known: an interface's method, where the value was
        // made in the one and used in the other.
        let own = weight(&f);
        // A function that calls itself asks its own first test too. Once: the call left for the rest
        // would otherwise be given it again.
        let mut own_head = if graph.calls_itself[id] && !debug { head(&f, &graph) } else { None };
        let body = debug.then(|| {
            let mut body = f.clone();
            compact(&mut body);
            body
        });
        for round in 0..if debug { 1 } else { 3 } {
            let inside = Inside { functions, finished, graph: &graph, heads: round == 0 && !debug, own_head: own_head.take() };
            let known = crate::known::work_out_calls(&mut f, functions, &read_only);
            let written = write_in_calls(&mut f, &inside, most_growth(own));
            if !written && !known && (round > 0 || !whole_loops) {
                break;
            }
            fold_and_optimize(&mut f, &read_only, false, &calls);
        }
        // A pure call whose answer nothing reads does nothing, if it is sure to end.
        for b in &mut f.blocks {
            b.instrs.retain(|i| !matches!(i, Instr::Call { dst: None, fn_id, .. } if functions[*fn_id].as_ref().is_some_and(|g| Calls::of(g) == Calls::AnswersSurely)));
        }
        compact(&mut f);
        let touched = touches(&f, through, &read_only);
        f.pure_fn = is_pure(&f, &touched);
        f.ends = !goes_round(&f)
            && f.blocks.iter().flat_map(|b| &b.instrs).all(|i| !matches!(i, Instr::Call { fn_id, .. } if !functions[*fn_id].as_ref().is_some_and(|g| g.ends)));
        let done = Finished { cost: cost(body.as_ref().unwrap_or(&f), &stops), head: if debug { None } else { head(&f, &graph) }, body };
        (id, f, touched, done)
    };
    for level in graph.levels() {
        // What one function sees of another does not depend on which thread is first: those of a level
        // are all out of `functions` while they are worked on. A ring's look at each other as each is
        // finished, so they go one after another.
        let (alone, rings): (Vec<Vec<FnId>>, Vec<Vec<FnId>>) = level.into_iter().partition(|ring| ring.len() == 1);
        let alone = alone.iter().map(|ring| (ring[0], functions[ring[0]].take().expect("each function is walked once"))).collect();
        for (id, f, touched, done) in crate::share::each(alone, |(_, f)| weight(f), |(id, f)| one(id, f, &functions, &finished, &through)) {
            (functions[id], through[id], finished[id]) = (Some(f), touched, Some(done));
        }
        for id in rings.into_iter().flatten() {
            let f = functions[id].take().expect("each function is walked once");
            let (_, f, touched, done) = one(id, f, &functions, &finished, &through);
            (functions[id], through[id], finished[id]) = (Some(f), touched, Some(done));
        }
    }
    prog.functions = functions.into_iter().map(|f| f.expect("each function is put back")).collect();
}

/// How a program ends from inside a function.
pub(crate) struct Stops {
    exit_process: Option<ExternId>,
    /// A `--debug` program stops through `std.trace.stop`.
    trace_stop: Option<FnId>,
}

impl Stops {
    /// Whether an instruction is the last thing the program does.
    pub(crate) fn is_one(&self, ins: &Instr) -> bool {
        match ins {
            Instr::CallExtern { extern_id, .. } => Some(*extern_id) == self.exit_process,
            Instr::Call { fn_id, .. } => Some(*fn_id) == self.trace_stop,
            _ => false,
        }
    }

    /// Whether a block ends by stopping the program (`panic`, `unreachable`, a failed check). It
    /// runs once at the most.
    fn at(&self, b: &BasicBlock) -> bool {
        matches!(b.term, Terminator::None) && !b.instrs.is_empty() || last_code(&b.instrs).is_some_and(|i| self.is_one(i))
    }
}

/// Who calls whom.
struct Graph {
    /// What each function calls, or takes the address of.
    leads_to: Vec<Vec<FnId>>,
    /// Every function, each after those it calls but for those that call it back.
    order: Vec<FnId>,
    /// The ring of calls each function is in: two functions that call each other, however far round,
    /// have one number.
    ring: Vec<usize>,
    calls_itself: Vec<bool>,
    /// How many calls there are of each function, and whether it is reached in some other way (its
    /// address taken, exported, the program's entry).
    calls: Vec<usize>,
    reached_otherwise: Vec<bool>,
}

impl Graph {
    /// The rings of functions that lead to each other (a function alone being one), in levels: each
    /// ring leads only to those of the levels before its own, so that the rings of a level do not
    /// depend on each other. In a ring they keep the walk's order.
    fn levels(&self) -> Vec<Vec<Vec<FnId>>> {
        let ring = rings(&self.leads_to);
        let n = ring.iter().max().map_or(0, |m| m + 1);
        let mut members = vec![Vec::new(); n];
        for &id in &self.order {
            members[ring[id]].push(id);
        }
        // Tarjan numbers a ring after all it leads to.
        let mut level = vec![0usize; n];
        let mut out: Vec<Vec<Vec<FnId>>> = Vec::new();
        for r in 0..n {
            level[r] = members[r].iter().flat_map(|&f| &self.leads_to[f]).filter(|&&g| ring[g] != r).map(|&g| level[ring[g]] + 1).max().unwrap_or(0);
            if out.len() <= level[r] {
                out.resize(level[r] + 1, Vec::new());
            }
            out[level[r]].push(members[r].clone());
        }
        out
    }

    fn of(prog: &IrProgram) -> Graph {
        let n = prog.functions.len();
        let mut calls = vec![0; n];
        let mut reached_otherwise = vec![false; n];
        let mut calls_itself = vec![false; n];
        for id in prog.entry_fn.into_iter().chain(prog.dll_exports.iter().map(|e| e.1)) {
            reached_otherwise[id] = true;
        }
        // A function whose address is taken may come to be called where it is (a method, a
        // comparison given to a sort), so it is walked first too; but that makes no ring.
        let mut to: Vec<Vec<(FnId, bool)>> = vec![Vec::new(); n];
        for f in &prog.functions {
            for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
                match ins {
                    Instr::Call { fn_id, .. } => {
                        calls[*fn_id] += 1;
                        calls_itself[f.id] |= *fn_id == f.id;
                        to[f.id].push((*fn_id, true));
                    }
                    Instr::FnAddr { fn_id, .. } => {
                        reached_otherwise[*fn_id] = true;
                        to[f.id].push((*fn_id, false));
                    }
                    Instr::GlobalAddr { global_id, .. } => {
                        for &(_, named) in &prog.globals[*global_id].init_fns {
                            to[f.id].push((named, false));
                        }
                    }
                    _ => {}
                }
            }
        }
        for g in &prog.globals {
            for &(_, named) in &g.init_fns {
                reached_otherwise[named] = true;
            }
        }
        let ring = rings(&to.iter().map(|t| t.iter().filter(|c| c.1).map(|c| c.0).collect()).collect::<Vec<Vec<FnId>>>());
        // Depth first, a function taken when all it leads to have been.
        let mut order = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        for start in 0..n {
            if std::mem::replace(&mut seen[start], true) {
                continue;
            }
            let mut way = vec![(start, 0)];
            while let Some((f, next)) = way.last_mut() {
                if let Some(&(callee, _)) = to[*f].get(*next) {
                    *next += 1;
                    if !std::mem::replace(&mut seen[callee], true) {
                        way.push((callee, 0));
                    }
                } else {
                    order.push(*f);
                    way.pop();
                }
            }
        }
        let leads_to = to.iter().map(|t| t.iter().map(|c| c.0).collect()).collect();
        Graph { leads_to, order, ring, calls_itself, calls, reached_otherwise }
    }
}

/// The strongly connected parts of a graph, each function (or block) given the number of its own (Tarjan 1972,
/// with a stack of its own in place of recursion).
pub(crate) fn rings(to: &[Vec<usize>]) -> Vec<usize> {
    let n = to.len();
    const NONE: usize = usize::MAX;
    let (mut number, mut low, mut ring) = (vec![NONE; n], vec![0; n], vec![NONE; n]);
    let (mut counter, mut count) = (0, 0);
    let mut open: Vec<usize> = Vec::new();
    for start in 0..n {
        if number[start] != NONE {
            continue;
        }
        let mut way = vec![(start, 0)];
        while let Some(&(f, next)) = way.last() {
            if next == 0 {
                number[f] = counter;
                low[f] = counter;
                counter += 1;
                open.push(f);
            }
            if let Some(&g) = to[f].get(next) {
                way.last_mut().expect("the way to `f`").1 += 1;
                if number[g] == NONE {
                    way.push((g, 0));
                } else if ring[g] == NONE {
                    low[f] = low[f].min(number[g]);
                }
                continue;
            }
            // A function that calls nothing is numbered above and comes here at once.
            way.pop();
            if let Some(&(caller, _)) = way.last() {
                low[caller] = low[caller].min(low[f]);
            }
            if low[f] == number[f] {
                while let Some(g) = open.pop() {
                    ring[g] = count;
                    if g == f {
                        break;
                    }
                }
                count += 1;
            }
        }
    }
    ring
}

/// What an instruction costs where it is written.
fn instruction_cost(ins: &Instr) -> usize {
    match ins {
        Instr::Pos { .. } | Instr::Below { .. } | Instr::ConstInt { .. } | Instr::ConstFloat { .. } | Instr::Copy { .. } | Instr::SlotAddr { .. } => 0,
        Instr::MemCopy { size, .. } | Instr::MemZero { size, .. } => 1 + size.div_ceil(16).min(8),
        Instr::Call { args, .. } | Instr::CallExtern { args, .. } | Instr::CallIndirect { args, .. } => A_CALL + args.len(),
        _ => 1,
    }
}

/// A function's size, by the same measure.
fn weight(f: &IrFn) -> usize {
    f.blocks.iter().flat_map(|b| &b.instrs).map(instruction_cost).sum()
}

/// What `f` costs written in at a call, or that it never is: one with a loop, which does its work
/// where it is as well as anywhere, one that keeps much in its frame, one that never returns, and
/// the program's `main`.
fn cost(f: &IrFn, stops: &Stops) -> Cost {
    let frame: usize = f.slots.iter().map(|s| s.size).sum();
    if f.blocks.is_empty() || f.blocks.len() > MOST_TESTED || f.name == "main" || frame > FRAME {
        return Cost::Never;
    }
    // A `match` is counted as what it becomes.
    let (gone, tables) = crate::opt::blocks_of_tables(f);
    if f.blocks.len() - gone.len() > MOST_BLOCKS || goes_round(f) {
        return Cost::Never;
    }
    let (mut total, mut cold, mut returns) = (tables * TABLE, 0, false);
    for b in &f.blocks {
        if gone.contains(&b.id) {
            returns |= matches!(b.term, Terminator::Ret(_));
            continue;
        }
        let size: usize = b.instrs.iter().map(instruction_cost).sum();
        if f.blocks.len() > 1 && stops.at(b) {
            cold += size;
            returns |= matches!(b.term, Terminator::Ret(_));
            continue;
        }
        total += size;
        match b.term {
            Terminator::Ret(_) => returns = true,
            Terminator::Jump(_) => {}
            Terminator::Branch { .. } => total += 1,
            Terminator::None if code_len(&b.instrs) == 0 => {}
            _ => return Cost::Never,
        }
    }
    if !returns || cold > COLD {
        Cost::Never
    } else if f.instead.is_some_and(|i| i.written_in()) {
        Cost::At(0)
    } else {
        Cost::At(total)
    }
}

/// Whether `f` has a loop. A block may have a lower number than one that goes to it and be no loop's
/// head: the arm of a `match` that several tests lead to is made before the last of them.
fn goes_round(f: &IrFn) -> bool {
    let ways = |b: &BasicBlock| crate::choices::ways_on(&b.term);
    if f.blocks.iter().all(|b| ways(b).iter().all(|&t| t > b.id)) {
        return false;
    }
    // With no loop, each block comes after all that go to it.
    let mut place = vec![usize::MAX; f.blocks.len()];
    let order = crate::opt::reverse_postorder(f);
    for (at, &b) in order.iter().enumerate() {
        place[b] = at;
    }
    order.iter().any(|&b| ways(&f.blocks[b]).iter().any(|&t| place[t] <= place[b]))
}

/// The most instructions before a function's first test and in the answer it gives at once.
const HEAD: usize = 3;

/// What a caller asks for itself: `f` as far as its first test, the answer where it returns at once,
/// and a call of `f` for the rest. The test is then made twice on the way to the rest, which costs a
/// cycle beside the call. Nothing here writes anything, so doing it twice changes nothing.
fn head(f: &IrFn, graph: &Graph) -> Option<IrFn> {
    let first = f.blocks.first()?;
    let Terminator::Branch { cond, then_bb, else_bb } = first.term else { return None };
    let light = |b: &BasicBlock| {
        b.instrs.iter().map(instruction_cost).sum::<usize>() <= HEAD
            && b.instrs.iter().all(|i| {
                !matches!(
                    i,
                    Instr::Store { .. }
                        | Instr::MemCopy { .. }
                        | Instr::MemZero { .. }
                        | Instr::Call { .. }
                        | Instr::CallExtern { .. }
                        | Instr::CallIndirect { .. }
                        | Instr::Intrinsic { .. }
                        | Instr::SlotAddr { .. }
                )
            })
    };
    let at_once = |b: BlockId| light(&f.blocks[b]) && matches!(f.blocks[b].term, Terminator::Ret(_));
    if !light(first) || first.instrs.is_empty() || f.params.iter().any(|&(p, _)| writes(f, p)) {
        return None;
    }
    let (answer, when) = match (at_once(then_bb), at_once(else_bb)) {
        (true, false) => (then_bb, true),
        (false, true) => (else_bb, false),
        _ => return None,
    };
    // Where the rest is short the call is most of what it costs, and where it makes calls it has
    // registers to save besides.
    let rest_calls = f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::Call { .. } | Instr::CallIndirect { .. }));
    if !rest_calls && !graph.calls_itself[f.id] {
        return None;
    }
    let mut types = f.vreg_types.clone();
    let result = f.ret_ty.map(|ty| {
        types.push(ty);
        (types.len() - 1, ty)
    });
    let args = f.params.clone();
    let mut answer = f.blocks[answer].clone();
    answer.id = 1;
    let (then_bb, else_bb) = if when { (1, 2) } else { (2, 1) };
    let mut out = IrFn {
        blocks: vec![
            BasicBlock { id: 0, instrs: first.instrs.clone(), term: Terminator::Branch { cond, then_bb, else_bb } },
            answer,
            BasicBlock {
                id: 2,
                instrs: vec![Instr::Call { dst: result.map(|r| r.0), fn_id: f.id, args, ret_ty: f.ret_ty }],
                term: Terminator::Ret(result),
            },
        ],
        vreg_types: types,
        slots: Vec::new(),
        name: f.name.clone(),
        params: f.params.clone(),
        ..*f
    };
    compact(&mut out);
    Some(out)
}

fn writes(f: &IrFn, v: VReg) -> bool {
    f.blocks.iter().flat_map(|b| &b.instrs).any(|i| crate::codegen::emit::instr_def(i) == Some(v))
}

/// What there is to write in.
struct Inside<'a> {
    functions: &'a [Option<IrFn>],
    finished: &'a [Option<Finished>],
    graph: &'a Graph,
    /// Whether a function's first test alone may be written in.
    heads: bool,
    /// That of the function being walked.
    own_head: Option<IrFn>,
}

impl Inside<'_> {
    /// What to write in place of a call of `callee` from `caller`, with `constants` of its
    /// arguments known.
    fn at_call(&self, caller: FnId, callee: FnId, constants: usize) -> Option<&IrFn> {
        let g = self.finished[callee].as_ref();
        let same_ring = self.graph.ring[caller] == self.graph.ring[callee];
        if !same_ring && let Some(Finished { cost: Cost::At(cost), body, .. }) = g {
            let only = self.graph.calls[callee] == 1 && !self.graph.reached_otherwise[callee];
            if *cost <= if only { ONLY_CALL } else { PER_CALL + constants * CONSTANT_ARGUMENT } {
                return body.as_ref().or(self.functions[callee].as_ref());
            }
        }
        if !self.heads {
            return None;
        }
        if caller == callee { self.own_head.as_ref() } else { g.and_then(|g| g.head.as_ref()) }
    }
}

/// A target that is still one of the caller's blocks by its old number.
const OLD: usize = 1 << 40;

/// Write in the calls of `f` that are worth it, until it has grown to `most`: whether any was.
fn write_in_calls(f: &mut IrFn, inside: &Inside, most: usize) -> bool {
    let worth = |ins: &Instr, constant: &[bool]| -> Option<FnId> {
        let Instr::Call { fn_id, args, .. } = ins else { return None };
        let constants = args.iter().filter(|a| constant[a.0]).count();
        let body = inside.at_call(f.id, *fn_id, constants)?;
        (args.len() == body.params.len()).then_some(*fn_id)
    };
    let mut constant = vec![false; f.vreg_types.len()];
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::ConstInt { dst, .. } | Instr::ConstFloat { dst, .. } | Instr::FnAddr { dst, .. } = ins {
            constant[*dst] = true;
        }
    }
    if !f.blocks.iter().flat_map(|b| &b.instrs).any(|i| worth(i, &constant).is_some()) {
        return false;
    }
    // The position of the caller's statement being read, for the code written into it. A block
    // starts in the statement its predecessor ended in, not the one the block before it in the list
    // did (BUG 355).
    let starts_in = crate::ir::positions_at_block_starts(f);
    let mut here: Option<PosAt> = None;
    let mut size = weight(f);
    let mut any = false;
    let mut at = vec![0; f.blocks.len()];
    let mut out: Vec<BasicBlock> = Vec::with_capacity(f.blocks.len() * 2);
    let blocks = std::mem::take(&mut f.blocks);
    let caller = f.id;
    for b in blocks {
        at[b.id] = out.len();
        if let Some(p) = starts_in[b.id] {
            here = Some(p);
        }
        let mut now: Vec<Instr> = Vec::with_capacity(b.instrs.len());
        for ins in b.instrs {
            if let Instr::Pos { file, line, col, called_from } = ins {
                here = Some((file, line, col, called_from));
            }
            let body = match &ins {
                Instr::Call { fn_id, args, .. } => {
                    let constants = args.iter().filter(|a| constant.get(a.0).copied().unwrap_or(false)).count();
                    inside.at_call(caller, *fn_id, constants).filter(|body| args.len() == body.params.len())
                }
                _ => None,
            };
            let Some(body) = body.filter(|body| size + weight(body) <= most) else {
                now.push(ins);
                continue;
            };
            let Instr::Call { dst, args, .. } = ins else { unreachable!("only a call is written in") };
            any = true;
            size += weight(body);
            let slot_base = f.slots.len();
            for s in &body.slots {
                // A function's locals stay visible where it is written in, as its own: the caller may have
                // one of the same name.
                let local = s.local.as_ref().map(|(name, ty)| {
                    let whole = if name.contains('.') { name.clone() } else { format!("{}.{name}", crate::diag::readable(&body.name)) };
                    (whole, *ty)
                });
                f.slots.push(StackSlot { id: f.slots.len(), local, ..s.clone() });
            }
            let mut map = vec![usize::MAX; body.vreg_types.len()];
            for ((p, _), (a, _)) in body.params.iter().zip(&args) {
                map[*p] = *a;
            }
            for (v, &ty) in body.vreg_types.iter().enumerate() {
                if map[v] == usize::MAX {
                    map[v] = f.vreg_types.len();
                    f.vreg_types.push(ty);
                }
            }
            let map = |v: VReg| map[v];
            // Its blocks go where the call was, so that the order of the blocks stays the order
            // they run in. One block is written in line.
            let whole = body.blocks.len() > 1;
            let base = out.len() + 1;
            let after = base + body.blocks.len();
            if whole {
                out.push(BasicBlock { id: 0, instrs: std::mem::take(&mut now), term: Terminator::Jump(base) });
            }
            for b in &body.blocks {
                for i in &b.instrs {
                    let mut i = i.clone();
                    remap_uses(&mut i, &map);
                    remap_def_and_slot(&mut i, &map, slot_base);
                    if let Instr::Pos { called_from, .. } = &mut i {
                        *called_from = here.map(|(file, line, _, from)| from.unwrap_or((file, line)));
                    }
                    now.push(i);
                }
                let term = match &b.term {
                    Terminator::None => Terminator::None,
                    Terminator::Jump(t) => Terminator::Jump(base + t),
                    Terminator::Branch { cond, then_bb, else_bb } => {
                        Terminator::Branch { cond: map(*cond), then_bb: base + then_bb, else_bb: base + else_bb }
                    }
                    Terminator::Ret(v) => {
                        if let (Some(dst), Some((v, _))) = (dst, v) {
                            now.push(Instr::Copy { dst, src: map(*v) });
                        }
                        Terminator::Jump(after)
                    }
                    Terminator::TailCall { .. } | Terminator::Switch { .. } => unreachable!("formed after every function is walked"),
                };
                if whole {
                    out.push(BasicBlock { id: 0, instrs: std::mem::take(&mut now), term });
                }
            }
            // What follows is the caller's again.
            if let Some((file, line, col, called_from)) = here {
                now.push(Instr::Pos { file, line, col, called_from });
            }
        }
        let old = |t: BlockId| OLD + t;
        let term = match b.term {
            Terminator::Jump(t) => Terminator::Jump(old(t)),
            Terminator::Branch { cond, then_bb, else_bb } => Terminator::Branch { cond, then_bb: old(then_bb), else_bb: old(else_bb) },
            other => other,
        };
        out.push(BasicBlock { id: 0, instrs: now, term });
    }
    for (i, b) in out.iter_mut().enumerate() {
        b.id = i;
        let now = |t: &mut BlockId| {
            if *t >= OLD {
                *t = at[*t - OLD];
            }
        };
        match &mut b.term {
            Terminator::Jump(t) => now(t),
            Terminator::Branch { then_bb, else_bb, .. } => {
                now(then_bb);
                now(else_bb);
            }
            _ => {}
        }
    }
    f.blocks = out;
    any
}

/// Number anew the values and slots `f` still has: what it no longer has would otherwise be given to
/// everything it is written into.
fn compact(f: &mut IrFn) {
    const NONE: usize = usize::MAX;
    let mut values = vec![NONE; f.vreg_types.len()];
    let mut types = Vec::new();
    let mut slots = vec![NONE; f.slots.len()];
    let mut kept = Vec::new();
    {
        let mut note = |v: VReg| {
            if values[v] == NONE {
                values[v] = types.len();
                types.push(f.vreg_types[v]);
            }
        };
        for &(p, _) in &f.params {
            note(p);
        }
        for b in &f.blocks {
            for ins in &b.instrs {
                crate::codegen::emit::for_each_use(ins, &mut note);
                if let Some(d) = crate::codegen::emit::instr_def(ins) {
                    note(d);
                }
                if let Instr::SlotAddr { slot, .. } = ins
                    && slots[*slot] == NONE
                {
                    slots[*slot] = kept.len();
                    kept.push(StackSlot { id: kept.len(), ..f.slots[*slot].clone() });
                }
            }
            crate::codegen::emit::for_each_term_use(&b.term, &mut note);
        }
    }
    let map = |v: VReg| values[v];
    for (p, _) in &mut f.params {
        *p = map(*p);
    }
    for b in &mut f.blocks {
        for ins in &mut b.instrs {
            remap_uses(ins, &map);
            if let Instr::SlotAddr { slot, .. } = ins {
                *slot = slots[*slot];
            }
            remap_def_and_slot(ins, &map, 0);
        }
        match &mut b.term {
            Terminator::Branch { cond, .. } => *cond = map(*cond),
            Terminator::Ret(Some((v, _))) => *v = map(*v),
            _ => {}
        }
    }
    f.vreg_types = types;
    f.slots = kept;
}

/// What memory a function touches, where it is only its own, data nothing writes, and what some of its
/// arguments point to: whether each argument is one of those. `None` where it may touch more, stop
/// the program, or call what does.
type Through = Option<Vec<bool>>;

/// Whether what `f` gives depends on its arguments and on data nothing writes, and on nothing else;
/// and it writes nothing outside itself, cannot stop the program, and calls only such functions.
/// The language has no word for it: it is worked out. It may use memory of its own, and one that gives its answer in memory
/// of its caller's (`IrFn::has_sret`) writes it there: that is giving it.
fn is_pure(f: &IrFn, through: &Through) -> bool {
    through.as_ref().is_some_and(|t| t.iter().enumerate().all(|(i, &t)| !t || (i == 0 && f.has_sret)))
}

fn touches(f: &IrFn, known: &[Through], read_only: &HashMap<GlobalId, &IrGlobal>) -> Through {
    // What each value is an address in, if it is one.
    #[derive(Clone, Copy, PartialEq)]
    enum At {
        Own,
        Constant,
        Argument(usize),
        Anywhere,
    }
    let mut at: Vec<Option<At>> = vec![None; f.vreg_types.len()];
    for (i, &(p, _)) in f.params.iter().enumerate() {
        at[p] = Some(At::Argument(i));
    }
    loop {
        let mut changed = false;
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            let Some(d) = crate::codegen::emit::instr_def(ins) else { continue };
            let new = match *ins {
                Instr::SlotAddr { .. } => At::Own,
                Instr::StringAddr { .. } => At::Constant,
                Instr::GlobalAddr { global_id, .. } if read_only.contains_key(&global_id) => At::Constant,
                Instr::Copy { src, .. } | Instr::AddImm { src, .. } => match at[src] {
                    Some(a) => a,
                    None => continue,
                },
                // An address and an index. Of two that could each be the address, one in memory of the
                // function's own or in constant data is.
                Instr::BinOp { op: BinaryOp::Add | BinaryOp::Sub, lhs, rhs, .. } => match (at[lhs], at[rhs]) {
                    (None, _) | (_, None) => continue,
                    (Some(a @ (At::Own | At::Constant)), Some(At::Argument(_) | At::Anywhere))
                    | (Some(At::Argument(_) | At::Anywhere), Some(a @ (At::Own | At::Constant))) => a,
                    (Some(a @ At::Argument(_)), Some(At::Anywhere)) | (Some(At::Anywhere), Some(a @ At::Argument(_))) => a,
                    _ => At::Anywhere,
                },
                _ => At::Anywhere,
            };
            let now = match at[d] {
                Some(old) if old != new => At::Anywhere,
                _ => new,
            };
            changed |= at[d].replace(now) != Some(now);
        }
        if !changed {
            break;
        }
    }
    let mut through = vec![false; f.params.len()];
    let own = |v: VReg| at[v] == Some(At::Own);
    // `v` read or written through: whether that is memory it may be.
    let mut touched = |v: VReg, written: bool| match at[v] {
        Some(At::Own) => true,
        Some(At::Constant) => !written,
        Some(At::Argument(i)) => {
            through[i] = true;
            true
        }
        _ => false,
    };
    for b in &f.blocks {
        for ins in &b.instrs {
            let fine = match ins {
                Instr::Load { addr, .. } => touched(*addr, false),
                // Its own address given away could be written through later.
                Instr::Store { addr, val, .. } => touched(*addr, true) && !own(*val),
                Instr::MemCopy { dst, src, .. } => touched(*dst, true) && touched(*src, false),
                Instr::MemZero { dst, .. } => touched(*dst, true),
                Instr::Call { fn_id, args, .. } => known[*fn_id]
                    .as_ref()
                    .is_some_and(|t| args.iter().zip(t).all(|(a, &through)| if through { touched(a.0, true) } else { !own(a.0) })),
                Instr::CallExtern { .. } | Instr::CallIndirect { .. } | Instr::Intrinsic { .. } | Instr::ExternAddr { .. } => false,
                // A division by 0 stops the program.
                Instr::BinOp { op: BinaryOp::Div | BinaryOp::Mod, ty: IrTy::I64, .. } => false,
                _ => true,
            };
            if !fine {
                return None;
            }
        }
        if matches!(b.term, Terminator::Ret(Some((v, _))) if own(v)) {
            return None;
        }
    }
    Some(through)
}
