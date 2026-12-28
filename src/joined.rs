//! Memory taken a block at a time where it was written an item at a time.
//!
//! - `copy_loops`: a loop that does nothing but copy items from one place to another, or clear them,
//!   does 32 bytes a turn while there are that many left, and what is left as it was written.
//! - `join_bytes`: bytes loaded one after another and put together into a number are one load, and the
//!   bytes of a number stored one after another, or constants, one store; whichever end they begin at.
//!
//! Neither changes what a program sees: the same bytes are read and written, and where the two
//! places of a copy overlap so that an item copied is read again, the loop goes as it was written.

use crate::quick::{HashMap, HashSet};

use crate::ast::{BinaryOp, UnaryOp};
use crate::choices::ways_on;
use crate::codegen::emit::{count_uses, for_each_use};
use crate::ir::{BasicBlock, BlockId, Instr, IrFn, IrTy, MathOp, MemSize, Terminator, VReg};
use crate::opt::{count_defs, instr_def_any, mem_size_bytes};

/// The bytes a turn of the wide loop takes.
const WIDE: usize = 32;

/// A loop that copies or clears: how a turn is tested, and what it does.
pub(crate) struct CopyLoop {
    header: BlockId,
    /// `index < limit` as the header asks it.
    test: Instr,
    index: VReg,
    limit: VReg,
    /// What works out the address stored to, and the one loaded from, from the index.
    to: Vec<Instr>,
    from: Option<Vec<Instr>>,
    width: usize,
}

/// Put a wide loop before each loop of `f` that copies or clears: whether there was any.
pub(crate) fn copy_loops(f: &mut IrFn) -> bool {
    let mut any = false;
    let mut at = 0;
    while at < f.blocks.len() {
        if let Some(found) = copy_loop_at(f, at) {
            at = widen(f, found) + 1;
            any = true;
        }
        at += 1;
    }
    any
}

/// The copying loop headed by block `h`: `h` asks `index < limit` and nothing more, and its one other
/// block loads an item and stores it, or stores a 0, and adds 1 to the index.
pub(crate) fn copy_loop_at(f: &IrFn, h: BlockId) -> Option<CopyLoop> {
    let header = &f.blocks[h];
    let Terminator::Branch { cond, then_bb: body, else_bb: after } = header.term else { return None };
    if body == h || after == body || after == h || !matches!(f.blocks[body].term, Terminator::Jump(t) if t == h) {
        return None;
    }
    let entered: Vec<BlockId> = f.blocks.iter().filter(|b| ways_on(&b.term).contains(&body)).map(|b| b.id).collect();
    if entered != [h] {
        return None;
    }
    let mut asks = header.instrs.iter().filter(|i| !i.is_mark());
    let test = asks.next()?.clone();
    let Instr::BinOp { dst, op: BinaryOp::Lt, lhs: index, rhs: limit, ty: IrTy::I64, .. } = test else { return None };
    if dst != cond || asks.next().is_some() {
        return None;
    }
    let turn: Vec<&Instr> = f.blocks[body].instrs.iter().filter(|i| !i.is_mark()).collect();
    if turn.len() > 12 {
        return None;
    }
    let written: HashSet<VReg> = turn.iter().filter_map(|i| instr_def_any(i)).collect();
    if written.contains(&limit) {
        return None;
    }
    let made_by = |v: VReg| turn.iter().position(|i| instr_def_any(i) == Some(v));
    // The index is written once, last of all that reads it, and with itself and 1.
    let next = made_by(index)?;
    let steps = match *turn[next] {
        Instr::AddImm { src, imm: 1, .. } => src == index,
        Instr::Copy { src, .. } => made_by(src).is_some_and(|k| matches!(*turn[k], Instr::AddImm { src, imm: 1, .. } if src == index)),
        _ => false,
    };
    if !steps || turn[next + 1..].iter().any(|i| instr_def_any(i).is_none() || reads(i, index)) {
        return None;
    }
    // What a turn leaves behind is the index and what it stored: a count kept beside it, or the last item,
    // is not kept by a turn of 32 bytes (BUG 482).
    let mut made: HashSet<VReg> = HashSet::default();
    for i in &turn {
        let mut kept = false;
        for_each_use(i, |u| kept |= u != index && written.contains(&u) && !made.contains(&u));
        if kept {
            return None;
        }
        made.extend(instr_def_any(i));
    }
    let mut read_after = false;
    for b in f.blocks.iter().filter(|b| b.id != body) {
        let mut note = |u: VReg| read_after |= u != index && written.contains(&u);
        b.instrs.iter().for_each(|i| for_each_use(i, &mut note));
        crate::codegen::emit::for_each_term_use(&b.term, &mut note);
    }
    if read_after {
        return None;
    }
    let (mut load, mut store) = (None, None);
    for (k, i) in turn.iter().enumerate() {
        match **i {
            Instr::Load { dst, addr, size, .. } if load.is_none() => load = Some((k, dst, addr, size)),
            Instr::Store { addr, val, size } if store.is_none() => store = Some((k, addr, val, size)),
            Instr::ConstInt { .. } | Instr::ConstFloat { .. } | Instr::Copy { .. } | Instr::AddImm { .. } | Instr::ShlImm { .. } | Instr::MulImm { .. } => {}
            Instr::BinOp { op: BinaryOp::Add, ty: IrTy::I64, .. } => {}
            _ => return None,
        }
    }
    let (at, to, val, size) = store?;
    if at > next {
        return None;
    }
    // The item stored is the one loaded, whole, or a 0 whose bits are all 0.
    let from = match load {
        Some((k, dst, addr, from_size)) if val == dst && from_size == size && k < at => Some(addr),
        None => {
            let zero = |i: &Instr| matches!(*i, Instr::ConstInt { val: 0, .. }) || matches!(*i, Instr::ConstFloat { val, .. } if val.to_bits() == 0);
            let made = f.blocks.iter().flat_map(|b| &b.instrs).filter(|i| instr_def_any(i) == Some(val)).collect::<Vec<_>>();
            if !matches!(made[..], [i] if zero(i)) {
                return None;
            }
            None
        }
        _ => return None,
    };
    let width = mem_size_bytes(size) as usize;
    // Each address is `index * width` and what does not change in the loop.
    let way = |addr: VReg| -> Option<Vec<Instr>> {
        let mut needs = vec![addr];
        let mut out: Vec<usize> = Vec::new();
        while let Some(v) = needs.pop() {
            if v == index {
                continue;
            }
            let Some(k) = made_by(v) else { continue };
            if matches!(turn[k], Instr::Load { .. }) || k > next {
                return None;
            }
            if !out.contains(&k) {
                out.push(k);
                for_each_use(turn[k], |u| needs.push(u));
            }
        }
        out.sort_unstable();
        let way: Vec<Instr> = out.into_iter().map(|k| turn[k].clone()).collect();
        (per_turn(&way, addr, index)? == width as i64).then_some(way)
    };
    Some(CopyLoop { header: h, test: test.clone(), index, limit, to: way(to)?, from: match from {
        Some(addr) => Some(way(addr)?),
        None => None,
    }, width })
}

