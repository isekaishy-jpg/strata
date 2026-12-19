//! Register assignment for the x86-64 emitter.
//!
//! `assign_registers` decides which values live in registers. It works from exact
//! lifetimes: two values conflict only if one is written while the other is still needed.
//!
//! Every finished assignment is then checked by `check_assignment`, which uses none of
//! that analysis, so a mistake in it cannot hide itself.

use crate::ast::{BinaryOp, UnaryOp};
use crate::builtins::Intrinsic;
use crate::codegen::emit::{
    ALLOC_REGS, ALLOC_XMMS, INLINE_BLOCK_BYTES, Loc, for_each_term_use, for_each_use, instr_def,
};
use crate::codegen::x86_64::{Reg, Xmm};
use crate::ir::{BasicBlock, BlockId, Instr, IrFn, IrTy, Terminator, VReg};
use std::collections::HashMap;

// ------------------------------------------------------------------ registers

/// Registers a call does not preserve, which values may still be kept in. A value may use
/// one only if it is never needed after a call that happens while it is live, and never
/// live at an instruction that uses that register as working space.
///
/// The argument registers come last, so a value with no reason to be in one leaves them
/// free. RAX and R11 are not here: the emitter keeps them as working space.
pub(super) const VOLATILE_REGS: [Reg; 5] = [Reg::R10, Reg::R9, Reg::R8, Reg::Rdx, Reg::Rcx];

/// The registers the first four integer arguments are passed in, in order.
const ARGUMENT_REGS: [Reg; 4] = [Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9];
pub(super) const VOLATILE_XMMS: [Xmm; 2] = [Xmm::Xmm4, Xmm::Xmm5];

/// A set of the registers in `VOLATILE_REGS`, one bit each in the same order.
type VolatileSet = u8;
const R10: VolatileSet = 1 << 0;
// R9 is bit 1; nothing uses it as working space.
const R8: VolatileSet = 1 << 2;
const RDX: VolatileSet = 1 << 3;
const RCX: VolatileSet = 1 << 4;
const EVERY_VOLATILE: VolatileSet = 0xFF;

fn is_call(ins: &Instr) -> bool {
    matches!(ins, Instr::Call { .. } | Instr::CallExtern { .. } | Instr::CallIndirect { .. })
}

/// The volatile registers the emitter overwrites while it carries out an instruction,
/// possibly before it has read every operand. No operand of the instruction, no result of
/// it, and no value needed after it may be kept in one of them.
///
/// Calls are not listed. Their arguments are moved into place in an order that loses none
/// of them, whichever registers they start in.
fn working_registers(ins: &Instr) -> VolatileSet {
    match ins {
        // Block copies and fills walk a pointer in R10. Long ones also count in RCX.
        Instr::MemCopy { size, .. } | Instr::MemZero { size, .. } => {
            if *size > INLINE_BLOCK_BYTES {
                R10 | RCX
            } else {
                R10
            }
        }
        // Vector operations take their three pointers in RCX, RDX and R8.
        Instr::Intrinsic { op: Intrinsic::Simd(_), .. } => RCX | RDX | R8,
        // `cpuid` writes EAX to EDX (RBX is put back) and addresses its record through R8;
        // `xgetbv` takes ECX and both give EDX.
        Instr::Intrinsic { op: Intrinsic::Cpuid, .. } => RCX | RDX | R8,
        Instr::Intrinsic { op: Intrinsic::Xcr0, .. } => RCX | RDX,
        Instr::Intrinsic { op: Intrinsic::Cycles, .. } => RDX,
        // A shift or rotation by a variable amount takes the amount in CL.
        Instr::BinOp {
            op:
                BinaryOp::Shl
                | BinaryOp::Shr
                | BinaryOp::Rotl64
                | BinaryOp::Rotr64
                | BinaryOp::Rotl32
                | BinaryOp::Rotr32,
            ty: IrTy::I64,
            ..
        } => RCX,
        // Division writes the remainder to RDX.
        Instr::BinOp { op: BinaryOp::Div | BinaryOp::Mod, ty: IrTy::I64, .. } => RDX,
        // So does a division by a constant, which multiplies into RDX:RAX.
        Instr::DivImm { .. } => RDX,
        // Counting leading zeros keeps an intermediate in RDX.
        Instr::UnOp { op: UnaryOp::Clz, .. } => RDX,
        // Atomics take their address in RCX and a second value in RDX or R8.
        Instr::Intrinsic {
            op:
                Intrinsic::AtomicLoad { .. }
                | Intrinsic::AtomicStore { .. }
                | Intrinsic::AtomicXchg { .. }
                | Intrinsic::AtomicCas { .. }
                | Intrinsic::AtomicFetch { .. },
            ..
        } => RCX | RDX | R8,
        _ => 0,
    }
}

/// True if the emitter may write an instruction's result before it has read every
/// operand, so the result must not share a register with any of them.
///
/// No instruction needs this today. The list is spelled out, with no catch-all, so that
/// adding an instruction means deciding which group it belongs to.
fn result_excludes_operands(ins: &Instr) -> bool {
    match ins {
        // Nothing to read.
        Instr::Pos { .. }
        | Instr::ConstInt { .. }
        | Instr::ConstFloat { .. }
        | Instr::StringAddr { .. }
        | Instr::GlobalAddr { .. }
        | Instr::FnAddr { .. }
        | Instr::ExternAddr { .. }
        | Instr::SlotAddr { .. } => false,
        // No result.
        Instr::Store { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } => false,
        // One operand, read into the result register and changed there, or read by the
        // single machine instruction that also writes the result.
        Instr::Copy { .. }
        | Instr::Load { .. }
        | Instr::AddImm { .. }
        | Instr::MulImm { .. }
        | Instr::DivImm { .. }
        | Instr::ShlImm { .. }
        | Instr::ShrImm { .. }
        | Instr::UnOp { .. }
        | Instr::IntToFloat { .. }
        | Instr::FloatToInt { .. }
        | Instr::FloatCast { .. }
        | Instr::Trunc { .. } => false,
        // Two operands: the emitter checks which of them the result register holds and
        // orders its reads and writes to suit.
        Instr::BinOp { .. } => false,
        // The result arrives in RAX or XMM0 and is moved out last.
        Instr::Call { .. }
        | Instr::CallExtern { .. }
        | Instr::CallIndirect { .. }
        // An intrinsic's operands are read into fixed registers before it runs, and its
        // result, if any, arrives in RAX and is moved out last.
        | Instr::Intrinsic { .. } => false,
    }
}

/// The operand of an instruction that the emitter can write into the instruction itself
/// when it is a small constant, so that the constant needs no register.
fn immediate_operand(ins: &Instr) -> Option<VReg> {
    match *ins {
        // A store writes a small constant straight into memory.
        Instr::Store { addr, val, size } if addr != val && !matches!(size, crate::ir::MemSize::F32 | crate::ir::MemSize::F64) => Some(val),
        Instr::BinOp { op, lhs, rhs, ty: IrTy::I64, .. }
            if lhs != rhs
                && matches!(
                    op,
                    BinaryOp::Add
                        | BinaryOp::Sub
                        | BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                        // A rotation's amount is taken modulo the width, which its low byte
                        // keeps whatever the constant.
                        | BinaryOp::Rotl64
                        | BinaryOp::Rotr64
                        | BinaryOp::Rotl32
                        | BinaryOp::Rotr32
                ) =>
        {
            Some(rhs)
        }
        _ => None,
    }
}

// ------------------------------------------------------------------ value sets

/// A set of values with constant-time insert, remove and test, whose members are listed in
/// time proportional to how many there are, not to how many values the function has. The
/// walk through a block keeps what is live in one, so a long function costs time in
/// proportion to its length.
struct SparseSet {
    dense: Vec<VReg>,
    pos: Vec<u32>,
    /// The same set a bit to a value, for taking the whole of it into a row of conflicts.
    bits: Vec<u64>,
}

