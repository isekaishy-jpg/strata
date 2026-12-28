//! The fields of a record a loop goes back to, held in registers. `loop x in xs { v.push(x) }` reads
//! where the items are, how many there are and how many there is room for, writes an item, and writes how
//! many there are again: through memory each turn, since the record's address goes to the function that
//! makes room, and since the item written might be the record itself for all the loop can tell.
//!
//! It cannot be, where nothing has kept the record's address. Every function a program calls is there to
//! be looked at: one that only reads and writes through what it is given, and gives it to no other but
//! such, does not keep it (`kept_by`). An address that goes nowhere else is in no memory, so no address
//! read from memory is it.
//!
//! The same is so of a record a function is given the address of, where every call of it there is gives the
//! address of such a record, and gives it once (`rooms`).
//!
//! What a loop reads and writes of such a record gets a place of its own for each field, which goes into a
//! register as any local does. A field is read before the loop, and written back where the loop ends, if it
//! was written at all; and round a call that is given the record, which has to be one that not every turn
//! comes to.

use crate::ast::BinaryOp;
use crate::choices::{is_comparison, ways_on};
use crate::few::Few;
use crate::ir::*;
use crate::opt::{DomTree, collect_used_vregs, count_defs, mem_size_bytes, reachable_preds_and_doms};
use crate::quick::{HashMap, HashSet};
use crate::types::FnId;

/// The most fields of one record held in one loop.
const FIELDS: usize = 6;

/// How many reads and writes of a record's fields may be put round a loop for each there is in it.
const PUT: usize = 2;

/// The most parameters of a function that are told apart: one past them counts as kept.
const TOLD: usize = 64;

/// For each function, a bit for each of its parameters: set where the function may keep the address it is given
/// there, or give it back.
pub(crate) fn kept_by(prog: &IrProgram) -> Vec<u64> {
    // Each function is looked at once, for what it does itself and what it gives on to which other. A parameter
    // given on to one that is kept is kept.
    let mut given_on: Vec<Vec<(FnId, usize, u64)>> = vec![Vec::new(); prog.functions.len()];
    let mut kept: Vec<u64> = Vec::with_capacity(prog.functions.len());
    let size = |f: &&IrFn| f.blocks.iter().map(|b| b.instrs.len()).sum();
    let each = crate::share::each(prog.functions.iter().collect(), size, |f| {
        let mut to = Vec::new();
        (keeps(f, &mut |g, i, what| to.push((g, i, what))), to)
    });
    for (k, (own, to)) in each.into_iter().enumerate() {
        kept.push(own);
        to.into_iter().for_each(|(g, i, what)| given_on[g].push((k, i, what)));
    }
    let mut left: Vec<FnId> = (0..kept.len()).filter(|&k| kept[k] != 0).collect();
    while let Some(k) = left.pop() {
        for &(by, i, what) in &given_on[k] {
            if may_keep(kept[k], i) && what & !kept[by] != 0 {
                kept[by] |= what;
                left.push(by);
            }
        }
    }
    kept
}

/// Whether the function `kept` tells of may keep argument `i`.
fn may_keep(kept: u64, i: usize) -> bool {
    i >= TOLD || kept >> i & 1 != 0
}