fn reads(ins: &Instr, v: VReg) -> bool {
    let mut out = false;
    for_each_use(ins, |u| out |= u == v);
    out
}

/// How much `addr` grows when `index` grows by 1, worked out by `way`.
fn per_turn(way: &[Instr], addr: VReg, index: VReg) -> Option<i64> {
    let mut grows: HashMap<VReg, i64> = HashMap::from_iter([(index, 1)]);
    for ins in way {
        let of = |v: VReg| grows.get(&v).copied().unwrap_or(0);
        let (dst, by) = match *ins {
            Instr::ConstInt { dst, .. } | Instr::ConstFloat { dst, .. } => (dst, 0),
            Instr::Copy { dst, src } | Instr::AddImm { dst, src, .. } => (dst, of(src)),
            Instr::ShlImm { dst, src, shift } => (dst, of(src).checked_shl(shift as u32)?),
            Instr::MulImm { dst, src, imm } => (dst, of(src).checked_mul(imm as i64)?),
            Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, .. } => (dst, of(lhs).checked_add(of(rhs))?),
            _ => return None,
        };
        if grows.contains_key(&dst) {
            return None;
        }
        grows.insert(dst, by);
    }
    grows.get(&addr).copied()
}

/// Put the wide loop before `c`'s, and give where `c`'s header is then.
///
/// The way in asks first whether there is a turn to do at all, so that what is left counts up from
/// nothing as a number without a sign, and then whether the two places are far enough apart: an item
/// stored fewer than 32 bytes after where it is loaded from is loaded again, further on.
fn widen(f: &mut IrFn, c: CopyLoop) -> BlockId {
    let mut fresh = |ty: IrTy| {
        f.vreg_types.push(ty);
        f.vreg_types.len() - 1
    };
    let turns = (WIDE / c.width) as i64;
    let mut copy = |way: &[Instr]| -> (Vec<Instr>, VReg) {
        let mut names: HashMap<VReg, VReg> = HashMap::default();
        let mut out = Vec::new();
        let mut last = c.index;
        for ins in way {
            let mut ins = ins.clone();
            crate::opt::remap_uses(&mut ins, &|v| names.get(&v).copied().unwrap_or(v));
            let old = instr_def_any(&ins).expect("an address is made of values");
            last = fresh(IrTy::I64);
            names.insert(old, last);
            crate::opt::remap_def_and_slot(&mut ins, &|_| last, 0);
            out.push(ins);
        }
        (out, last)
    };
    let at = c.header;
    // Four blocks before the header, which moves on by them; a way out of them is by new numbers.
    let added = if c.from.is_some() { 4 } else { 3 };
    let header = at + added;
    let (asks, apart, wide, turn) = (at, at + 1, header - 2, header - 1);
    let mut blocks: Vec<BasicBlock> = Vec::new();

    let mut test = c.test.clone();
    let (to_now, to_at) = copy(&c.to);
    let from_now = c.from.as_ref().map(|w| copy(w));
    let (to_turn, to) = copy(&c.to);
    let from_turn = c.from.as_ref().map(|w| copy(w));
    let has_turn = fresh(IrTy::I64);
    crate::opt::remap_def_and_slot(&mut test, &|_| has_turn, 0);
    blocks.push(BasicBlock { id: asks, instrs: vec![test], term: Terminator::Branch { cond: has_turn, then_bb: apart, else_bb: header } });
    if let Some((from_now, from_at)) = from_now {
        let (distance, least, far) = (fresh(IrTy::I64), fresh(IrTy::I64), fresh(IrTy::I64));
        let mut instrs = to_now;
        instrs.extend(from_now);
        instrs.push(Instr::BinOp { dst: distance, op: BinaryOp::Sub, lhs: to_at, rhs: from_at, ty: IrTy::I64, signed: false });
        instrs.push(Instr::ConstInt { dst: least, val: WIDE as i64 });
        // Before it counts as far after it.
        instrs.push(Instr::BinOp { dst: far, op: BinaryOp::Ge, lhs: distance, rhs: least, ty: IrTy::I64, signed: false });
        blocks.push(BasicBlock { id: apart, instrs, term: Terminator::Branch { cond: far, then_bb: wide, else_bb: header } });
    }
    let (left, enough, more) = (fresh(IrTy::I64), fresh(IrTy::I64), fresh(IrTy::I64));
    blocks.push(BasicBlock {
        id: wide,
        instrs: vec![
            Instr::BinOp { dst: left, op: BinaryOp::Sub, lhs: c.limit, rhs: c.index, ty: IrTy::I64, signed: false },
            Instr::ConstInt { dst: enough, val: turns },
            Instr::BinOp { dst: more, op: BinaryOp::Ge, lhs: left, rhs: enough, ty: IrTy::I64, signed: false },
        ],
        term: Terminator::Branch { cond: more, then_bb: turn, else_bb: header },
    });
    let mut instrs = to_turn;
    match from_turn {
        Some((from_turn, from)) => {
            instrs.extend(from_turn);
            instrs.push(Instr::MemCopy { dst: to, src: from, size: WIDE, over: false, by_32: false });
        }
        None => instrs.push(Instr::MemZero { dst: to, size: WIDE }),
    }
    let next = fresh(IrTy::I64);
    instrs.push(Instr::AddImm { dst: next, src: c.index, imm: turns });
    instrs.push(Instr::Copy { dst: c.index, src: next });
    blocks.push(BasicBlock { id: turn, instrs, term: Terminator::Jump(wide) });

    let body = match f.blocks[at].term {
        Terminator::Branch { then_bb, .. } => then_bb,
        _ => unreachable!("a loop's header asks"),
    };
    put_before(f, vec![Before { header: at, inside: vec![body], blocks }]);
    header
}