impl SparseSet {
    fn new(n: usize) -> Self {
        SparseSet { dense: Vec::new(), pos: vec![u32::MAX; n], bits: vec![0; n.div_ceil(64)] }
    }
    fn has(&self, v: VReg) -> bool {
        self.pos[v] != u32::MAX
    }
    fn insert(&mut self, v: VReg) {
        if self.pos[v] == u32::MAX {
            self.pos[v] = self.dense.len() as u32;
            self.dense.push(v);
            self.bits[v / 64] |= 1 << (v % 64);
        }
    }
    fn remove(&mut self, v: VReg) {
        let p = self.pos[v];
        if p != u32::MAX {
            let last = *self.dense.last().unwrap();
            self.dense[p as usize] = last;
            self.pos[last] = p;
            self.dense.pop();
            self.pos[v] = u32::MAX;
            self.bits[v / 64] &= !(1 << (v % 64));
        }
    }
    fn clear(&mut self) {
        for &v in &self.dense {
            self.pos[v] = u32::MAX;
            self.bits[v / 64] = 0;
        }
        self.dense.clear();
    }
    fn members(&self) -> Vec<VReg> {
        self.dense.clone()
    }
}

/// A set of values, one bit each.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ValueSet {
    words: Vec<u64>,
}

impl ValueSet {
    pub(super) fn new(values: usize) -> Self {
        ValueSet { words: vec![0; values / 64 + 1] }
    }

    pub(super) fn insert(&mut self, v: VReg) {
        self.words[v / 64] |= 1 << (v % 64);
    }

    pub(super) fn remove(&mut self, v: VReg) {
        self.words[v / 64] &= !(1 << (v % 64));
    }

    pub(super) fn has(&self, v: VReg) -> bool {
        self.words[v / 64] >> (v % 64) & 1 == 1
    }

    pub(super) fn union_with(&mut self, other: &ValueSet) {
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a |= *b;
        }
    }

    /// The values in the set, in increasing order.
    pub(super) fn members(&self) -> Vec<VReg> {
        let mut out = Vec::new();
        for (w, &word) in self.words.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                out.push(w * 64 + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
        out
    }
}

/// For each block, in layout order, the blocks control can pass to next.
fn successors(f: &IrFn) -> Vec<Vec<usize>> {
    let max_id = f.blocks.iter().map(|b| b.id).max().unwrap_or(0);
    let mut index_of = vec![0usize; max_id + 1];
    for (i, b) in f.blocks.iter().enumerate() {
        index_of[b.id] = i;
    }
    f.blocks
        .iter()
        .map(|b| match b.term {
            Terminator::Jump(t) => vec![index_of[t]],
            Terminator::Branch { then_bb, else_bb, .. } => vec![index_of[then_bb], index_of[else_bb]],
            Terminator::Switch { ref targets, default, .. } => {
                let mut out: Vec<usize> = targets.iter().chain([&default]).map(|&t| index_of[t]).collect();
                out.sort_unstable();
                out.dedup();
                out
            }
            Terminator::None | Terminator::Ret(_) | Terminator::TailCall { .. } => Vec::new(),
        })
        .collect()
}

// ------------------------------------------------------------------ assignment

/// For each value, the values it may not share a place with.
///
/// A table of bits, a row for each value, while that is small enough to hold: a function that
/// keeps thousands of values live at once has a conflict for nearly every pair of them, and as
/// lists those were hundreds of megabytes, sorted list by list (BUG 338). A function with more
/// values than the table is allowed keeps lists.
pub(super) struct Conflicts {
    /// Words to a row of `bits`; 0 when `lists` is used.
    words: usize,
    bits: Vec<u64>,
    lists: Vec<Vec<u32>>,
}

impl Conflicts {
    /// The most memory the table of bits may take: 22,000 values or so.
    const TABLE_BYTES: usize = 64 << 20;

    fn new(n: usize) -> Conflicts {
        let words = n.div_ceil(64);
        if n * words * 8 <= Self::TABLE_BYTES {
            Conflicts { words, bits: vec![0; n * words], lists: Vec::new() }
        } else {
            Conflicts { words: 0, bits: Vec::new(), lists: vec![Vec::new(); n] }
        }
    }

    fn add(&mut self, a: VReg, b: VReg) {
        if a == b {
            return;
        }
        if self.words != 0 {
            self.bits[a * self.words + b / 64] |= 1 << (b % 64);
            self.bits[b * self.words + a / 64] |= 1 << (a % 64);
        } else {
            self.lists[a].push(b as u32);
            self.lists[b].push(a as u32);
        }
    }

    /// `d`, just written, conflicts with every value of `live` but itself and `except` (the
    /// value it is a copy of). In the table that is one row taken whole, the other half of
    /// each pair left to `finish`: a bit set in each of thousands of rows for every value
    /// written was most of the time of a function with thousands of values live at once.
    fn add_live(&mut self, d: VReg, live: &SparseSet, except: Option<VReg>) {
        if self.words == 0 {
            for &v in &live.dense {
                if Some(v) != except {
                    self.add(d, v);
                }
            }
            return;
        }
        let row = &mut self.bits[d * self.words..(d + 1) * self.words];
        // A pair already there with `except` or with `d` itself stays as it is.
        let keep = |row: &[u64], v: VReg| row[v / 64] >> (v % 64) & 1;
        let had_self = keep(row, d);
        let had_except = except.map(|v| keep(row, v));
        for (to, from) in row.iter_mut().zip(&live.bits) {
            *to |= *from;
        }
        let mut put = |v: VReg, bit: u64| row[v / 64] = row[v / 64] & !(1 << (v % 64)) | bit << (v % 64);
        put(d, had_self);
        if let (Some(v), Some(bit)) = (except, had_except) {
            put(v, bit);
        }
    }

    /// Every conflict is in. The table is made the same both ways round: sixty-four rows at a
    /// time, their bits gathered a column at a time into one word and that word put in the
    /// column's row, so that each row is written once for every sixty-four it conflicts with.
    /// Lists are put in order, each value once.
    fn finish(&mut self) {
        if self.words != 0 {
            let n = self.bits.len() / self.words;
            let mut gathered = vec![0u64; n];
            for block in 0..self.words {
                let mut any = false;
                for k in 0..64 {
                    let r = block * 64 + k;
                    if r >= n {
                        break;
                    }
                    for (i, &word) in self.bits[r * self.words..(r + 1) * self.words].iter().enumerate() {
                        let mut left = word;
                        while left != 0 {
                            gathered[i * 64 + left.trailing_zeros() as usize] |= 1 << k;
                            left &= left - 1;
                            any = true;
                        }
                    }
                }
                if any {
                    for (c, word) in gathered.iter_mut().enumerate() {
                        if *word != 0 {
                            self.bits[c * self.words + block] |= *word;
                            *word = 0;
                        }
                    }
                }
            }
        }
        for list in &mut self.lists {
            list.sort_unstable();
            list.dedup();
        }
    }

    /// Each value `v` conflicts with, in rising order.
    pub(super) fn for_each(&self, v: VReg, mut f: impl FnMut(VReg)) {
        if self.words != 0 {
            for (i, &word) in self.bits[v * self.words..(v + 1) * self.words].iter().enumerate() {
                let mut left = word;
                while left != 0 {
                    f(i * 64 + left.trailing_zeros() as usize);
                    left &= left - 1;
                }
            }
        } else {
            self.lists[v].iter().for_each(|&u| f(u as usize));
        }
    }

    #[cfg(test)]
    fn count(&self, v: VReg) -> usize {
        let mut n = 0;
        self.for_each(v, |_| n += 1);
        n
    }
}

/// Which register each value is kept in, if any, and which preserved registers the
/// function therefore has to save.
pub(super) struct Assignment {
    /// For each value, the values it may not share a place with; the emitter uses it to share
    /// stack homes.
    pub(super) conflicts: Conflicts,
    /// The values that are kept on the stack in a home of their own, shared with nothing, and
    /// have no conflicts recorded: those that stay live across thousands of writes, past the
    /// few of them most used (BUG 338).
    pub(super) alone: Vec<bool>,
    pub(super) regs: Vec<Option<Reg>>,
    pub(super) saved_regs: Vec<Reg>,
    pub(super) xmms: Vec<Option<Xmm>>,
    pub(super) saved_xmms: Vec<Xmm>,
}