/// The parameters `f` keeps itself; what it gives on goes to `given_on`: to which function, as which argument, from
/// which parameters.
fn keeps(f: &IrFn, given_on: &mut dyn FnMut(FnId, usize, u64)) -> u64 {
    if f.blocks.is_empty() {
        return !0;
    }
    if !f.params.iter().any(|p| p.1 == IrTy::I64) {
        return 0;
    }
    // The parameters each value may be worked out from.
    let mut from = vec![0u64; f.vreg_types.len()];
    for (i, &(p, ty)) in f.params.iter().enumerate().take(TOLD) {
        if ty == IrTy::I64 {
            from[p] |= 1 << i;
        }
    }
    let mut more = true;
    while more {
        more = false;
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            let (dst, of) = match *ins {
                Instr::Copy { dst, src } | Instr::AddImm { dst, src, .. } => (dst, from[src]),
                Instr::BinOp { dst, op: BinaryOp::Add | BinaryOp::Sub, lhs, rhs, .. } => (dst, from[lhs] | from[rhs]),
                _ => continue,
            };
            if of & !from[dst] != 0 {
                from[dst] |= of;
                more = true;
            }
        }
    }
    let mut out = 0u64;
    let mut used = Few::<4>::new();
    let mut given = |to: FnId, args: &[(VReg, IrTy)], out: &mut u64| {
        for (i, &(a, _)) in args.iter().enumerate().filter(|(_, a)| from[a.0] != 0) {
            if i >= TOLD { *out |= from[a] } else { given_on(to, i, from[a]) }
        }
    };
    for b in &f.blocks {
        for ins in b.instrs.iter().filter(|i| !i.is_mark()) {
            match ins {
                Instr::Copy { .. } | Instr::AddImm { .. } | Instr::Load { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } => {}
                Instr::BinOp { op, .. } if is_comparison(*op) || matches!(op, BinaryOp::Add | BinaryOp::Sub) => {}
                Instr::Store { val, .. } => out |= from[*val],
                Instr::Call { fn_id, args, .. } => given(*fn_id, args, &mut out),
                other => {
                    used.clear();
                    collect_used_vregs(other, &mut used);
                    used.iter().for_each(|&u| out |= from[u]);
                }
            }
        }
        match &b.term {
            Terminator::TailCall { target: TailTarget::Direct(fn_id), args } => given(*fn_id, args, &mut out),
            Terminator::Branch { .. } => {}
            other => crate::codegen::emit::for_each_term_use(other, |u| out |= from[u]),
        }
    }
    out
}

/// Whether anything was changed.
pub(crate) fn hold_fields(f: &mut IrFn, kept: &[u64], rooms: &[i64]) -> bool {
    if (f.slots.is_empty() && rooms.iter().all(|&r| r == 0)) || f.blocks.len() < 2 || f.blocks.iter().enumerate().any(|(i, b)| b.id != i) {
        return false;
    }
    let Alone { at, odd, to_calls } = alone(f, kept);
    // The records, and how many bytes of each there are to read and to write. A slot no call is given was made
    // into locals long ago, where it could be.
    let mut records: Vec<(Record, i64)> = to_calls.into_iter().filter(|r| !odd.contains(r)).filter_map(|r| match r {
        Record::Slot(s) => Some((r, f.slots[s].size as i64)),
        Record::Given(_) => None,
    }).collect();
    records.sort_unstable();
    let given = (0..rooms.len()).filter(|&i| rooms[i] > 0).map(|i| (Record::Given(f.params[i].0), rooms[i]));
    records.extend(given.filter(|(r, _)| !odd.contains(r)));
    let mut any = false;
    for (s, room) in records {
        let own: HashMap<VReg, i64> = at.iter().filter(|(_, p)| p.0 == s).map(|(&v, p)| (v, p.1)).collect();
        // One loop of a slot at a time, the outer ones first. One that is done has no access to it left but round
        // its calls, so none in it is done again.
        let mut done: HashSet<BlockId> = HashSet::default();
        while let Some(l) = next_loop(f, room, &own, &done) {
            done.extend(l.body.iter().copied());
            write(f, s, &own, &l);
            any = true;
        }
    }
    any
}

/// A record in memory: a slot of the function's own, or what a parameter is the address of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Record {
    Slot(SlotId),
    Given(VReg),
}

/// What a function does with the addresses of its records.
struct Alone {
    /// Where each address points.
    at: HashMap<VReg, (Record, i64)>,
    /// The records something may keep the address of, or work out another from.
    odd: HashSet<Record>,
    /// Those that are given to calls.
    to_calls: HashSet<Record>,
}

