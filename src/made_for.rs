//! A function made for the function it is given. `sort.quicksort(xs, by_size)` calls `by_size` through a
//! pointer at every comparison, where nothing can be written in. Where it is known which function is
//! given, a copy of the one called is made that calls it by name, before functions are written into
//! their callers (`crate::inline`), so that a small comparison ends up inside the loop that asks it.
//!
//! What a copy is made for:
//!
//! - a parameter the function calls in a loop, or hands on to one that does; `quicksort` only hands its
//!   own on, and each function on the way has its copy;
//! - one it calls at all, where the call of it is in a loop;
//! - or where it does little else than call it: the copy is gone once it is written into its callers.
//!
//! A function handed on *by* a call of such a parameter is known with it: `sort_with(xs, by_size, ask)`, where `ask`
//! calls the one it is given, has a copy for both, and in it a copy of `ask` for `by_size`.
//!
//! There is one copy for each function and what it is given. The parameter is gone from the copy and the
//! argument from its calls. A thread's entry or a handler, called once, is left, and so is a function
//! kept in a record (a `BTreeMap`'s order): which one that is, a copy would not say.
//!
//! Not in a `--debug` program, whose stack traces tell of the functions as they were written.

use crate::codegen::emit::{for_each_use, instr_def};
use crate::choices::ways_on;
use crate::ir::{Instr, IrFn, IrProgram, MemSize, SlotId, VReg};
use crate::quick::{HashMap, HashSet};
use crate::types::FnId;

/// How many steps back a value is followed through copies and slots.
const STEPS: usize = 8;

/// How many copies are made of one function: one that calls itself with its functions the other way
/// round has a copy for each order of them.
const COPIES: usize = 64;

/// A parameter, by the function it is of and its place.
type Param = (FnId, usize);

/// What a value is known to be.
#[derive(Clone, Copy, PartialEq)]
enum Is {
    Param(usize),
    Function(FnId),
}

/// Call by name what is called through a value known to be one function, which `crate::only` leaves so.
fn call_by_name(f: &mut IrFn) {
    let through = |i: &Instr| matches!(i, Instr::CallIndirect { .. });
    if !names_a_function(f) || !f.blocks.iter().flat_map(|b| &b.instrs).any(through) {
        return;
    }
    let mut writes: HashMap<VReg, (u32, Option<FnId>)> = HashMap::default();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Some(d) = instr_def(ins) {
            let w = writes.entry(d).or_default();
            w.0 += 1;
            w.1 = if let Instr::FnAddr { fn_id, .. } = ins { Some(*fn_id) } else { None };
        }
    }
    for ins in f.blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        if let Instr::CallIndirect { dst, callee, args, ret_ty, .. } = ins
            && let Some(&(1, Some(fn_id))) = writes.get(callee)
        {
            *ins = Instr::Call { dst: *dst, fn_id, args: std::mem::take(args), ret_ty: *ret_ty };
        }
    }
}

pub(crate) fn make(prog: &mut IrProgram) {
    prog.functions.iter_mut().for_each(call_by_name);
    let mut takers = Takers::of(prog);
    if takers.called.is_empty() {
        return;
    }
    let mut made: HashMap<(FnId, Vec<(usize, FnId)>), FnId> = HashMap::default();
    let mut copies: HashMap<FnId, usize> = HashMap::default();
    let written = prog.functions.len();
    let mut at = 0;
    while at < prog.functions.len() {
        let f = &prog.functions[at];
        let mut changes = Vec::new();
        if names_a_function(f) && f.blocks.iter().flat_map(|b| &b.instrs).any(|i| match i {
            Instr::Call { fn_id, .. } => takers.functions.contains(fn_id),
            Instr::CallIndirect { .. } => at >= written,
            _ => false,
        }) {
            let seen = Seen::of(f);
            let mut turns = None;
            for (b, block) in f.blocks.iter().enumerate() {
                for (k, ins) in block.instrs.iter().enumerate() {
                    let (fn_id, args) = match ins {
                        Instr::Call { fn_id, args, .. } => (*fn_id, args),
                        // In a copy, the call of what it was made for.
                        Instr::CallIndirect { callee, args, .. } if at >= written => match seen.what(*callee) {
                            Some(Is::Function(id)) => (id, args),
                            _ => continue,
                        },
                        _ => continue,
                    };
                    if !takers.functions.contains(&fn_id) {
                        continue;
                    }
                    // One that is only passed is known for the sake of one that is called.
                    let calls = |place: usize| takers.called.contains(&(fn_id, place));
                    let called = args.iter().enumerate().any(|(place, &(v, _))| calls(place) && matches!(seen.what(v), Some(Is::Function(_))));
                    let given: Vec<(usize, FnId)> = args
                        .iter()
                        .enumerate()
                        .filter(|&(place, _)| calls(place) || called && takers.passed.contains(&(fn_id, place)))
                        .filter_map(|(place, &(v, _))| match seen.what(v) {
                            Some(Is::Function(id)) => Some((place, id)),
                            _ => None,
                        })
                        .collect();
                    // What a copy hands on is on the way to where it is called.
                    let worth = at >= written || prog.functions[fn_id].blocks.len() == 1 || given.iter().any(|&(place, _)| takers.in_loops.contains(&(fn_id, place))) || turns.get_or_insert_with(|| in_loops(f))[b];
                    if !given.is_empty() && worth {
                        changes.push((b, k, fn_id, given));
                    }
                }
            }
        }
        for (b, k, of, given) in changes {
            let id = match made.get(&(of, given.clone())) {
                Some(&id) => id,
                None => {
                    let so_far = copies.entry(of).or_default();
                    if *so_far == COPIES {
                        continue;
                    }
                    *so_far += 1;
                    let id = prog.functions.len();
                    let copy = copy_for(&prog.functions, of, id, &given);
                    takers.copied(of, id, &given, prog.functions[of].params.len());
                    prog.functions.push(copy);
                    made.insert((of, given.clone()), id);
                    id
                }
            };
            let ins = &mut prog.functions[at].blocks[b].instrs[k];
            if let Instr::CallIndirect { dst, args, ret_ty, .. } = ins {
                *ins = Instr::Call { dst: *dst, fn_id: id, args: std::mem::take(args), ret_ty: *ret_ty };
            }
            let Instr::Call { fn_id, args, .. } = ins else { unreachable!("a call was found there") };
            *fn_id = id;
            let mut place = 0;
            args.retain(|_| {
                place += 1;
                !given.iter().any(|g| g.0 == place - 1)
            });
        }
        at += 1;
    }
}