/// Where each value is found at each point of a function. The emitter asks per
/// instruction, so an assignment that moves a value partway through its life can be added
/// without changing how instructions are emitted. Today every value has one place.
pub(super) struct Placement {
    locs: Vec<Loc>,
}

impl Placement {
    pub(super) fn one_place_per_value(locs: Vec<Loc>) -> Self {
        Placement { locs }
    }

    /// The place of every value while instruction `index` of `block` runs. An `index` one
    /// past the last instruction means the block's ending.
    pub(super) fn at(&self, _block: BlockId, _index: usize) -> &[Loc] {
        &self.locs
    }
}

/// Choose registers for the values of one function. A value marked in `never` is not
/// given one.
///
/// Two values conflict when one is written while the other is live. Values are taken in
/// order of how much they are used, counting a use inside a loop as ten outside it, and
/// each is given a register that none of its conflicts holds. A value that finds none is
/// left to the emitter, which keeps it on the stack or recomputes it.
pub(super) fn assign_registers(f: &IrFn, never: &[bool]) -> Assignment {
    let n = f.vreg_types.len();
    let nb = f.blocks.len();
    let mut out = Assignment {
        conflicts: Conflicts::new(0),
        alone: vec![false; n],
        regs: vec![None; n],
        saved_regs: Vec::new(),
        xmms: vec![None; n],
        saved_xmms: Vec::new(),
    };
    if nb == 0 || n == 0 {
        return out;
    }
    let succs = successors(f);
    let is_float = |v: VReg| f.vreg_types[v].is_float();

    // A jump to an earlier block closes a loop around everything in between.
    let mut depth = vec![0i32; nb];
    for (i, targets) in succs.iter().enumerate() {
        for &t in targets {
            if t <= i {
                for d in &mut depth[t..=i] {
                    *d += 1;
                }
            }
        }
    }
    let block_weight: Vec<f64> = depth.iter().map(|&d| 10f64.powi(d.min(3))).collect();

    // What each block reads before writing, and what it writes. Only a value that some block
    // reads before writing can be live across a block boundary, so only those values get a
    // place in the per-block sets below: most values live inside one block, and sets as large
    // as the whole function for every block would cost time and memory that grow with the
    // square of its length.
    let mut reads_l: Vec<Vec<VReg>> = vec![Vec::new(); nb];
    let mut writes_l: Vec<Vec<VReg>> = vec![Vec::new(); nb];
    let mut written_in: Vec<usize> = vec![usize::MAX; n];
    let mut read_in: Vec<usize> = vec![usize::MAX; n];
    let mut weight = vec![0f64; n];
    let mut written = vec![false; n];
    let mut small_constant = vec![false; n];
    // A value whose single write is a 64-bit constant: the emitter writes it again wherever it
    // is used when it has no register (`find_remat`).
    let mut constant = vec![false; n];
    for &(p, _) in &f.params {
        written[p] = true;
    }
    for (i, bb) in f.blocks.iter().enumerate() {
        for ins in &bb.instrs {
            for_each_use(ins, |u| {
                if written_in[u] != i && read_in[u] != i {
                    read_in[u] = i;
                    reads_l[i].push(u);
                }
                weight[u] += block_weight[i];
            });
            if let Some(d) = instr_def(ins) {
                if written_in[d] != i {
                    written_in[d] = i;
                    writes_l[i].push(d);
                }
                weight[d] += block_weight[i];
                // Only a value whose single write is a constant counts as one.
                small_constant[d] = !written[d]
                    && matches!(ins, Instr::ConstInt { val, .. } if i32::try_from(*val).is_ok());
                constant[d] = !written[d] && matches!(ins, Instr::ConstInt { .. }) && f.vreg_types[d] == IrTy::I64;
                written[d] = true;
            }
        }
        for_each_term_use(&bb.term, |u| {
            if written_in[u] != i && read_in[u] != i {
                read_in[u] = i;
                reads_l[i].push(u);
            }
            weight[u] += block_weight[i];
        });
    }
    let mut global_of: Vec<Option<usize>> = vec![None; n];
    let mut globals: Vec<VReg> = Vec::new();
    for list in &reads_l {
        for &v in list {
            if global_of[v].is_none() {
                global_of[v] = Some(globals.len());
                globals.push(v);
            }
        }
    }
    let ng = globals.len();
    let mut reads = vec![ValueSet::new(ng); nb];
    let mut writes = vec![ValueSet::new(ng); nb];
    for i in 0..nb {
        for &v in &reads_l[i] {
            reads[i].insert(global_of[v].unwrap());
        }
        for &v in &writes_l[i] {
            if let Some(g) = global_of[v] {
                writes[i].insert(g);
            }
        }
    }

    // Exact lifetimes: a value is live out of a block if some later path reads it first.
    let mut live_in = vec![ValueSet::new(ng); nb];
    let mut live_out = vec![ValueSet::new(ng); nb];
    loop {
        let mut changed = false;
        for i in (0..nb).rev() {
            let mut live = ValueSet::new(ng);
            for &t in &succs[i] {
                live.union_with(&live_in[t]);
            }
            let mut entering = live.clone();
            for v in writes[i].members() {
                entering.remove(v);
            }
            entering.union_with(&reads[i]);
            if entering != live_in[i] || live != live_out[i] {
                live_in[i] = entering;
                live_out[i] = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // A constant written again where it is used costs one instruction, so a register is worth
    // giving it only over a short reach, such as a loop it bounds. One that stays live across
    // more writes than that is left to be written at each use, and kept out of the conflicts:
    // sharing one constant over a long function would otherwise give it a conflict with every
    // value written in between (BUG 269).
    let mut reach = vec![0usize; n];
    let mut seen_in = vec![usize::MAX; n];
    let mut def_at = vec![usize::MAX; n];
    let mut last_at = vec![0usize; n];
    let mut seen: Vec<VReg> = Vec::new();
    let mut writes_before: Vec<usize> = Vec::new();
    for (i, bb) in f.blocks.iter().enumerate() {
        writes_before.clear();
        let mut count = 0;
        for ins in &bb.instrs {
            writes_before.push(count);
            count += usize::from(instr_def(ins).is_some());
        }
        writes_before.push(count);
        seen.clear();
        // The first mention of `v` in block `i`: where it is written and last read start empty.
        fn note(v: VReg, i: usize, seen_in: &mut [usize], def_at: &mut [usize], last_at: &mut [usize], seen: &mut Vec<VReg>) {
            if seen_in[v] != i {
                seen_in[v] = i;
                def_at[v] = usize::MAX;
                last_at[v] = 0;
                seen.push(v);
            }
        }
        for (k, ins) in bb.instrs.iter().enumerate() {
            for_each_use(ins, |u| {
                note(u, i, &mut seen_in, &mut def_at, &mut last_at, &mut seen);
                last_at[u] = k;
            });
            if let Some(d) = instr_def(ins) {
                note(d, i, &mut seen_in, &mut def_at, &mut last_at, &mut seen);
                def_at[d] = k;
                last_at[d] = last_at[d].max(k);
            }
        }
        for_each_term_use(&bb.term, |u| {
            note(u, i, &mut seen_in, &mut def_at, &mut last_at, &mut seen);
            last_at[u] = bb.instrs.len();
        });
        let live_after = |v: VReg| global_of[v].is_some_and(|g| live_out[i].has(g));
        for &c in &seen {
            let start = if def_at[c] == usize::MAX { 0 } else { def_at[c] };
            let end = if live_after(c) { bb.instrs.len() } else { last_at[c].max(start) };
            reach[c] += writes_before[end] - writes_before[start];
        }
        // Live through the block without being mentioned in it.
        for g in live_out[i].members() {
            let c = globals[g];
            if seen_in[c] != i && live_in[i].has(g) {
                reach[c] += count;
            }
        }
    }
    const CONSTANT_REACH: usize = 512;
    let mut never: Vec<bool> =
        (0..n).map(|v| never[v] || (constant[v] && reach[v] > CONSTANT_REACH)).collect();
    // Any other value that stays live across thousands of writes conflicts with each of them,
    // and a function that keeps thousands of values at once (a table built in one long
    // function, a `main` that sets up hundreds of things before using them) has thousands of
    // such values: the conflicts were the values written times the values kept, hundreds of
    // megabytes of them (BUG 338). The few most used keep their chance of a register. The rest
    // would not have had one: each is kept on the stack in a home of its own and, like an
    // address, out of `live`, so that what is written while it lives conflicts only with the
    // values that can matter to it.
    const LONG_REACH: usize = 2048;
    const LONG_KEPT: usize = 64;
    let mut long: Vec<VReg> = (0..n).filter(|&v| !never[v] && reach[v] > LONG_REACH).collect();
    if long.len() > LONG_KEPT {
        long.sort_by(|&a, &b| weight[b].partial_cmp(&weight[a]).unwrap().then(a.cmp(&b)));
        for &v in &long[LONG_KEPT..] {
            out.alone[v] = true;
            never[v] = true;
        }
    }
    let never = &never[..];

    // Conflicts, and the volatile registers each value has to stay out of.
    let mut conflicts = Conflicts::new(n);
    let mut barred = vec![0 as VolatileSet; n];
    // The register a value would ideally be kept in: the one a parameter arrives in, or
    // the one an argument must be in for the call that is the last thing to use it.
    let mut wanted: Vec<Option<Reg>> = vec![None; n];
    for (idx, &(p, ty)) in f.params.iter().enumerate().take(4) {
        if ty == IrTy::I64 {
            wanted[p] = Some(ARGUMENT_REGS[idx]);
        }
    }
    fn conflict(conflicts: &mut Conflicts, a: VReg, b: VReg) {
        conflicts.add(a, b);
    }
    // Parameters are all written on entry, one after another from the incoming registers.
    // A value marked `never` gets no register and no stack home (it is an address worked out
    // again wherever it is used), so what it conflicts with matters to nothing. It is kept out
    // of `live`: a function with thousands of addresses live at once would otherwise record a
    // conflict with each of them at every instruction, a cost that grows with the square of
    // its length.
    let live_at_entry: Vec<VReg> =
        live_in[0].members().into_iter().map(|g| globals[g]).filter(|&v| !never[v]).collect();
    for &(p, _) in &f.params {
        for &(q, _) in &f.params {
            conflict(&mut conflicts, p, q);
        }
        for &v in &live_at_entry {
            conflict(&mut conflicts, p, v);
        }
    }
    let mut live = SparseSet::new(n);
    for (i, bb) in f.blocks.iter().enumerate() {
        live.clear();
        for g in live_out[i].members() {
            if !never[globals[g]] {
                live.insert(globals[g]);
            }
        }
        for_each_term_use(&bb.term, |u| {
            if !never[u] {
                live.insert(u)
            }
        });
        if let Terminator::TailCall { args, .. } = &bb.term {
            for (idx, &(v, ty)) in args.iter().enumerate().take(4) {
                if ty == IrTy::I64 && wanted[v].is_none() {
                    wanted[v] = Some(ARGUMENT_REGS[idx]);
                }
            }
        }
        for ins in bb.instrs.iter().rev() {
            // `live` holds what is needed after this instruction.
            let result = instr_def(ins);
            if let Some(d) = result {
                let copied = if let Instr::Copy { src, .. } = ins { Some(*src) } else { None };
                conflicts.add_live(d, &live, copied);
                live.remove(d);
            }
            if is_call(ins) {
                for v in live.members() {
                    barred[v] = EVERY_VOLATILE;
                }
            }
            if let Instr::Call { args, .. } | Instr::CallExtern { args, .. } | Instr::CallIndirect { args, .. } = ins
            {
                for (idx, &(v, ty)) in args.iter().enumerate().take(4) {
                    // Only if the call is the last thing to need it.
                    if ty == IrTy::I64 && !live.has(v) && wanted[v].is_none() {
                        wanted[v] = Some(ARGUMENT_REGS[idx]);
                    }
                }
            }
            for_each_use(ins, |u| {
                if !never[u] {
                    live.insert(u)
                }
            });
            // `live` now holds what is needed before it, operands included.
            let working = working_registers(ins);
            if working != 0 {
                for v in live.members() {
                    if !is_float(v) {
                        barred[v] |= working;
                    }
                }
                if let Some(d) = result
                    && !is_float(d) {
                        barred[d] |= working;
                    }
            }
            if let Some(d) = result
                && result_excludes_operands(ins) {
                    for_each_use(ins, |u| conflict(&mut conflicts, d, u));
                }
        }
    }
    conflicts.finish();

    // A small constant that is only ever written into the instructions that use it has no
    // need of a register.
    let mut only_immediate = small_constant.clone();
    for bb in &f.blocks {
        for ins in &bb.instrs {
            let allowed = immediate_operand(ins);
            for_each_use(ins, |u| {
                if Some(u) != allowed {
                    only_immediate[u] = false;
                }
            });
        }
        for_each_term_use(&bb.term, |u| only_immediate[u] = false);
    }

    // A value would like the register of something it is copied to or from, or of the
    // operand its result replaces: then the move between them disappears.
    let mut partners: Vec<Vec<VReg>> = vec![Vec::new(); n];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            let pair = match *ins {
                Instr::Copy { dst, src }
                | Instr::AddImm { dst, src, .. }
                | Instr::ShlImm { dst, src, .. }
                | Instr::ShrImm { dst, src, .. }
                | Instr::UnOp { dst, src, .. } => Some((dst, src)),
                Instr::BinOp { dst, lhs, .. } => Some((dst, lhs)),
                _ => None,
            };
            if let Some((a, b)) = pair {
                partners[a].push(b);
                partners[b].push(a);
            }
        }
    }

    let mut order: Vec<VReg> = (0..n).filter(|&v| written[v] && !never[v] && !only_immediate[v]).collect();
    for &v in &order {
        if small_constant[v] {
            weight[v] *= 0.5; // without a register it is still only one instruction away
        }
    }
    order.sort_by(|&a, &b| weight[b].partial_cmp(&weight[a]).unwrap().then(a.cmp(&b)));

    // A choice is an index: first the preserved registers, then the volatile ones.
    const NONE: u8 = u8::MAX;
    let mut choice = vec![NONE; n];
    let mut saved_used = 0u32;
    let mut saved_used_x = 0u32;
    for &v in &order {
        let float = is_float(v);
        let (preserved, volatile) =
            if float { (ALLOC_XMMS.len(), VOLATILE_XMMS.len()) } else { (ALLOC_REGS.len(), VOLATILE_REGS.len()) };
        let mut taken = 0u32;
        conflicts.for_each(v, |u| {
            if choice[u] != NONE && is_float(u) == float {
                taken |= 1 << choice[u];
            }
        });
        for r in 0..volatile {
            if barred[v] >> r & 1 == 1 {
                taken |= 1 << (preserved + r);
            }
        }
        let free = |c: usize| taken >> c & 1 == 0;
        let already_saved = if float { saved_used_x } else { saved_used };
        let pick = wanted[v]
            .filter(|_| !float)
            .and_then(|r| VOLATILE_REGS.iter().position(|&x| x == r))
            .map(|i| preserved + i)
            .filter(|&c| free(c))
            .or_else(|| {
                partners[v]
                    .iter()
                    .filter(|&&p| choice[p] != NONE && is_float(p) == float)
                    .map(|&p| choice[p] as usize)
                    .find(|&c| free(c))
            })
            // A volatile register costs nothing to use.
            .or_else(|| (preserved..preserved + volatile).find(|&c| free(c)))
            // Then a preserved one this function already saves.
            .or_else(|| (0..preserved).find(|&c| free(c) && already_saved >> c & 1 == 1))
            .or_else(|| (0..preserved).find(|&c| free(c)));
        let Some(c) = pick else { continue };
        choice[v] = c as u8;
        if float {
            if c < preserved {
                saved_used_x |= 1 << c;
                out.xmms[v] = Some(ALLOC_XMMS[c]);
            } else {
                out.xmms[v] = Some(VOLATILE_XMMS[c - preserved]);
            }
        } else if c < preserved {
            saved_used |= 1 << c;
            out.regs[v] = Some(ALLOC_REGS[c]);
        } else {
            out.regs[v] = Some(VOLATILE_REGS[c - preserved]);
        }
    }
    out.saved_regs = (0..ALLOC_REGS.len()).filter(|&c| saved_used >> c & 1 == 1).map(|c| ALLOC_REGS[c]).collect();
    out.saved_xmms =
        (0..ALLOC_XMMS.len()).filter(|&c| saved_used_x >> c & 1 == 1).map(|c| ALLOC_XMMS[c]).collect();
    out.conflicts = conflicts;
    out
}

// ------------------------------------------------------------------ the check

/// The places values are kept, as the checker sees them. Two values in the same place
/// overwrite each other. A value that is recomputed at each use has no place.
struct Places {
    /// For each value, its place number, if it has one.
    of: Vec<Option<usize>>,
    /// For each place number, the values kept there.
    holders: Vec<Vec<VReg>>,
}

/// Place numbers of the registers, in this order: preserved general, volatile general,
/// preserved float, volatile float. Stack homes are numbered after them.
const FIRST_VOLATILE_REG: usize = ALLOC_REGS.len();
const FIRST_SAVED_XMM: usize = FIRST_VOLATILE_REG + VOLATILE_REGS.len();
const FIRST_VOLATILE_XMM: usize = FIRST_SAVED_XMM + ALLOC_XMMS.len();
const REGISTER_PLACES: usize = FIRST_VOLATILE_XMM + VOLATILE_XMMS.len();

impl Places {
    fn new(locs: &[Loc]) -> Result<Places, String> {
        let mut of = vec![None; locs.len()];
        let mut holders: Vec<Vec<VReg>> = vec![Vec::new(); REGISTER_PLACES];
        let mut stack_homes: HashMap<i32, usize> = HashMap::new();
        for (v, loc) in locs.iter().enumerate() {
            let place = match *loc {
                Loc::Reg(r) => Some(
                    ALLOC_REGS
                        .iter()
                        .position(|&x| x == r)
                        .or_else(|| VOLATILE_REGS.iter().position(|&x| x == r).map(|i| FIRST_VOLATILE_REG + i))
                        .ok_or_else(|| format!("v{v} is in {r:?}, which is not an assignable register"))?,
                ),
                Loc::Xmm(x) => Some(
                    ALLOC_XMMS
                        .iter()
                        .position(|&y| y == x)
                        .map(|i| FIRST_SAVED_XMM + i)
                        .or_else(|| VOLATILE_XMMS.iter().position(|&y| y == x).map(|i| FIRST_VOLATILE_XMM + i))
                        .ok_or_else(|| format!("v{v} is in {x:?}, which is not an assignable register"))?,
                ),
                Loc::Stack(disp) => {
                    let next = holders.len();
                    let place = *stack_homes.entry(disp).or_insert(next);
                    if place == next {
                        holders.push(Vec::new());
                    }
                    Some(place)
                }
                Loc::FrameAddr(_) | Loc::Imm(_) => None,
            };
            if let Some(p) = place {
                holders[p].push(v);
                of[v] = Some(p);
            }
        }
        Ok(Places { of, holders })
    }

    /// The place numbers of a set of volatile general registers.
    fn of_volatile(set: VolatileSet) -> impl Iterator<Item = usize> {
        (0..VOLATILE_REGS.len()).filter(move |&i| set >> i & 1 == 1).map(|i| FIRST_VOLATILE_REG + i)
    }

    /// Every place a call leaves in an unknown state.
    fn lost_in_a_call() -> impl Iterator<Item = usize> {
        (FIRST_VOLATILE_REG..FIRST_SAVED_XMM).chain(FIRST_VOLATILE_XMM..REGISTER_PLACES)
    }
}

/// Check a finished assignment for one function.
///
/// The check follows the code in the order it runs and tracks, for every value, whether the
/// place it is kept in has been overwritten since the value was last written: by another
/// value, by a call, or by an instruction using the register as working space. Reading a
/// value in that state is an error.
///
/// A value that some path reads without ever writing is not reported: nothing overwrote it.
pub(super) fn check_assignment(f: &IrFn, locs: &[Loc]) -> Result<(), String> {
    let n = f.vreg_types.len();
    if f.blocks.is_empty() || n == 0 {
        return Ok(());
    }
    let places = Places::new(locs)?;
    // Only places that something can overwrite are followed: every register, and a stack
    // home shared by more than one value. Each is followed by which of its values it still
    // holds correctly, so the work at each instruction is per place, not per value.
    let mut track: Vec<Option<usize>> = vec![None; places.holders.len()];
    let mut tracked = 0;
    for (pl, holders) in places.holders.iter().enumerate() {
        if pl < REGISTER_PLACES || holders.len() > 1 {
            track[pl] = Some(tracked);
            tracked += 1;
        }
    }
    let ck = Checker { places: &places, track: &track };
    let succs = successors(f);
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); f.blocks.len()];
    for (i, targets) in succs.iter().enumerate() {
        for &t in targets {
            preds[t].push(i);
        }
    }

    let mut errors: Vec<String> = Vec::new();

    // On entry the parameters are moved from the registers they arrive in to where the
    // function keeps them, in an order that loses none of them.
    let mut entry = vec![Held::Any; tracked];
    for &(p, _) in &f.params {
        ck.write(&mut entry, p, None);
    }

    // What a place holds correctly only shrinks along a path until it is written again,
    // and merging paths keeps what both hold, so repeating until nothing changes reaches
    // a fixed answer.
    let mut at_end: Vec<Vec<Held>> = vec![vec![Held::Any; tracked]; f.blocks.len()];
    let mut at_start: Vec<Vec<Held>> = vec![vec![Held::Any; tracked]; f.blocks.len()];
    loop {
        let mut changed = false;
        for i in 0..f.blocks.len() {
            let mut state = if i == 0 { entry.clone() } else { vec![Held::Any; tracked] };
            for &p in &preds[i] {
                for (a, b) in state.iter_mut().zip(&at_end[p]) {
                    *a = a.meet(*b);
                }
            }
            at_start[i] = state.clone();
            ck.run_block(&mut state, &f.blocks[i], None);
            if state != at_end[i] {
                at_end[i] = state;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for (i, block) in f.blocks.iter().enumerate() {
        let mut state = at_start[i].clone();
        ck.run_block(&mut state, block, Some(&mut errors));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        let shown = errors.len().min(4);
        let more = if errors.len() > shown { format!(" (and {} more)", errors.len() - shown) } else { String::new() };
        Err(format!("{}{more}", errors[..shown].join("; ")))
    }
}

/// Which of a place's values it still holds correctly. `Any`: nothing has been written
/// there on any path yet. Otherwise at most two values: the one just written, and the
/// source of a copy that shares the place.
///
/// A set is always written one way: its values in rising order, none twice, the unused
/// entries zero. `check_assignment` repeats until no block's state changes and compares
/// states with `==`, so one set written two ways would look like a change every time round
/// (BUG 278: a value copied to itself was held as `[v, v]` on one path and `[v]` on another,
/// and the check never ended).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Any,
    These([VReg; 2], u8),
}

impl Held {
    /// Nothing: the place was overwritten.
    fn none() -> Held {
        Held::These([0; 2], 0)
    }

    /// `v` alone.
    fn one(v: VReg) -> Held {
        Held::These([v, 0], 1)
    }

    /// `v` and `same`, which is `v` alone when they are one value.
    fn two(v: VReg, same: VReg) -> Held {
        match v.cmp(&same) {
            std::cmp::Ordering::Equal => Held::one(v),
            std::cmp::Ordering::Less => Held::These([v, same], 2),
            std::cmp::Ordering::Greater => Held::These([same, v], 2),
        }
    }

    fn has(self, v: VReg) -> bool {
        match self {
            Held::Any => true,
            Held::These(vs, k) => vs[..k as usize].contains(&v),
        }
    }

    /// What both paths hold. The values kept stay in the order they were in, so the result
    /// is written the one way too.
    fn meet(self, other: Held) -> Held {
        match (self, other) {
            (Held::Any, x) | (x, Held::Any) => x,
            (Held::These(vs, k), b) => {
                let mut out = [0; 2];
                let mut m = 0u8;
                for &v in &vs[..k as usize] {
                    if b.has(v) {
                        out[m as usize] = v;
                        m += 1;
                    }
                }
                Held::These(out, m)
            }
        }
    }
}

struct Checker<'a> {
    places: &'a Places,
    track: &'a [Option<usize>],
}