/// For each function, how many bytes each of its parameters is sure to be the address of, in a record nothing
/// else the function can reach has the address of. 0 where that is not known.
pub(crate) fn rooms(prog: &IrProgram, kept: &[u64]) -> Vec<Vec<i64>> {
    enum Gives {
        Bytes(i64),
        /// So far into what the caller's own parameter is the address of.
        Own(usize, i64),
    }
    let size = |f: &&IrFn| f.blocks.iter().map(|b| b.instrs.len()).sum();
    let each = crate::share::each(prog.functions.iter().collect(), size, |f| {
        let mut calls: Vec<(FnId, usize, Gives)> = Vec::new();
        let mut named: Vec<FnId> = Vec::new();
        let mut known: Option<Alone> = None;
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match ins {
                Instr::FnAddr { fn_id, .. } => named.push(*fn_id),
                Instr::Call { fn_id, args, .. } => {
                    for (i, &(a, _)) in args.iter().enumerate().filter(|(_, a)| a.1 == IrTy::I64) {
                        let Alone { at, odd, .. } = known.get_or_insert_with(|| alone(f, kept));
                        let once = |r: Record| args.iter().filter(|x| at.get(&x.0).is_some_and(|y| y.0 == r)).count() == 1;
                        let gives = match at.get(&a) {
                            Some(&(r, o)) if o >= 0 && !odd.contains(&r) && once(r) => match r {
                                Record::Slot(s) => Gives::Bytes((f.slots[s].size as i64 - o).max(0)),
                                Record::Given(p) => Gives::Own(f.params.iter().position(|x| x.0 == p).expect("it is one"), o),
                            },
                            _ => Gives::Bytes(0),
                        };
                        calls.push((*fn_id, i, gives));
                    }
                }
                _ => {}
            }
        }
        (calls, named)
    });
    // From all there may be down to what every call gives.
    let mut rooms: Vec<Vec<i64>> = prog.functions.iter().map(|f| f.params.iter().map(|p| if p.1 == IrTy::I64 && !f.outside { i64::MAX } else { 0 }).collect()).collect();
    type Given = (FnId, usize); // a function and which of its parameters
    let mut on: HashMap<Given, Vec<(FnId, usize, i64)>> = HashMap::default();
    let mut left: Vec<(FnId, usize)> = Vec::new();
    let others = [prog.entry_fn, prog.trace_stop, prog.trace_stop_from, prog.trace_tell, prog.crashed, prog.panicked, prog.show, prog.load];
    let named = others.into_iter().flatten().chain(prog.stops.iter().copied()).chain(prog.dll_exports.iter().map(|e| e.1));
    for f in named.chain(prog.globals.iter().flat_map(|g| g.init_fns.iter().map(|x| x.1))).chain(each.iter().flat_map(|e| e.1.iter().copied())) {
        rooms[f].fill(0);
    }
    for (by, (calls, _)) in each.iter().enumerate() {
        for (to, i, gives) in calls {
            match *gives {
                Gives::Bytes(n) => rooms[*to][*i] = rooms[*to][*i].min(n),
                Gives::Own(p, o) => on.entry((by, p)).or_default().push((*to, *i, o)),
            }
        }
    }
    left.extend(rooms.iter().enumerate().flat_map(|(f, r)| (0..r.len()).filter(|&i| r[i] < i64::MAX).map(move |i| (f, i))));
    // One that calls itself with an address further on each time has less and less: it is let go of soon.
    let mut turns: HashMap<(FnId, usize), usize> = HashMap::default();
    while let Some((f, i)) = left.pop() {
        for &(to, j, o) in on.get(&(f, i)).into_iter().flatten() {
            let n = (rooms[f][i] - o).max(0);
            if n < rooms[to][j] {
                let t = turns.entry((to, j)).or_insert(0);
                *t += 1;
                rooms[to][j] = if *t > 16 { 0 } else { n };
                left.push((to, j));
            }
        }
    }
    // One no call from outside comes to.
    rooms.iter_mut().flatten().filter(|r| **r == i64::MAX).for_each(|r| *r = 0);
    rooms
}