/// Added to the number a block of the function had, where a block put before a loop goes there.
pub(crate) const OUTSIDE: usize = 1 << 40;

/// Blocks to go before a loop, numbered from its header's number on.
pub(crate) struct Before {
    pub header: BlockId,
    /// The loop's own blocks but the header.
    pub inside: Vec<BlockId>,
    pub blocks: Vec<BasicBlock>,
}

/// Put blocks before each of these loops, which are in the order of their headers. A header and what is
/// after it move up by as many, and whatever came to the loop comes to the first of them, but for the
/// loop's own blocks.
pub(crate) fn put_before(f: &mut IrFn, all: Vec<Before>) {
    // Where each block is then, and for a header where the blocks before it begin.
    let mut added = 0;
    let mut first: HashMap<BlockId, BlockId> = HashMap::default();
    let mut loops = all.iter().peekable();
    let place: Vec<BlockId> = (0..f.blocks.len())
        .map(|b| {
            if let Some(l) = loops.next_if(|l| l.header == b) {
                first.insert(b, b + added);
                added += l.blocks.len();
            }
            b + added
        })
        .collect();
    let own: HashMap<BlockId, BlockId> = all.iter().flat_map(|l| l.inside.iter().map(|&b| (b, l.header))).collect();
    for b in &mut f.blocks {
        let within = own.get(&b.id);
        ways_mut(&mut b.term, |t| *t = first.get(t).copied().filter(|_| within != Some(t)).unwrap_or(place[*t]));
    }
    let mut out = Vec::with_capacity(f.blocks.len() + added);
    let mut all = all.into_iter().peekable();
    for (id, b) in std::mem::take(&mut f.blocks).into_iter().enumerate() {
        if let Some(l) = all.next_if(|l| l.header == id) {
            let by = first[&id] - id;
            out.extend(l.blocks.into_iter().map(|mut b| {
                ways_mut(&mut b.term, |t| {
                    *t = match t.checked_sub(OUTSIDE) {
                        Some(t) => first.get(&t).copied().unwrap_or(place[t]),
                        None => *t + by,
                    }
                });
                b
            }));
        }
        out.push(b);
    }
    f.blocks = out;
    for (i, b) in f.blocks.iter_mut().enumerate() {
        b.id = i;
    }
}