impl Checker<'_> {
    fn slot(&self, v: VReg) -> Option<usize> {
        self.places.of[v].and_then(|p| self.track[p])
    }

    fn holds(&self, state: &[Held], v: VReg) -> bool {
        self.slot(v).is_none_or(|t| state[t].has(v))
    }

    fn clobber(&self, state: &mut [Held], place: usize) {
        if let Some(t) = self.track[place] {
            state[t] = Held::none();
        }
    }

    /// `v` was just written; `same_value` still reads correctly from the shared place.
    fn write(&self, state: &mut [Held], v: VReg, same_value: Option<VReg>) {
        if let Some(t) = self.slot(v) {
            state[t] = match same_value {
                Some(s) => Held::two(v, s),
                None => Held::one(v),
            };
        }
    }

    fn run_block(&self, state: &mut [Held], block: &BasicBlock, mut errors: Option<&mut Vec<String>>) {
        for (k, ins) in block.instrs.iter().enumerate() {
            let result = instr_def(ins);
            // Working registers are overwritten first: an operand kept in one is lost.
            let working = working_registers(ins);
            for place in Places::of_volatile(working) {
                self.clobber(state, place);
                if let (Some(d), Some(e)) = (result, errors.as_deref_mut())
                    && self.places.of[d] == Some(place) {
                        e.push(format!(
                            "block {} instruction {k} keeps its result v{d} in a register it uses as working space",
                            block.id
                        ));
                    }
            }
            for_each_use(ins, |u| {
                if !self.holds(state, u)
                    && let Some(e) = errors.as_deref_mut() {
                        e.push(format!("block {} instruction {k} reads v{u} after its place was overwritten", block.id));
                    }
            });
            if is_call(ins) {
                for place in Places::lost_in_a_call() {
                    self.clobber(state, place);
                }
            }
            if let Some(d) = result {
                let same_value = match *ins {
                    Instr::Copy { src, .. } if self.places.of[src] == self.places.of[d] && self.holds(state, src) => {
                        Some(src)
                    }
                    _ => None,
                };
                self.write(state, d, same_value);
            }
        }
        for_each_term_use(&block.term, |u| {
            if !self.holds(state, u)
                && let Some(e) = errors.as_deref_mut() {
                    e.push(format!("the end of block {} reads v{u} after its place was overwritten", block.id));
                }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn function(values: usize, blocks: Vec<BasicBlock>) -> IrFn {
        IrFn {
            id: 0,
            name: "t".to_string(),
            params: Vec::new(),
            ret_ty: Some(IrTy::I64),
            has_sret: false,
            slots: Vec::new(),
            blocks,
            vreg_types: vec![IrTy::I64; values],
        }
    }

    fn block(id: usize, instrs: Vec<Instr>, term: Terminator) -> BasicBlock {
        BasicBlock { id, instrs, term }
    }

    fn constant(dst: VReg, val: i64) -> Instr {
        Instr::ConstInt { dst, val }
    }

    fn add(dst: VReg, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    fn call(dst: VReg, args: &[VReg]) -> Instr {
        Instr::Call {
            dst: Some(dst),
            fn_id: 0,
            args: args.iter().map(|&a| (a, IrTy::I64)).collect(),
            ret_ty: Some(IrTy::I64),
        }
    }

    fn ret(v: VReg) -> Terminator {
        Terminator::Ret(Some((v, IrTy::I64)))
    }

    /// The table the emitter would build: a register where one was assigned, and
    /// otherwise a stack home of the value's own.
    fn table(a: &Assignment) -> Vec<Loc> {
        (0..a.regs.len())
            .map(|v| match (a.regs[v], a.xmms[v]) {
                (Some(r), _) => Loc::Reg(r),
                (_, Some(x)) => Loc::Xmm(x),
                _ => Loc::Stack(-8 * (v as i32 + 1)),
            })
            .collect()
    }

    fn assign(f: &IrFn) -> Assignment {
        assign_registers(f, &vec![false; f.vreg_types.len()])
    }

    // ---- constants

    /// v0 = a 64-bit constant, then `between` values written, each from the one before, then
    /// v0 read once more.
    fn constant_across(between: usize) -> IrFn {
        let n = between + 3;
        let mut instrs = vec![constant(0, 0x1234_5678_9ABC), constant(1, 1)];
        for k in 0..between {
            instrs.push(add(k + 2, k + 1, k + 1));
        }
        instrs.push(add(n - 1, between + 1, 0));
        function(n, vec![block(0, instrs, ret(n - 1))])
    }

    #[test]
    fn a_constant_kept_over_a_short_reach_may_have_a_register() {
        let a = assign(&constant_across(20));
        assert!(a.regs[0].is_some());
        assert!(a.conflicts.count(0) >= 20);
    }

    #[test]
    fn a_constant_kept_over_a_long_reach_is_written_where_it_is_used() {
        // BUG 269: it would conflict with every value written in between.
        let a = assign(&constant_across(2000));
        assert!(a.regs[0].is_none());
        assert!(a.conflicts.count(0) == 0);
    }

    // ---- the check

    #[test]
    fn accepts_values_in_separate_registers() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rdi)];
        assert_eq!(check_assignment(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_value_read_after_its_register_was_reused() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rdi)];
        let err = check_assignment(&f, &locs).unwrap_err();
        assert!(err.contains("reads v0"), "{err}");
    }

    #[test]
    fn accepts_a_stack_home_shared_by_values_that_never_overlap() {
        // v0 is last read before v2 is written, so the two may share a home.
        let f = function(
            4,
            vec![block(0, vec![constant(0, 1), add(1, 0, 0), constant(2, 2), add(3, 1, 2)], ret(3))],
        );
        let locs = [Loc::Stack(-8), Loc::Reg(Reg::Rbx), Loc::Stack(-8), Loc::Reg(Reg::Rsi)];
        assert_eq!(check_assignment(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_two_values_sharing_one_stack_home() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Stack(-16), Loc::Stack(-16), Loc::Reg(Reg::Rdi)];
        assert!(check_assignment(&f, &locs).unwrap_err().contains("reads v0"));
    }

    #[test]
    fn accepts_a_copy_sharing_its_source_register() {
        let f = function(
            3,
            vec![block(0, vec![constant(0, 1), Instr::Copy { dst: 1, src: 0 }, add(2, 0, 1)], ret(2))],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check_assignment(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_copy_source_read_after_the_copy_was_changed() {
        // v1 = v0, then v1 is given a new value in the shared register, then v0 is read.
        let f = function(
            3,
            vec![block(
                0,
                vec![constant(0, 1), Instr::Copy { dst: 1, src: 0 }, constant(1, 5), add(2, 0, 1)],
                ret(2),
            )],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert!(check_assignment(&f, &locs).unwrap_err().contains("reads v0"));
    }

    #[test]
    fn rejects_an_overwrite_that_only_shows_on_the_second_pass_of_a_loop() {
        // v0 is set before the loop. The loop body reads it, then reuses its register.
        let f = function(
            3,
            vec![
                block(0, vec![constant(0, 1)], Terminator::Jump(1)),
                block(
                    1,
                    vec![add(1, 0, 0), constant(2, 9)],
                    Terminator::Branch { cond: 1, then_bb: 1, else_bb: 2 },
                ),
                block(2, vec![], ret(1)),
            ],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rbx)];
        let err = check_assignment(&f, &locs).unwrap_err();
        assert!(err.contains("block 1") && err.contains("reads v0"), "{err}");
    }

    fn compare(dst: VReg, op: BinaryOp, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    /// The check, on a thread of its own: `None` if it has not ended in ten seconds.
    fn check_within_time(f: IrFn, locs: Vec<Loc>) -> Option<Result<(), String>> {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(check_assignment(&f, &locs));
        });
        receive.recv_timeout(std::time::Duration::from_secs(10)).ok()
    }

    /// `x |= 0` before a counted loop that adds to `x` on one of two ways round, as the
    /// optimizer leaves it: v0 is `x`, copied to itself; v11 is `x + 1`, made in `x`'s register
    /// and copied back. The loop is entered from block 6, numbered after its latch (block 2),
    /// and the latch is reached from block 7, which leaves `x` alone, and block 8, which writes it.
    fn loop_with(first: Vec<Instr>, back: Vec<Instr>) -> (IrFn, Vec<Loc>) {
        let f = function(
            12,
            vec![
                block(0, first, Terminator::Branch { cond: 2, then_bb: 4, else_bb: 5 }),
                block(1, vec![compare(5, BinaryOp::Lt, 3, 4)], Terminator::Branch { cond: 5, then_bb: 7, else_bb: 3 }),
                block(2, vec![Instr::AddImm { dst: 6, src: 3, imm: 1 }, Instr::Copy { dst: 3, src: 6 }], Terminator::Jump(1)),
                block(3, vec![constant(7, 0)], ret(7)),
                block(4, vec![constant(8, 1)], Terminator::Jump(6)),
                block(5, vec![constant(8, 1)], Terminator::Jump(6)),
                block(6, vec![constant(3, 0), Instr::Copy { dst: 4, src: 8 }], Terminator::Jump(1)),
                block(
                    7,
                    vec![constant(9, 1), compare(10, BinaryOp::Eq, 3, 9)],
                    Terminator::Branch { cond: 10, then_bb: 2, else_bb: 8 },
                ),
                block(8, back, Terminator::Jump(2)),
            ],
        );
        // `x` and `x + 1` share a register; every other value has a home of its own.
        let mut locs: Vec<Loc> = (0..12i32).map(|v| Loc::Stack(-8 * (v + 1))).collect();
        locs[0] = Loc::Reg(Reg::Rbx);
        locs[11] = Loc::Reg(Reg::Rbx);
        (f, locs)
    }

    #[test]
    fn the_check_ends_when_a_value_is_copied_to_itself() {
        // BUG 278: `[v0, v0]` from the self-copy met `[v0]` from the loop, the same set written
        // two ways, and each time round the check took one for a change from the other.
        let (f, locs) = loop_with(
            vec![constant(1, 1), constant(0, 1), Instr::Copy { dst: 0, src: 0 }, compare(2, BinaryOp::Ge, 0, 1)],
            vec![Instr::AddImm { dst: 11, src: 0, imm: 1 }, Instr::Copy { dst: 0, src: 11 }],
        );
        assert_eq!(check_within_time(f, locs), Some(Ok(())), "the check did not end");
    }

    #[test]
    fn the_check_ends_when_two_values_are_copied_each_way() {
        // The same set from copies made in opposite directions: `v0 = v11` on the way in,
        // `v11 = v0` on the way round, both in one register.
        let (f, locs) = loop_with(
            vec![constant(1, 1), constant(11, 1), Instr::Copy { dst: 0, src: 11 }, compare(2, BinaryOp::Ge, 0, 1)],
            vec![Instr::Copy { dst: 11, src: 0 }],
        );
        assert_eq!(check_within_time(f, locs), Some(Ok(())), "the check did not end");
    }

    #[test]
    fn one_set_of_held_values_is_written_one_way() {
        assert!(Held::two(3, 3) == Held::one(3));
        assert!(Held::two(3, 7) == Held::two(7, 3));
        // Meeting keeps what both hold, whichever is asked first.
        assert!(Held::two(3, 7).meet(Held::one(3)) == Held::one(3).meet(Held::two(3, 7)));
        assert!(Held::two(3, 7).meet(Held::two(7, 3)) == Held::two(3, 7));
        assert!(Held::one(3).meet(Held::one(7)) == Held::none());
    }

    #[test]
    fn accepts_register_reuse_after_the_last_read() {
        let f = function(
            4,
            vec![block(0, vec![constant(0, 1), add(1, 0, 0), constant(2, 3), add(3, 1, 2)], ret(3))],
        );
        // v2 reuses v0's register once v0 is no longer read.
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rdi)];
        assert_eq!(check_assignment(&f, &locs), Ok(()));
    }

    #[test]
    fn ignores_a_value_that_one_path_never_writes() {
        let f = function(
            2,
            vec![
                block(0, vec![constant(0, 1)], Terminator::Branch { cond: 0, then_bb: 1, else_bb: 2 }),
                block(1, vec![constant(1, 7)], Terminator::Jump(2)),
                block(2, vec![], ret(1)),
            ],
        );
        let locs = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check_assignment(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_register_that_is_not_assignable() {
        let f = function(1, vec![block(0, vec![constant(0, 1)], ret(0))]);
        let err = check_assignment(&f, &[Loc::Reg(Reg::Rax)]).unwrap_err();
        assert!(err.contains("not an assignable register"), "{err}");
    }

    #[test]
    fn values_recomputed_at_each_use_have_no_place_to_overwrite() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), add(2, 0, 1)], ret(2))]);
        let locs = [Loc::Imm(1), Loc::Imm(2), Loc::Reg(Reg::Rbx)];
        assert_eq!(check_assignment(&f, &locs), Ok(()));
    }

    #[test]
    fn rejects_a_volatile_register_read_after_a_call() {
        // v0 is needed after the call, so it cannot be in a register the call destroys.
        let f = function(3, vec![block(0, vec![constant(0, 1), call(1, &[]), add(2, 0, 1)], ret(2))]);
        let bad = [Loc::Reg(Reg::R10), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert!(check_assignment(&f, &bad).unwrap_err().contains("reads v0"));
        let good = [Loc::Reg(Reg::Rdi), Loc::Reg(Reg::R10), Loc::Reg(Reg::Rsi)];
        assert_eq!(check_assignment(&f, &good), Ok(()));
    }

    #[test]
    fn accepts_a_call_argument_kept_in_any_volatile_register() {
        // Arguments are moved into place in a safe order, so one may wait in any of them.
        let f = function(2, vec![block(0, vec![constant(0, 1), call(1, &[0])], ret(1))]);
        for r in VOLATILE_REGS {
            assert_eq!(check_assignment(&f, &[Loc::Reg(r), Loc::Reg(Reg::Rbx)]), Ok(()), "{r:?}");
        }
    }

    fn shift(dst: VReg, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op: BinaryOp::Shl, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    fn divide(dst: VReg, lhs: VReg, rhs: VReg) -> Instr {
        Instr::BinOp { dst, op: BinaryOp::Div, lhs, rhs, ty: IrTy::I64, signed: true }
    }

    #[test]
    fn rejects_values_kept_in_the_register_a_shift_or_division_needs() {
        let f = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), shift(2, 0, 1)], ret(2))]);
        // The value being shifted would be lost when the amount is loaded into CL.
        let lost = [Loc::Reg(Reg::Rcx), Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi)];
        assert!(check_assignment(&f, &lost).unwrap_err().contains("reads v0"));
        // The result cannot be built in the register that holds the amount.
        let result = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rcx)];
        assert!(check_assignment(&f, &result).unwrap_err().contains("working space"));
        let fine = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::Rdx)];
        assert_eq!(check_assignment(&f, &fine), Ok(()));

        let g = function(3, vec![block(0, vec![constant(0, 1), constant(1, 2), divide(2, 0, 1)], ret(2))]);
        let divisor = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rdx), Loc::Reg(Reg::Rsi)];
        assert!(check_assignment(&g, &divisor).unwrap_err().contains("reads v1"));
        let fine = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rcx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check_assignment(&g, &fine), Ok(()));
    }

    #[test]
    fn the_assignment_keeps_values_out_of_the_registers_a_shift_or_division_needs() {
        // Six values are live at the shift and the division, enough to reach the argument
        // registers. The check fails if any of them was put where those instructions work.
        let mut instrs: Vec<Instr> = (0..6).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        instrs.push(shift(6, 0, 1));
        instrs.push(divide(7, 2, 3));
        let mut sum = 7;
        for (k, v) in [0usize, 1, 2, 3, 4, 5, 6].into_iter().enumerate() {
            instrs.push(add(8 + k, sum, v));
            sum = 8 + k;
        }
        let f = function(15, vec![block(0, instrs, ret(sum))]);
        let a = assign(&f);
        assert!(a.regs.iter().take(6).all(|r| r.is_some()));
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_parameter_stays_in_the_register_it_arrives_in() {
        let mut f = function(3, vec![block(0, vec![add(2, 0, 1)], ret(2))]);
        f.params = vec![(0, IrTy::I64), (1, IrTy::I64)];
        let a = assign(&f);
        assert_eq!((a.regs[0], a.regs[1]), (Some(Reg::Rcx), Some(Reg::Rdx)));
        assert!(a.saved_regs.is_empty());
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_value_last_used_as_an_argument_is_made_in_that_argument_register() {
        let f = function(
            4,
            vec![block(
                0,
                vec![constant(0, 0x100_0000_0000), constant(1, 0x200_0000_0000), constant(2, 0x300_0000_0000), call(3, &[0, 1, 2])],
                ret(3),
            )],
        );
        let a = assign(&f);
        assert_eq!((a.regs[0], a.regs[1], a.regs[2]), (Some(Reg::Rcx), Some(Reg::Rdx), Some(Reg::R8)));
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn an_argument_needed_after_its_call_is_not_kept_in_an_argument_register() {
        let f = function(
            3,
            vec![block(0, vec![constant(0, 0x100_0000_0000), call(1, &[0]), add(2, 0, 1)], ret(2))],
        );
        let a = assign(&f);
        assert!(ALLOC_REGS.contains(&a.regs[0].unwrap()), "{:?}", a.regs[0]);
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn rejects_a_value_kept_in_a_block_copy_working_register() {
        // v2 is read after the copy, which walks a pointer in R10.
        let f = function(
            4,
            vec![block(
                0,
                vec![constant(0, 1), constant(1, 2), constant(2, 3), Instr::MemCopy { dst: 0, src: 1, size: 16 }, add(3, 2, 2)],
                ret(3),
            )],
        );
        let bad = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::R10), Loc::Reg(Reg::Rdi)];
        assert!(check_assignment(&f, &bad).unwrap_err().contains("reads v2"));
        let good = [Loc::Reg(Reg::Rbx), Loc::Reg(Reg::Rsi), Loc::Reg(Reg::R8), Loc::Reg(Reg::Rdi)];
        assert_eq!(check_assignment(&f, &good), Ok(()));
    }

    #[test]
    fn accepts_parameters_kept_in_each_others_incoming_registers() {
        // The moves on entry are ordered, so even a full swap is sound.
        let mut f = function(3, vec![block(0, vec![add(2, 0, 1)], ret(2))]);
        f.params = vec![(0, IrTy::I64), (1, IrTy::I64)];
        let swapped = [Loc::Reg(Reg::Rdx), Loc::Reg(Reg::Rcx), Loc::Reg(Reg::Rsi)];
        assert_eq!(check_assignment(&f, &swapped), Ok(()));
    }

    // ---- the assignment

    #[test]
    fn values_live_together_get_different_registers() {
        let f = function(3, vec![block(0, vec![constant(0, 0x100_0000_0000), constant(1, 0x200_0000_0000), add(2, 0, 1)], ret(2))]);
        let a = assign(&f);
        assert!(a.regs[0].is_some() && a.regs[1].is_some());
        assert_ne!(a.regs[0], a.regs[1]);
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_value_needed_after_a_call_gets_a_preserved_register() {
        let f = function(3, vec![block(0, vec![constant(0, 0x100_0000_0000), call(1, &[]), add(2, 0, 1)], ret(2))]);
        let a = assign(&f);
        assert!(ALLOC_REGS.contains(&a.regs[0].unwrap()), "{:?}", a.regs[0]);
        assert_eq!(a.saved_regs, vec![a.regs[0].unwrap()]);
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn values_that_never_cross_a_call_use_volatile_registers_and_save_nothing() {
        let f = function(3, vec![block(0, vec![constant(0, 0x100_0000_0000), constant(1, 0x200_0000_0000), add(2, 0, 1)], ret(2))]);
        let a = assign(&f);
        for v in 0..3 {
            assert!(VOLATILE_REGS.contains(&a.regs[v].unwrap()), "v{v} in {:?}", a.regs[v]);
        }
        assert!(a.saved_regs.is_empty());
    }

    #[test]
    fn a_register_is_reused_once_its_value_is_no_longer_needed() {
        // Thirty values, each needed only until the next is made, fit in one register:
        // a result may take over the register of an operand that is no longer needed.
        let mut instrs = vec![constant(0, 0x100_0000_0000)];
        for v in 1..30 {
            instrs.push(add(v, v - 1, v - 1));
        }
        let f = function(30, vec![block(0, instrs, ret(29))]);
        let a = assign(&f);
        let mut used: Vec<Reg> = a.regs.iter().map(|r| r.expect("every value fits")).collect();
        used.sort_by_key(|r| *r as u8);
        used.dedup();
        assert_eq!(used.len(), 1, "{used:?}");
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn more_values_than_registers_still_passes_the_check() {
        // Twenty values are all needed after the call, far more than there are registers.
        let mut instrs: Vec<Instr> = (0..20).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        instrs.push(call(20, &[]));
        let mut sum = 20;
        for v in 0..20 {
            instrs.push(add(21 + v, sum, v));
            sum = 21 + v;
        }
        let f = function(41, vec![block(0, instrs, ret(sum))]);
        let a = assign(&f);
        let kept = (0..20).filter(|&v| a.regs[v].is_some()).count();
        assert!(kept > 0 && kept <= ALLOC_REGS.len(), "{kept}");
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn a_loop_value_wins_a_register_over_values_outside_the_loop() {
        // Block 1 is a loop. Ten values are made before it and read after it, and one value
        // is updated inside it. With all of them needed across the loop's call, the value
        // used inside the loop must be among those that get a register.
        let mut before: Vec<Instr> = (0..10).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        before.push(constant(10, 0x100_0000_0000));
        let body = vec![call(11, &[]), add(10, 10, 11)];
        let mut after = Vec::new();
        let mut sum = 10;
        for v in 0..10 {
            after.push(add(12 + v, sum, v));
            sum = 12 + v;
        }
        let f = function(
            22,
            vec![
                block(0, before, Terminator::Jump(1)),
                block(1, body, Terminator::Branch { cond: 10, then_bb: 1, else_bb: 2 }),
                block(2, after, ret(sum)),
            ],
        );
        let a = assign(&f);
        assert!(a.regs[10].is_some(), "the loop value was left without a register");
        assert_eq!(check_assignment(&f, &table(&a)), Ok(()));
    }

    #[test]
    fn the_same_function_always_gets_the_same_assignment() {
        let mut instrs: Vec<Instr> = (0..12).map(|v| constant(v, 0x100_0000_0000 + v as i64)).collect();
        instrs.push(call(12, &[0, 1]));
        for v in 0..11 {
            instrs.push(add(13 + v, v, v + 1));
        }
        let f = function(24, vec![block(0, instrs, ret(23))]);
        let (a, b) = (assign(&f), assign(&f));
        assert_eq!(a.regs, b.regs);
        assert_eq!(a.saved_regs, b.saved_regs);
    }
}