fn alone(f: &IrFn, kept: &[u64]) -> Alone {
    let defs = count_defs(f);
    let mut at: HashMap<VReg, (Record, i64)> = f.params.iter().filter(|p| p.1 == IrTy::I64 && defs[p.0] == 1).map(|p| (p.0, (Record::Given(p.0), 0))).collect();
    let mut odd: HashSet<Record> = f.slots.iter().filter(|s| s.local.is_some()).map(|s| Record::Slot(s.id)).collect();
    loop {
        let before = at.len();
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match *ins {
                Instr::SlotAddr { dst, slot } if defs[dst] == 1 => {
                    at.insert(dst, (Record::Slot(slot), 0));
                }
                Instr::SlotAddr { slot, .. } => {
                    odd.insert(Record::Slot(slot));
                }
                Instr::AddImm { dst, src, imm } if defs[dst] == 1 => {
                    if let Some(&(s, o)) = at.get(&src) {
                        at.insert(dst, (s, o + imm));
                    }
                }
                _ => {}
            }
        }
        if at.len() == before {
            break;
        }
    }
    let mut to_calls: HashSet<Record> = HashSet::default();
    let mut used = Few::<4>::new();
    for b in &f.blocks {
        for ins in b.instrs.iter().filter(|i| !i.is_mark()) {
            used.clear();
            collect_used_vregs(ins, &mut used);
            for &u in &used {
                let Some(&(s, _)) = at.get(&u) else { continue };
                let plain = match ins {
                    Instr::Load { .. } | Instr::MemZero { .. } | Instr::MemCopy { .. } => true,
                    Instr::Store { val, .. } => *val != u,
                    Instr::AddImm { dst, .. } => at.contains_key(dst),
                    Instr::Call { fn_id, args, .. } => {
                        to_calls.insert(s);
                        args.iter().enumerate().all(|(i, a)| a.0 != u || !may_keep(kept[*fn_id], i))
                    }
                    _ => false,
                };
                if !plain {
                    odd.insert(s);
                }
            }
        }
        crate::codegen::emit::for_each_term_use(&b.term, |u| {
            if let Some(&(s, _)) = at.get(&u) {
                odd.insert(s);
            }
        });
    }
    Alone { at, odd, to_calls }
}

struct Loop {
    head: BlockId,
    body: HashSet<BlockId>,
    /// Those outside that go to its head.
    before: Vec<BlockId>,
    /// Each field: where in the record, how it is read and written, whether it is written.
    fields: Vec<(i64, MemSize, bool, bool)>,
}

/// Whether `ins` is a call that is given an address of the slot.
fn is_given(ins: &Instr, own: &HashMap<VReg, i64>) -> bool {
    matches!(ins, Instr::Call { args, .. } if args.iter().any(|a| own.contains_key(&a.0)))
}

/// The outermost loop not yet done in which fields of the slot can be held, and are worth it.
fn next_loop(f: &IrFn, room: i64, own: &HashMap<VReg, i64>, done: &HashSet<BlockId>) -> Option<Loop> {
    let (preds, tree) = reachable_preds_and_doms(f);
    let mut loops: Vec<(BlockId, HashSet<BlockId>, Vec<BlockId>)> = Vec::new();
    for h in 1..f.blocks.len() {
        let back: Vec<BlockId> = preds[h].iter().copied().filter(|&p| tree.dominates(h, p)).collect();
        if back.is_empty() {
            continue;
        }
        let mut body: HashSet<BlockId> = HashSet::from_iter([h]);
        let mut left = back.clone();
        while let Some(b) = left.pop() {
            if body.insert(b) {
                left.extend(preds[b].iter().copied());
            }
        }
        loops.push((h, body, back));
    }
    loops.sort_by_key(|l| (std::cmp::Reverse(l.1.len()), l.0));
    // The blocks a turn of the innermost loop they are in always comes to.
    let every_turn = |b: BlockId, tree: &DomTree| {
        let Some((_, _, back)) = loops.iter().rev().find(|l| l.1.contains(&b)) else { return true };
        back.iter().all(|&p| tree.dominates(b, p))
    };
    loops.iter().find_map(|(head, body, _)| {
        if body.iter().any(|b| done.contains(b)) {
            return None;
        }
        let fields = fields_in(f, room, own, body, &|b| every_turn(b, &tree))?;
        let before = preds[*head].iter().copied().filter(|p| !body.contains(p)).collect();
        Some(Loop { head: *head, body: body.clone(), before, fields })
    })
}