fn ways_mut(term: &mut Terminator, mut go: impl FnMut(&mut BlockId)) {
    match term {
        Terminator::Jump(t) => go(t),
        Terminator::Branch { then_bb, else_bb, .. } => {
            go(then_bb);
            go(else_bb);
        }
        _ => {}
    }
}

/// The address `v` names as another and a distance from it.
fn from_root(made: &HashMap<VReg, (VReg, i64)>, v: VReg) -> (VReg, i64) {
    let (mut v, mut off) = (v, 0i64);
    for _ in 0..8 {
        let Some(&(of, by)) = made.get(&v) else { break };
        v = of;
        off = off.wrapping_add(by);
    }
    (v, off)
}

/// Make one load or store of those that go byte after byte.
pub(crate) fn join_bytes(f: &mut IrFn) {
    let defs = count_defs(f);
    let uses = count_uses(f);
    let mut made: HashMap<VReg, (VReg, i64)> = HashMap::default();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::AddImm { dst, src, imm } = *ins
            && defs[dst] == 1
            && defs[src] == 1
        {
            made.insert(dst, (src, imm));
        }
    }
    let mut types = std::mem::take(&mut f.vreg_types);
    for b in &mut f.blocks {
        join_loads(&mut b.instrs, &defs, &uses, &made, &mut types);
        join_stores(&mut b.instrs, &defs, &made, &mut types);
    }
    f.vreg_types = types;
}

/// Whether memory may be written by `ins`.
pub(crate) fn writes_memory(ins: &Instr) -> bool {
    matches!(
        ins,
        Instr::Store { .. }
            | Instr::WideStore { .. }
            | Instr::StoreWhere { .. }
            | Instr::MemCopy { .. }
            | Instr::MemZero { .. }
            | Instr::Call { .. }
            | Instr::CallExtern { .. }
            | Instr::CallIndirect { .. }
            | Instr::Intrinsic { .. }
    )
}

fn whole(bytes: usize) -> Option<MemSize> {
    Some(match bytes {
        2 => MemSize::B2,
        4 => MemSize::B4,
        8 => MemSize::B8,
        _ => return None,
    })
}