/// Function `of` as number `id`, its parameters at the places in `given` being those functions.
fn copy_for(functions: &[IrFn], of: FnId, id: FnId, given: &[(usize, FnId)]) -> IrFn {
    let mut f = functions[of].clone();
    f.id = id;
    let names: Vec<&str> = given.iter().map(|g| functions[g.1].name.as_str()).collect();
    f.name = format!("{}[{}]", f.name, names.join(", "));
    let known = given.iter().map(|&(place, fn_id)| Instr::FnAddr { dst: f.params[place].0, fn_id }).collect::<Vec<_>>();
    f.blocks[0].instrs.splice(0..0, known);
    let mut place = 0;
    f.params.retain(|_| {
        place += 1;
        !given.iter().any(|g| g.0 == place - 1)
    });
    f
}

fn names_a_function(f: &IrFn) -> bool {
    f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::FnAddr { .. }))
}

/// Which parameters are functions that are called.
struct Takers {
    /// Called there, or handed on to where they are.
    called: HashSet<Param>,
    /// Those that are so in a loop.
    in_loops: HashSet<Param>,
    /// Those handed on by a call of one that is called, or handed on to where they are.
    passed: HashSet<Param>,
    /// The functions that have one that is called.
    functions: HashSet<FnId>,
}

impl Takers {
    /// `id` is a copy of `of`, which had this many parameters: those not given there it still takes.
    fn copied(&mut self, of: FnId, id: FnId, given: &[(usize, FnId)], params: usize) {
        for (now, was) in (0..params).filter(|p| !given.iter().any(|g| g.0 == *p)).enumerate() {
            if self.called.contains(&(of, was)) {
                self.called.insert((id, now));
                self.functions.insert(id);
            }
            if self.passed.contains(&(of, was)) {
                self.passed.insert((id, now));
            }
            if self.in_loops.contains(&(of, was)) {
                self.in_loops.insert((id, now));
            }
        }
    }

