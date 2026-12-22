//! A `match` on whole texts as a table: which of the texts one is, by a hash that sends each to a
//! place of its own, found when compiling, and one look at what is there.
//!
//! The hash is of two words that between them hold every byte of a text of up to 16: its first and its
//! last eight, which lie over each other in a shorter one, so nothing past the text is read. The
//! place holds the same words and the length, and where they agree the text is that one; a longer one
//! is then compared in full.

use super::*;

/// How many texts are worth a table: fewer are as soon compared, a word or two each. Where every arm
/// is a constant they are fewer still, for the place found is then looked up and not jumped by.
pub(super) const FEWEST: usize = 9;
pub(super) const FEWEST_OF_CONSTANTS: usize = 4;
/// The most texts one multiplication is looked for to tell apart. More have a second one, by which
/// group of them a text falls in.
const ONE_LEVEL: usize = 24;
/// How often a table of one size is tried.
const TRIES: u64 = 4096;

/// The words of a text and its length; `wide` where some text of the table is longer than 8. In a
/// table with none, a text of 4 or more is in the first word alone.
fn words(text: &[u8], wide: bool) -> [u64; 3] {
    let n = text.len();
    let half = |at: usize| u32::from_le_bytes(text[at..at + 4].try_into().unwrap()) as u64;
    let word = |at: usize| u64::from_le_bytes(text[at..at + 8].try_into().unwrap());
    match n {
        0 => [0, 0, 0],
        1..=3 => [text[0] as u64 | (text[n / 2] as u64) << 8 | (text[n - 1] as u64) << 16, 0, n as u64],
        4..=8 => [half(0) | half(n - 4) << 32, 0, n as u64],
        _ if wide => [word(0), word(n - 8), n as u64],
        _ => unreachable!("no text of the table is so long"),
    }
}

pub(super) struct TextTable {
    /// Where each text is, as they were given.
    pub(super) places: Vec<usize>,
    pub(super) size: usize,
    /// What the words and the length are multiplied by; 0 for one that is not needed.
    by: [u64; 3],
    /// The second multiplication, by the group a text falls in; none is needed for few.
    groups: Vec<u32>,
    wide: bool,
    shortest: usize,
    longest: usize,
    keys: Vec<[u64; 3]>,
}