/// `p[0] | p[1] << 8 | p[2] << 16 | p[3] << 24`, joined by `|`, `+` or `^`, as one load; with the
/// highest byte first, as one and its bytes turned round. In any order, two and two or one after another.
fn join_loads(instrs: &mut Vec<Instr>, defs: &[usize], uses: &[usize], made: &HashMap<VReg, (VReg, i64)>, types: &mut Vec<IrTy>) {
    if instrs.iter().filter(|i| matches!(i, Instr::Load { size: MemSize::B1 | MemSize::B2 | MemSize::B4, signed: false, .. })).count() < 2 {
        return;
    }
    let at: HashMap<VReg, usize> = instrs.iter().enumerate().filter_map(|(k, i)| instr_def_any(i).map(|d| (d, k))).filter(|(d, _)| defs[*d] == 1).collect();
    let joins = |i: &Instr| matches!(i, Instr::BinOp { op: BinaryOp::BitOr | BinaryOp::Add | BinaryOp::BitXor, ty: IrTy::I64, .. });
    let mut gone: HashSet<usize> = HashSet::default();
    // What goes before the instruction at a place.
    let mut before: HashMap<usize, Instr> = HashMap::default();
    for k in (0..instrs.len()).rev() {
        // (What was made here already is not in `defs`.)
        let Some(top) = instr_def_any(&instrs[k]).filter(|d| defs.get(*d) == Some(&1)) else { continue };
        if !joins(&instrs[k]) || gone.contains(&k) {
            continue;
        }
        // The parts joined: each a load, and how far up it is moved.
        let mut parts: Vec<(usize, u32)> = Vec::new();
        let mut on_the_way: Vec<usize> = Vec::new();
        let mut left: Vec<(VReg, u32)> = Vec::new();
        for_each_use(&instrs[k], |u| left.push((u, 0)));
        let mut fine = true;
        while let Some((v, up)) = left.pop() {
            let Some(&p) = at.get(&v).filter(|&&p| p < k && uses[v] == 1) else {
                fine = false;
                break;
            };
            match instrs[p] {
                // (What is joined and then moved up is each of it moved up.)
                Instr::ShlImm { src, shift, .. } => {
                    on_the_way.push(p);
                    left.push((src, up + shift as u32));
                }
                Instr::Load { size: MemSize::B1 | MemSize::B2 | MemSize::B4, signed: false, .. } => parts.push((p, up)),
                // A load cut to the width it already has.
                Instr::Trunc { src, signed: false, size, .. }
                    if matches!(at.get(&src).map(|&q| &instrs[q]), Some(Instr::Load { size: of, signed: false, .. }) if mem_size_bytes(*of) <= mem_size_bytes(size)) =>
                {
                    on_the_way.push(p);
                    left.push((src, up));
                }
                _ if joins(&instrs[p]) => {
                    on_the_way.push(p);
                    for_each_use(&instrs[p], |u| left.push((u, up)));
                }
                _ => {
                    fine = false;
                    break;
                }
            }
        }
        if !fine || parts.len() < 2 {
            continue;
        }
        parts.sort_by_key(|p| p.1);
        // Each starts where the one before it ends, in memory and in the number.
        let place = |p: usize| {
            let Instr::Load { addr, size, .. } = instrs[p] else { unreachable!("a part is a load") };
            let (root, off) = from_root(made, addr);
            (root, off, mem_size_bytes(size))
        };
        let (root, first, _) = place(parts[0].0);
        let mut bytes = 0;
        for &(p, up) in &parts {
            let (r, off, n) = place(p);
            if r != root || off != first + bytes || up as i64 != bytes * 8 {
                bytes = 0;
                break;
            }
            bytes += n;
        }
        // Or each a byte before it in memory.
        let turned = bytes == 0 && parts.iter().enumerate().all(|(i, &(p, up))| place(p) == (root, first - i as i64, 1) && up as usize == i * 8);
        if turned {
            bytes = parts.len() as i64;
        }
        let Some(size) = whole(bytes as usize) else { continue };
        let (lo, hi) = (parts.iter().map(|p| p.0).min().expect("parts"), parts.iter().map(|p| p.0).max().expect("parts"));
        if instrs[lo..hi].iter().any(writes_memory) {
            continue;
        }
        // Where the last was, when every address it goes by has been made.
        let lowest = if turned { parts[parts.len() - 1].0 } else { parts[0].0 };
        let Instr::Load { addr, .. } = instrs[lowest] else { unreachable!("a part is a load") };
        if turned {
            // All eight are turned round, and fewer are then at the top.
            let mut fresh = || {
                types.push(IrTy::I64);
                types.len() - 1
            };
            let (read, round) = (fresh(), if bytes == 8 { top } else { fresh() });
            let swap = Instr::Math { dst: round, op: MathOp::Swap, args: [read; 3], ty: IrTy::I64 };
            instrs[hi] = Instr::Load { dst: read, addr, size, signed: false };
            if bytes == 8 {
                instrs[k] = swap;
            } else {
                before.insert(k, swap);
                instrs[k] = Instr::ShrImm { dst: top, src: round, shift: 64 - 8 * bytes as u8, signed: false };
            }
        } else {
            instrs[hi] = Instr::Load { dst: top, addr, size, signed: false };
            gone.insert(k);
        }
        gone.extend(on_the_way);
        gone.extend(parts.iter().map(|p| p.0).filter(|p| *p != hi));
    }
    if gone.is_empty() {
        return;
    }
    let old = std::mem::take(instrs);
    for (k, ins) in old.into_iter().enumerate().filter(|(k, _)| !gone.contains(k)) {
        instrs.extend(before.remove(&k));
        instrs.push(ins);
    }
}

/// Put the high half of a product and its low half next to each other, where a block works out both:
/// one instruction gives the two (`low_half`).
pub(crate) fn pair_products(f: &mut IrFn) {
    let defs = count_defs(f);
    for b in &mut f.blocks {
        let mut k = 0;
        while k < b.instrs.len() {
            if let Instr::Math { dst: high, op: MathOp::MulHigh | MathOp::MulHighSigned, args: [x, y, _], .. } = b.instrs[k]
                && [high, x, y].iter().all(|&v| defs[v] == 1)
                && let Some(at) = b.instrs.iter().position(|i| is_product(i, x, y) && instr_def_any(i).is_some_and(|d| defs[d] == 1))
            {
                // The later of the two comes up to the other, both being made of the same.
                if at > k {
                    let low = b.instrs.remove(at);
                    b.instrs.insert(k + 1, low);
                    k += 1;
                } else {
                    let high = b.instrs.remove(k);
                    b.instrs.insert(at, high);
                }
            }
            k += 1;
        }
    }
}

fn is_product(i: &Instr, x: VReg, y: VReg) -> bool {
    matches!(*i, Instr::BinOp { op: BinaryOp::Mul, lhs, rhs, ty: IrTy::I64, .. } if (lhs, rhs) == (x, y) || (lhs, rhs) == (y, x))
}