    fn of(prog: &IrProgram) -> Takers {
        let mut takers = Takers { called: HashSet::default(), in_loops: HashSet::default(), passed: HashSet::default(), functions: HashSet::default() };
        // A function the processor has instructions for has no body to copy, and one foreign code calls
        // is called as it says.
        let own = |f: &IrFn| f.instead.is_none() && !f.outside && !f.blocks.is_empty() && !f.params.is_empty();
        let mut callers: HashMap<FnId, Vec<FnId>> = HashMap::default();
        let mut left: Vec<FnId> = Vec::new();
        for f in prog.functions.iter().filter(|f| own(f)) {
            let mut calls_one = false;
            for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
                match ins {
                    Instr::CallIndirect { .. } => calls_one = true,
                    Instr::Call { fn_id, .. } => {
                        let of = callers.entry(*fn_id).or_default();
                        if of.last() != Some(&f.id) {
                            of.push(f.id);
                        }
                    }
                    _ => {}
                }
            }
            if calls_one {
                left.push(f.id);
            }
        }
        // From the functions that call one of theirs to those that hand it to them, until nothing is new.
        let mut looked: HashMap<FnId, (Seen, Vec<bool>)> = HashMap::default();
        while let Some(id) = left.pop() {
            let f = &prog.functions[id];
            let (seen, turns) = looked.entry(id).or_insert_with(|| (Seen::of(f), in_loops(f)));
            let mut new = false;
            for (b, block) in f.blocks.iter().enumerate() {
                for ins in &block.instrs {
                    match ins {
                        Instr::CallIndirect { callee, args, .. } => {
                            if let Some(Is::Param(place)) = seen.what(*callee) {
                                for &(v, _) in args {
                                    if let Some(Is::Param(place)) = seen.what(v) {
                                        new |= takers.passed.insert((id, place));
                                    }
                                }
                                new |= takers.called.insert((id, place)) | (turns[b] && takers.in_loops.insert((id, place)));
                            }
                        }
                        Instr::Call { fn_id, args, .. } if takers.functions.contains(fn_id) => {
                            // Where what is called there is known here, what it is handed is taken to be called.
                            let known = args.iter().enumerate().any(|(to, &(v, _))| takers.called.contains(&(*fn_id, to)) && matches!(seen.what(v), Some(Is::Function(_))));
                            for (to, &(v, _)) in args.iter().enumerate() {
                                if takers.passed.contains(&(*fn_id, to))
                                    && let Some(Is::Param(place)) = seen.what(v)
                                {
                                    if known {
                                        new |= takers.called.insert((id, place)) | takers.in_loops.insert((id, place));
                                    } else {
                                        new |= takers.passed.insert((id, place));
                                    }
                                }
                                if takers.called.contains(&(*fn_id, to))
                                    && let Some(Is::Param(place)) = seen.what(v)
                                {
                                    let turned = turns[b] || takers.in_loops.contains(&(*fn_id, to));
                                    new |= takers.called.insert((id, place)) | (turned && takers.in_loops.insert((id, place)));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            if new {
                takers.functions.insert(id);
                left.extend(callers.get(&id).into_iter().flatten());
            }
        }
        takers
    }
}

/// Which blocks may come round to themselves.
pub(crate) fn in_loops(f: &IrFn) -> Vec<bool> {
    let place: HashMap<usize, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let to: Vec<Vec<usize>> = f.blocks.iter().map(|b| ways_on(&b.term).into_iter().filter_map(|t| place.get(&t).copied()).collect()).collect();
    let ring = crate::inline::rings(&to);
    let mut members = vec![0; to.len()];
    for &r in &ring {
        members[r] += 1;
    }
    (0..to.len()).map(|b| members[ring[b]] > 1 || to[b].contains(&b)).collect()
}

/// A function's values, as far as they tell which are its parameters and which are functions. It is
/// looked at as it was lowered, with each local in a slot: one written once holds what was written.
struct Seen {
    is: HashMap<VReg, Is>,
    /// What a value is a copy of, or the slot it was read from.
    copied: HashMap<VReg, VReg>,
    read: HashMap<VReg, SlotId>,
    /// What was written to each slot that is written once and otherwise only read.
    held: HashMap<SlotId, VReg>,
}

impl Seen {
    fn of(f: &IrFn) -> Seen {
        let mut writes = vec![0u32; f.vreg_types.len()];
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            if let Some(d) = instr_def(ins) {
                writes[d] += 1;
            }
        }
        let mut seen = Seen { is: HashMap::default(), copied: HashMap::default(), read: HashMap::default(), held: HashMap::default() };
        for (place, &(v, _)) in f.params.iter().enumerate() {
            if writes[v] == 0 {
                seen.is.insert(v, Is::Param(place));
            }
        }
        let mut slot_at: HashMap<VReg, SlotId> = HashMap::default();
        // The slots of which it is not known what they hold.
        let mut other: HashSet<SlotId> = HashSet::default();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match *ins {
                Instr::SlotAddr { dst, slot } => {
                    slot_at.insert(dst, slot);
                    if writes[dst] > 1 {
                        other.insert(slot);
                    }
                }
                Instr::FnAddr { dst, fn_id } if writes[dst] == 1 => {
                    seen.is.insert(dst, Is::Function(fn_id));
                }
                Instr::Copy { dst, src } if writes[dst] == 1 => {
                    seen.copied.insert(dst, src);
                }
                _ => {}
            }
        }
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match *ins {
                Instr::Load { dst, addr, size: MemSize::B8, .. } if slot_at.contains_key(&addr) => {
                    if writes[dst] == 1 && writes[addr] == 1 {
                        seen.read.insert(dst, slot_at[&addr]);
                    } else if writes[addr] != 1 {
                        other.insert(slot_at[&addr]);
                    }
                }
                Instr::Store { addr, val, size: MemSize::B8 } if writes[addr] == 1 && slot_at.contains_key(&addr) && !slot_at.contains_key(&val) => {
                    let slot = slot_at[&addr];
                    if seen.held.insert(slot, val).is_some() {
                        other.insert(slot);
                    }
                }
                _ => for_each_use(ins, |v| {
                    if let Some(&slot) = slot_at.get(&v) {
                        other.insert(slot);
                    }
                }),
            }
        }
        seen.held.retain(|slot, _| !other.contains(slot));
        seen
    }

    fn what(&self, mut v: VReg) -> Option<Is> {
        for _ in 0..STEPS {
            if let Some(&is) = self.is.get(&v) {
                return Some(is);
            }
            v = *self.copied.get(&v).or_else(|| self.held.get(self.read.get(&v)?))?;
        }
        None
    }
}