fn next_number(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let z = (*state ^ (*state >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

/// The top `bits` of `h`.
fn top(h: u64, bits: u32) -> usize {
    if bits == 0 { 0 } else { (h >> (64 - bits)) as usize }
}

impl TextTable {
    /// A table of `texts`, no two alike and none empty.
    pub(super) fn of(texts: &[Vec<u8>]) -> Option<TextTable> {
        let (shortest, longest) = (texts.iter().map(Vec::len).min()?, texts.iter().map(Vec::len).max()?);
        let wide = longest > 8;
        let keys: Vec<[u64; 3]> = texts.iter().map(|t| words(t, wide)).collect();
        // The fewest of the words and the length that tell them apart. Texts longer than 16 may be
        // told apart by none.
        let apart = |of: [bool; 3]| {
            let mut seen = HashSet::default();
            keys.iter().all(|k| seen.insert([0, 1, 2].map(|i| if of[i] { k[i] } else { 0 })))
        };
        let of = [[true, false, false], [true, false, true], [true, true, false], [true, true, true]].into_iter().find(|&of| apart(of))?;
        let mut state = 0;
        let mut size = keys.len().next_power_of_two();
        for _ in 0..4 {
            let bits = size.trailing_zeros();
            for _ in 0..TRIES {
                let by = of.map(|of| if of { next_number(&mut state) | 1 } else { 0 });
                let hashes: Vec<u64> = keys.iter().map(|k| (0..3).fold(0u64, |h, i| h.wrapping_add(k[i].wrapping_mul(by[i])))).collect();
                let found = if keys.len() <= ONE_LEVEL { all_apart(&hashes, bits).map(|places| (places, Vec::new())) } else { in_groups(&hashes, bits) };
                if let Some((places, groups)) = found {
                    return Some(TextTable { places, size, by, groups, wide, shortest, longest, keys });
                }
                if keys.len() > ONE_LEVEL {
                    break;
                }
            }
            size *= 2;
        }
        None
    }

    fn row(&self) -> usize {
        if self.wide { 24 } else { 16 }
    }

    /// The rows, each a text's words and its length; a place with no text has a length none has.
    fn data(&self) -> Vec<u8> {
        let mut rows = vec![[0, 0, u64::MAX]; self.size];
        for (&at, k) in self.places.iter().zip(&self.keys) {
            rows[at] = *k;
        }
        let kept = |r: &[u64; 3]| if self.wide { r.to_vec() } else { vec![r[0], r[2]] };
        rows.iter().flat_map(kept).flat_map(u64::to_le_bytes).collect()
    }
}

fn all_apart(hashes: &[u64], bits: u32) -> Option<Vec<usize>> {
    let mut taken = vec![false; 1 << bits];
    hashes.iter().map(|&h| (!std::mem::replace(&mut taken[top(h, bits)], true)).then(|| top(h, bits))).collect()
}

/// Each group's own multiplier, the largest groups placed first, while there is the most room.
fn in_groups(hashes: &[u64], bits: u32) -> Option<(Vec<usize>, Vec<u32>)> {
    let count = (hashes.len() / 3).next_power_of_two();
    let mut groups: Vec<(usize, Vec<usize>)> = (0..count).map(|g| (g, Vec::new())).collect();
    for (i, &h) in hashes.iter().enumerate() {
        groups[top(h, count.trailing_zeros())].1.push(i);
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.1.len()));
    let mut taken = vec![false; 1 << bits];
    let (mut places, mut by) = (vec![0; hashes.len()], vec![1; count]);
    for (g, of) in groups {
        let mut state = g as u64;
        let mut tries = 0;
        by[g] = loop {
            tries += 1;
            if tries > 16 * TRIES {
                return None;
            }
            let m = next_number(&mut state) as u32 | 1;
            let at: Vec<usize> = of.iter().map(|&i| top(hashes[i].wrapping_mul(m as u64), bits)).collect();
            if at.iter().enumerate().all(|(k, &p)| !taken[p] && !at[..k].contains(&p)) {
                for (&i, p) in of.iter().zip(at) {
                    taken[p] = true;
                    places[i] = p;
                }
                break m;
            }
        };
    }
    Some((places, by))
}

impl IrLowerer<'_> {
    /// Data of the compiler's own, that nothing changes.
    fn read_only(&mut self, name: &str, bytes: Vec<u8>) -> GlobalId {
        let id = self.globals.len();
        self.globals.push(IrGlobal {
            id,
            name: format!("__{name}_{id}"),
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
        id
    }
}

impl<'b, 'a> FnBuilder<'b, 'a> {
    fn binary(&mut self, op: BinaryOp, lhs: VReg, rhs: VReg) -> VReg {
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed: false });
        dst
    }

    fn read(&mut self, at: VReg, off: i64, size: MemSize) -> VReg {
        let addr = self.moved_by(at, off);
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::Load { dst, addr, size, signed: false });
        dst
    }

    /// The place in `t` of the text at `from`, `len` long, in the block gone on in; to `miss` where it
    /// is none of the table's, or is longer than 16 and only might be.
    pub(super) fn lower_text_place(&mut self, t: &TextTable, from: VReg, len: VReg, miss: BlockId) -> VReg {
        let over = self.moved_by(len, -(t.shortest as i64));
        let fits = self.number(BinaryOp::Le, over, (t.longest - t.shortest) as i64, false);
        let on = self.new_block();
        self.set_term(Terminator::Branch { cond: fits, then_bb: on, else_bb: miss });
        self.cur_bb = on;
        // The words, read as `words` reads them.
        let (first, last) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
        let done = self.new_block();
        let kinds: Vec<usize> = [(1, 3), (4, 8), (9, usize::MAX)].into_iter().filter(|&(least, most)| t.longest >= least && t.shortest <= most).map(|k| k.1).collect();
        for (i, &most) in kinds.iter().enumerate() {
            let next = if i + 1 < kinds.len() { Some(self.new_block()) } else { None };
            if let Some(next) = next {
                let here = self.new_block();
                let short = self.number(BinaryOp::Le, len, most as i64, false);
                self.set_term(Terminator::Branch { cond: short, then_bb: here, else_bb: next });
                self.cur_bb = here;
            }
            let end = self.binary(BinaryOp::Add, from, len);
            let (a, b) = match most {
                3 => {
                    let half = self.number(BinaryOp::Shr, len, 1, false);
                    let middle = self.binary(BinaryOp::Add, from, half);
                    let (p, q, r) = (self.read(from, 0, MemSize::B1), self.read(middle, 0, MemSize::B1), self.read(end, -1, MemSize::B1));
                    let (q, r) = (self.number(BinaryOp::Shl, q, 8, false), self.number(BinaryOp::Shl, r, 16, false));
                    let pq = self.binary(BinaryOp::BitOr, p, q);
                    (self.binary(BinaryOp::BitOr, pq, r), None)
                }
                8 => {
                    let (p, q) = (self.read(from, 0, MemSize::B4), self.read(end, -4, MemSize::B4));
                    let q = self.number(BinaryOp::Shl, q, 32, false);
                    (self.binary(BinaryOp::BitOr, p, q), None)
                }
                _ => (self.read(from, 0, MemSize::B8), Some(self.read(end, -8, MemSize::B8))),
            };
            self.emit(Instr::Copy { dst: first, src: a });
            if t.wide {
                match b {
                    Some(b) => self.emit(Instr::Copy { dst: last, src: b }),
                    None => self.emit(Instr::ConstInt { dst: last, val: 0 }),
                }
            }
            self.set_term(Terminator::Jump(done));
            self.cur_bb = next.unwrap_or(done);
        }
        let mut hash = None;
        for (of, by) in [first, last, len].into_iter().zip(t.by) {
            if by != 0 {
                let part = self.number(BinaryOp::Mul, of, by as i64, false);
                hash = Some(match hash {
                    Some(h) => self.binary(BinaryOp::Add, h, part),
                    None => part,
                });
            }
        }
        let mut hash = hash.expect("something tells the texts apart");
        if !t.groups.is_empty() {
            let group = self.number(BinaryOp::Shr, hash, 64 - t.groups.len().trailing_zeros() as i64, false);
            let bytes = t.groups.iter().flat_map(|g| g.to_le_bytes()).collect();
            let global_id = self.lowerer.read_only("text_groups", bytes);
            let at = self.new_vreg(IrTy::I64);
            self.emit(Instr::GlobalAddr { dst: at, global_id });
            let off = self.number(BinaryOp::Shl, group, 2, false);
            let at = self.binary(BinaryOp::Add, at, off);
            let by = self.read(at, 0, MemSize::B4);
            hash = self.binary(BinaryOp::Mul, hash, by);
        }
        let place = self.number(BinaryOp::Shr, hash, 64 - t.size.trailing_zeros() as i64, false);
        let global_id = self.lowerer.read_only("text_table", t.data());
        let at = self.new_vreg(IrTy::I64);
        self.emit(Instr::GlobalAddr { dst: at, global_id });
        let off = self.number(BinaryOp::Mul, place, t.row() as i64, false);
        let row = self.binary(BinaryOp::Add, at, off);
        // One branch for all of it: what differs is or-ed together.
        let mut differs = None;
        let held = if t.wide { vec![first, last, len] } else { vec![first, len] };
        for (i, v) in held.into_iter().enumerate() {
            let there = self.read(row, 8 * i as i64, MemSize::B8);
            let d = self.binary(BinaryOp::BitXor, there, v);
            differs = Some(match differs {
                Some(so_far) => self.binary(BinaryOp::BitOr, so_far, d),
                None => d,
            });
        }
        let same = self.number(BinaryOp::Eq, differs.expect("a row has words"), 0, false);
        let hit = self.new_block();
        self.set_term(Terminator::Branch { cond: same, then_bb: hit, else_bb: miss });
        self.cur_bb = hit;
        if !self.lowerer.debug_checks {
            self.emit(Instr::Below { val: place, n: t.size as i64 });
        }
        place
    }
}