/// The low half of the product whose high half is worked out at `k`, where it is what comes next, and
/// where that is.
pub(crate) fn low_half(instrs: &[Instr], k: usize) -> Option<(usize, VReg)> {
    let Instr::Math { op: MathOp::MulHigh | MathOp::MulHighSigned, args: [x, y, _], .. } = instrs[k] else { return None };
    let at = k + 1 + instrs[k + 1..].iter().position(|i| !i.is_mark())?;
    Some(at).filter(|&at| is_product(&instrs[at], x, y)).and_then(|at| Some((at, instr_def_any(&instrs[at])?)))
}

/// Take out what cuts a number to a width it has already, and what cuts one just to be stored in as
/// many bytes or fewer, put in the items of a row that have as many, or cut again.
pub(crate) fn drop_cuts(f: &mut IrFn) {
    let defs = count_defs(f);
    // How many of its low bits a value with one definition may have set; the rest are 0.
    let mut width: Vec<u32> = vec![64; f.vreg_types.len()];
    let mut cut: HashMap<VReg, (VReg, u32)> = HashMap::default();
    let mut any = false;
    for ins in f.blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        match ins {
            Instr::Store { val, size: size @ (MemSize::B1 | MemSize::B2 | MemSize::B4), .. } => {
                while let Some(&(src, bits)) = cut.get(val)
                    && mem_size_bytes(*size) as u32 * 8 <= bits
                {
                    *val = src;
                    any = true;
                }
            }
            // Of a number put in every item of a row only the item's own bits are read.
            Instr::Splat { src, ty: IrTy::Wide { of, .. }, .. } if !of.is_float() => {
                while let Some(&(from, bits)) = cut.get(src)
                    && of.bytes() as u32 * 8 <= bits
                {
                    *src = from;
                    any = true;
                }
            }
            Instr::Trunc { dst, src, size, signed } => {
                let bits = mem_size_bytes(*size) as u32 * 8;
                while let Some(&(of, had)) = cut.get(src)
                    && bits <= had
                {
                    *src = of;
                    any = true;
                }
                if defs[*src] == 1 && width[*src] <= bits - *signed as u32 {
                    *ins = Instr::Copy { dst: *dst, src: *src };
                    any = true;
                } else if defs[*dst] == 1 && defs[*src] == 1 {
                    cut.insert(*dst, (*src, bits));
                }
            }
            _ => {}
        }
        let Some(d) = instr_def_any(ins).filter(|d| defs[*d] == 1 && f.vreg_types[*d] == IrTy::I64) else { continue };
        let of = |v: VReg| width[v];
        width[d] = match *ins {
            Instr::ConstInt { val, .. } => 64 - val.leading_zeros(),
            Instr::Copy { src, .. } => of(src),
            Instr::Load { size, signed: false, .. } | Instr::Taken { size, .. } => mem_size_bytes(size) as u32 * 8,
            Instr::Trunc { src, size, signed: false, .. } => of(src).min(mem_size_bytes(size) as u32 * 8),
            Instr::ShlImm { src, shift, .. } => (of(src) + shift as u32).min(64),
            Instr::ShrImm { src, shift, signed, .. } if !signed || of(src) < 64 => of(src).saturating_sub(shift as u32),
            Instr::DivImm { src, signed, rem: false, .. } if !signed => of(src),
            Instr::UnOp { op: UnaryOp::Not, .. } => 1,
            Instr::Math { op: MathOp::Popcnt | MathOp::Ctz | MathOp::Clz, .. } => 7,
            Instr::Math { op: MathOp::Bits, ty: IrTy::F32, .. } => 32,
            // A bit for each item, and for what else the register has room for, which is anything.
            Instr::Math { op: MathOp::Mask, ty: IrTy::Wide { of, n }, .. } | Instr::WideMask { ty: IrTy::Wide { of, n }, .. } => (n as u32).max(16 / of.bytes() as u32),
            Instr::Math { op: MathOp::Mask, .. } => 8,
            Instr::Math { op, .. } if op.asks() => 1,
            Instr::Select { yes, no, .. } => of(yes).max(of(no)),
            Instr::BinOp { op, .. } if crate::choices::is_comparison(op) => 1,
            Instr::BinOp { op: BinaryOp::Rotl32 | BinaryOp::Rotr32, .. } => 32,
            Instr::BinOp { op, lhs, rhs, ty: IrTy::I64, .. } => match op {
                BinaryOp::BitAnd => of(lhs).min(of(rhs)),
                BinaryOp::BitOr | BinaryOp::BitXor => of(lhs).max(of(rhs)),
                BinaryOp::Add => (of(lhs).max(of(rhs)) + 1).min(64),
                BinaryOp::Mul => (of(lhs) + of(rhs)).min(64),
                _ => 64,
            },
            _ => 64,
        };
    }
    if any {
        crate::opt::forward_copies(f, &defs);
        crate::opt::dce_fn(f);
    }
}