fn fields_in(f: &IrFn, room: i64, own: &HashMap<VReg, i64>, body: &HashSet<BlockId>, every_turn: &dyn Fn(BlockId) -> bool) -> Option<Vec<(i64, MemSize, bool, bool)>> {
    let mut fields: Vec<(i64, MemSize, bool, bool)> = Vec::new();
    // Whether a turn always reads one; how often the loop's code goes to the record, and in how many places its
    // fields are read before and after a call that is given it.
    let (mut worth, mut goes, mut calls) = (false, 0, 0);
    let mut blocks: Vec<BlockId> = body.iter().copied().collect();
    blocks.sort_unstable();
    for &b in &blocks {
        let gives = f.blocks[b].instrs.iter().any(|i| is_given(i, own));
        let always = every_turn(b);
        if gives && always {
            return None;
        }
        calls += f.blocks[b].instrs.iter().filter(|i| is_given(i, own)).count();
        for ins in &f.blocks[b].instrs {
            let (addr, size, signed, writes) = match *ins {
                Instr::Load { addr, size, signed, .. } => (addr, size, signed, false),
                Instr::Store { addr, size, .. } => (addr, size, false, true),
                Instr::MemCopy { dst, src, .. } if own.contains_key(&dst) || own.contains_key(&src) => return None,
                Instr::MemZero { dst, .. } if own.contains_key(&dst) => return None,
                _ => continue,
            };
            let Some(&o) = own.get(&addr) else { continue };
            worth |= always && !writes;
            goes += 1;
            let len = mem_size_bytes(size);
            if o < 0 || o + len > room {
                return None;
            }
            match fields.iter_mut().find(|x| x.0 < o + len && o < x.0 + mem_size_bytes(x.1)) {
                Some(x) if (x.0, x.1) == (o, size) => {
                    x.2 |= signed;
                    x.3 |= writes;
                }
                Some(_) => return None,
                None => fields.push((o, size, signed, writes)),
            }
        }
    }
    // What is put round the loop and its calls is not to be much more than what is taken out of it.
    let ends: usize = blocks.iter().map(|&b| ways_on(&f.blocks[b].term).iter().filter(|t| !body.contains(t)).count()).sum();
    let written = fields.iter().filter(|x| x.3).count();
    let put = fields.len() + written * ends + calls * (fields.len() + written);
    (worth && put <= PUT * goes && fields.len() <= FIELDS).then_some(fields)
}

fn type_of(k: MemSize) -> IrTy {
    match k {
        MemSize::F64 => IrTy::F64,
        MemSize::F32 => IrTy::F32,
        MemSize::Row { of, n } => IrTy::Wide { of, n },
        _ => IrTy::I64,
    }
}