/// Take out what cuts a number whose high bits nobody reads. In a sum of 32-bit numbers each addition is cut
/// and only the last cut is seen, since what is above bit 31 never comes down: neither in a sum, a difference
/// or a product, nor bit by bit, nor in what is stored in four bytes, turned round as 32 bits, or cut again.
/// So it goes backwards from who reads, also round a loop; `drop_cuts` asks what a number holds already.
pub(crate) fn drop_unread_cuts(f: &mut IrFn) {
    if !f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::Trunc { .. })) {
        return;
    }
    // How many of its low bits somebody reads. It only grows, from none, until nothing asks for more.
    let mut read: Vec<u32> = vec![0; f.vreg_types.len()];
    for b in &f.blocks {
        match &b.term {
            Terminator::None | Terminator::Jump(_) | Terminator::Ret(None) => {}
            Terminator::Branch { cond: v, .. } | Terminator::Ret(Some((v, _))) | Terminator::Switch { val: v, .. } => read[*v] = 64,
            Terminator::TailCall { target, args } => {
                args.iter().for_each(|a| read[a.0] = 64);
                if let crate::ir::TailTarget::Indirect(v) = target {
                    read[*v] = 64;
                }
            }
        }
    }
    loop {
        let mut more = false;
        for ins in f.blocks.iter().rev().flat_map(|b| b.instrs.iter().rev()) {
            let of = instr_def_any(ins).map_or(64, |d| read[d]);
            let mut ask = |v: VReg, bits: u32| {
                if read[v] < bits {
                    read[v] = bits;
                    more = true;
                }
            };
            match *ins {
                Instr::Store { addr, val, size } => {
                    ask(addr, 64);
                    ask(val, mem_size_bytes(size) as u32 * 8);
                }
                Instr::Trunc { src, size, .. } => ask(src, of.min(mem_size_bytes(size) as u32 * 8)),
                Instr::Copy { src, .. } | Instr::AddImm { src, .. } | Instr::MulImm { src, .. } => ask(src, of),
                Instr::ShlImm { src, shift, .. } => ask(src, of.saturating_sub(shift as u32)),
                Instr::ShrImm { src, shift, .. } if of > 0 => ask(src, (of + shift as u32).min(64)),
                Instr::ShrImm { .. } => {}
                Instr::UnOp { op: UnaryOp::BitNot | UnaryOp::Neg, src, ty: IrTy::I64, .. } => ask(src, of),
                Instr::BinOp { op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor, lhs, rhs, ty: IrTy::I64, .. } => {
                    ask(lhs, of);
                    ask(rhs, of);
                }
                Instr::BinOp { op: BinaryOp::Shl, lhs, rhs, ty: IrTy::I64, .. } => {
                    ask(lhs, of);
                    ask(rhs, 64);
                }
                Instr::BinOp { op: BinaryOp::Rotl32 | BinaryOp::Rotr32, lhs, rhs, .. } => {
                    ask(lhs, 32);
                    ask(rhs, 64);
                }
                _ => for_each_use(ins, |v| ask(v, 64)),
            }
        }
        if !more {
            break;
        }
    }
    let mut any = false;
    for ins in f.blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        if let Instr::Trunc { dst, src, size, .. } = *ins
            && read[dst] <= mem_size_bytes(size) as u32 * 8
        {
            *ins = Instr::Copy { dst, src };
            any = true;
        }
    }
    if any {
        let defs = count_defs(f);
        crate::opt::forward_copies(f, &defs);
        crate::opt::dce_fn(f);
    }
}

/// What a store puts there: bits of a number from some place up, or a constant.
#[derive(Clone, Copy, PartialEq)]
enum Put {
    Of(VReg, u32),
    Constant(i64),
}

/// `p[0] = v; p[1] = v >> 8; ...` as one store, or with the highest byte first as one of the bytes
/// turned round, and constants next to one another as one.
fn join_stores(instrs: &mut Vec<Instr>, defs: &[usize], made: &HashMap<VReg, (VReg, i64)>, types: &mut Vec<IrTy>) {
    if instrs.iter().filter(|i| matches!(i, Instr::Store { size: MemSize::B1 | MemSize::B2 | MemSize::B4, .. })).count() < 2 {
        return;
    }
    // What was made here, or for the loads before, is not in `defs`, and is joined no further.
    let once = |v: VReg| defs.get(v) == Some(&1);
    let mut constants: HashMap<VReg, i64> = HashMap::default();
    // A value that is another from some bit up, as far as so many bits of it.
    let mut part: HashMap<VReg, (VReg, u32, u32)> = HashMap::default();
    for ins in instrs.iter() {
        let Some(d) = instr_def_any(ins).filter(|d| once(*d)) else { continue };
        match *ins {
            Instr::ConstInt { val, .. } => {
                constants.insert(d, val);
            }
            Instr::ShrImm { src, shift, .. } if once(src) => {
                part.insert(d, (src, shift as u32, 64 - shift as u32));
            }
            Instr::Trunc { src, size, .. } if once(src) => {
                part.insert(d, (src, 0, mem_size_bytes(size) as u32 * 8));
            }
            _ => {}
        }
    }
    let put_of = |val: VReg, bits: u32| -> Put {
        if let Some(&c) = constants.get(&val) {
            return Put::Constant(c);
        }
        let (mut v, mut up) = (val, 0);
        while let Some(&(src, shift, has)) = part.get(&v)
            && up + bits <= has
        {
            v = src;
            up += shift;
        }
        Put::Of(v, up)
    };
    let mut k = 0;
    while k < instrs.len() {
        let store = |i: &Instr| -> Option<(VReg, i64, i64, Put)> {
            let Instr::Store { addr, val, size: size @ (MemSize::B1 | MemSize::B2 | MemSize::B4) } = *i else { return None };
            let (root, off) = from_root(made, addr);
            let n = mem_size_bytes(size);
            (once(val) && types[val] == IrTy::I64).then(|| (root, off, n, put_of(val, n as u32 * 8)))
        };
        let Some((root, first, n, put)) = store(&instrs[k]) else {
            k += 1;
            continue;
        };
        // Those that follow with nothing between that reads or writes memory, upwards.
        let mut run = vec![(k, n, put)];
        let mut bytes = n;
        let mut ways = Vec::new();
        // The highest byte first: each is eight bits further down than the one before.
        let mut down = false;
        for (j, ins) in instrs.iter().enumerate().skip(k + 1) {
            if let Some((r, off, n, p)) = store(ins) {
                if let (1, 1, Put::Of(v, from), Put::Of(w, up)) = (n, bytes, put, p) {
                    down = v == w && from == up + 8;
                }
                let follows = match (put, p) {
                    (Put::Constant(_), Put::Constant(_)) => true,
                    (Put::Of(v, from), Put::Of(w, up)) if down => v == w && n == 1 && from as i64 == up as i64 + bytes * 8,
                    (Put::Of(v, from), Put::Of(w, up)) => v == w && up as i64 == from as i64 + bytes * 8,
                    _ => false,
                };
                if r != root || off != first + bytes || !follows || bytes + n > 8 {
                    break;
                }
                run.push((j, n, p));
                bytes += n;
                if whole(bytes as usize).is_some() && (!down || matches!(p, Put::Of(_, 0))) {
                    ways.push((run.len(), bytes));
                }
            } else if writes_memory(ins) || matches!(ins, Instr::Load { .. }) {
                break;
            }
        }
        // The longest that can be written by one store.
        let joined = ways.into_iter().rev().find_map(|(count, bytes)| {
            let value = match put {
                Put::Of(v, _) if down => Ok(v),
                Put::Of(v, 0) => Ok(v),
                Put::Of(..) => return None,
                Put::Constant(_) => {
                    let mut all = 0u64;
                    let mut at = 0;
                    for &(_, n, p) in &run[..count] {
                        let Put::Constant(c) = p else { unreachable!("constants together") };
                        all |= (c as u64 & (u64::MAX >> (64 - n * 8))) << (at * 8);
                        at += n;
                    }
                    // Eight bytes are written by one store only where the constant fits in it.
                    if bytes == 8 && i32::try_from(all as i64).is_err() {
                        return None;
                    }
                    Err(if bytes == 4 { all as u32 as i32 as i64 } else { all as i64 })
                }
            };
            Some((count, whole(bytes as usize)?, value))
        });
        let Some((count, size, value)) = joined else {
            k += 1;
            continue;
        };
        // Where the last was: every value stored has been made there, and the first's address.
        let Instr::Store { addr, .. } = instrs[k] else { unreachable!("a store") };
        let last = run[count - 1].0;
        let gone: Vec<usize> = run[..count].iter().map(|r| r.0).collect();
        let mut put_there = Vec::new();
        let val = value.unwrap_or_else(|val| {
            types.push(IrTy::I64);
            let dst = types.len() - 1;
            put_there.push(Instr::ConstInt { dst, val });
            dst
        });
        let val = if down {
            let bytes = mem_size_bytes(size) as u8;
            let mut fresh = || {
                types.push(IrTy::I64);
                types.len() - 1
            };
            let round = fresh();
            put_there.push(Instr::Math { dst: round, op: MathOp::Swap, args: [val; 3], ty: IrTy::I64 });
            if bytes == 8 {
                round
            } else {
                let top = fresh();
                put_there.push(Instr::ShrImm { dst: top, src: round, shift: 64 - 8 * bytes, signed: false });
                top
            }
        } else {
            val
        };
        put_there.push(Instr::Store { addr, val, size });
        let mut out = Vec::with_capacity(instrs.len());
        for (j, ins) in std::mem::take(instrs).into_iter().enumerate() {
            if j == last {
                out.append(&mut put_there);
            } else if !gone.contains(&j) {
                out.push(ins);
            }
        }
        *instrs = out;
    }
}