fn write(f: &mut IrFn, s: Record, own: &HashMap<VReg, i64>, l: &Loop) {
    let places: Vec<SlotId> = l
        .fields
        .iter()
        .map(|&(_, k, ..)| {
            let (id, size) = (f.slots.len(), mem_size_bytes(k) as usize);
            f.slots.push(StackSlot { id, size, align: size, name: None, local: None });
            id
        })
        .collect();
    let mut types = std::mem::take(&mut f.vreg_types);
    let mut fresh = |ty: IrTy| {
        types.push(ty);
        types.len() - 1
    };
    // Every field from the record to its own place, or those written the other way.
    let mut carry = |out: &mut Vec<Instr>, back: bool| {
        for (&(o, k, signed, written), &p) in l.fields.iter().zip(&places) {
            if back && !written {
                continue;
            }
            let (field, place, val) = (fresh(IrTy::I64), fresh(IrTy::I64), fresh(type_of(k)));
            let record = match s {
                Record::Given(p) => p,
                Record::Slot(slot) => {
                    let dst = fresh(IrTy::I64);
                    out.push(Instr::SlotAddr { dst, slot });
                    dst
                }
            };
            out.push(Instr::AddImm { dst: field, src: record, imm: o });
            out.push(Instr::SlotAddr { dst: place, slot: p });
            let (from, to) = if back { (place, field) } else { (field, place) };
            out.push(Instr::Load { dst: val, addr: from, size: k, signed });
            out.push(Instr::Store { addr: to, val, size: k });
        }
    };
    let mut again: Vec<(BlockId, usize, usize)> = Vec::new();
    let mut blocks: Vec<BlockId> = l.body.iter().copied().collect();
    blocks.sort_unstable();
    for &b in &blocks {
        let old = std::mem::take(&mut f.blocks[b].instrs);
        let mut out = Vec::with_capacity(old.len());
        let mut old = old.into_iter().peekable();
        while let Some(ins) = old.next() {
            if is_given(&ins, own) {
                carry(&mut out, true);
                out.push(ins);
                // What the call gives in registers is taken out of them first.
                while let Some(taken) = old.next_if(|i| i.is_mark() || matches!(i, Instr::Taken { .. })) {
                    out.push(taken);
                }
                carry(&mut out, false);
                continue;
            }
            if let Instr::Load { addr, .. } | Instr::Store { addr, .. } = &ins
                && let Some(o) = own.get(addr)
            {
                again.push((b, out.len(), l.fields.iter().position(|x| x.0 == *o).expect("each is a field")));
            }
            out.push(ins);
        }
        f.blocks[b].instrs = out;
    }
    let first = f.blocks.len();
    let mut instrs = Vec::new();
    carry(&mut instrs, false);
    f.blocks.push(BasicBlock { id: first, instrs, term: Terminator::Jump(l.head) });
    let mut ends: Vec<(BlockId, BlockId)> = Vec::new();
    for &b in &blocks {
        ends.extend(ways_on(&f.blocks[b].term).iter().copied().filter(|t| !l.body.contains(t)).map(|t| (b, t)));
    }
    ends.dedup();
    let writes = l.fields.iter().any(|x| x.3);
    for (b, t) in ends.into_iter().filter(|_| writes) {
        let id = f.blocks.len();
        let mut instrs = Vec::new();
        carry(&mut instrs, true);
        f.blocks.push(BasicBlock { id, instrs, term: Terminator::Jump(t) });
        go(&mut f.blocks[b].term, t, id);
    }
    // Each access in the loop, to the field's own place. From the last to the first, so that places stay right.
    for (b, k, field) in again.into_iter().rev() {
        types.push(IrTy::I64);
        let place = types.len() - 1;
        if let Instr::Load { addr, .. } | Instr::Store { addr, .. } = &mut f.blocks[b].instrs[k] {
            *addr = place;
        }
        f.blocks[b].instrs.insert(k, Instr::SlotAddr { dst: place, slot: places[field] });
    }
    for &p in &l.before {
        go(&mut f.blocks[p].term, l.head, first);
    }
    f.vreg_types = types;
}

/// Where `term` goes to `from`, let it go to `to`.
fn go(term: &mut Terminator, from: BlockId, to: BlockId) {
    match term {
        Terminator::Jump(t) if *t == from => *t = to,
        Terminator::Branch { then_bb, else_bb, .. } => {
            for t in [then_bb, else_bb] {
                if *t == from {
                    *t = to;
                }
            }
        }
        _ => {}
    }
}
