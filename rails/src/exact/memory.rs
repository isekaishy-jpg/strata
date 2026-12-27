//! The exact engine's memory (REFERENCE.md §12): every value the program can reach is a block of its
//! own, and an address is the block's number in its top 32 bits and an offset in the bottom 32.
//! Arithmetic on an address stays in its block, so every access is checked against the one block
//! it was made from: that it is still live, that the bytes lie inside it, and that each has been
//! written. A block's number is never used twice, so an address into a block that is gone is
//! always known to be one.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

/// Where something happened: the function, and the file and line of the statement it was in;
/// and when that is in `std`, the nearest call from the program's own code that led there.
/// Its names are shared, made once for the whole run: every block records one (BUG 253).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub function: Rc<str>,
    pub file: Rc<str>,
    pub line: u32,
    pub from: Option<Rc<Place>>,
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.file.is_empty() {
            write!(f, "{}", self.function)?;
        } else if self.function.is_empty() {
            write!(f, "{}:{}", self.file, self.line)?;
        } else {
            write!(f, "{} ({}:{})", self.function, self.file, self.line)?;
        }
        if let Some(from) = &self.from {
            write!(f, ", called from {from}")?;
        }
        Ok(())
    }
}

/// Which of Windows' allocators made a block: each must be freed by its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Heap,
    Local,
    Global,
    CoTask,
    Virtual,
    Environment,
}

impl Source {
    pub fn alloc_name(self) -> &'static str {
        match self {
            Source::Heap => "HeapAlloc",
            Source::Local => "LocalAlloc",
            Source::Global => "GlobalAlloc",
            Source::CoTask => "CoTaskMemAlloc",
            Source::Virtual => "VirtualAlloc",
            Source::Environment => "GetEnvironmentStringsW",
        }
    }

    pub fn free_name(self) -> &'static str {
        match self {
            Source::Heap => "HeapFree",
            Source::Local => "LocalFree",
            Source::Global => "GlobalFree",
            Source::CoTask => "CoTaskMemFree",
            Source::Virtual => "VirtualFree",
            Source::Environment => "FreeEnvironmentStringsW",
        }
    }
}

/// What a block holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A local, a parameter or a value the compiler keeps for a moment, in a call's frame.
    Stack(Option<Rc<str>>),
    /// A block from one of the allocators (`HeapAlloc`, `LocalAlloc`, `VirtualAlloc` ...).
    Heap(Source),
    /// A module-level value.
    Global(String),
    /// A string constant, and the other constant data the compiler made.
    Constant,
}

impl Kind {
    pub fn describe(&self) -> String {
        match self {
            Kind::Stack(Some(name)) => format!("the stack slot of {name}"),
            Kind::Stack(None) => "a stack slot".to_string(),
            Kind::Heap(Source::Heap) => "a heap block".to_string(),
            Kind::Heap(s) => format!("a block from {}", s.alloc_name()),
            Kind::Global(name) => format!("the module-level `{name}`"),
            Kind::Constant => "constant data".to_string(),
        }
    }
}

pub struct Block {
    pub bytes: Vec<u8>,
    /// Whether each byte has been written: 1 or 0.
    pub init: Vec<u8>,
    pub kind: Kind,
    pub writable: bool,
    pub made: Place,
}

/// How many ended locals are remembered; one longer gone is told as a call's that has returned.
const ENDED_KEPT: usize = 4096;

/// A heap block that is gone: what it was, where it was made and where it was freed.
pub struct Gone {
    pub kind: Kind,
    pub size: usize,
    pub made: Place,
    pub freed: Place,
}

/// Why an access was refused.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    Null { write: bool },
    /// An address in no block, as an integer made into a pointer may be.
    Nowhere { addr: u64, write: bool },
    /// A heap block that was freed.
    Freed { what: String, size: usize, made: Box<Place>, freed: Box<Place>, write: bool },
    /// A stack block whose call has returned.
    Returned { write: bool },
    /// A local whose block ended, or a loop's turn, while its call goes on.
    Ended { what: String, made: Box<Place>, write: bool },
    Outside { what: String, size: usize, at: i64, len: usize, write: bool, made: Box<Place> },
    ReadOnly { what: String },
    /// A read of bytes never written.
    Unwritten { what: String, at: usize, made: Box<Place> },
}

impl Fault {
    pub fn message(&self) -> String {
        let verb = |write: bool| if write { "writes" } else { "reads" };
        match self {
            Fault::Null { write } => format!("{} through a null pointer", verb(*write)),
            Fault::Nowhere { addr, write } => format!("{} through address {addr:#x}, which is in no block the program has", verb(*write)),
            Fault::Freed { what, size, made, freed, write } => {
                format!("{} {what} of {size} bytes after it was freed; it was made in {made} and freed in {freed}", verb(*write))
            }
            Fault::Ended { what, made, write } => {
                format!("{} {what} after the block it belongs to ended; it was made in {made}", verb(*write))
            }
            Fault::Returned { write } => format!("{} a stack slot of a call that has returned", verb(*write)),
            Fault::Outside { what, size, at, len, write, made } => format!(
                "{} {len} byte{} at offset {at} of {what}, which has {size}; it was made in {made}",
                verb(*write),
                if *len == 1 { "" } else { "s" }
            ),
            Fault::ReadOnly { what } => format!("writes to {what}, which is read-only"),
            Fault::Unwritten { what, at, made } => {
                format!("reads byte {at} of {what}, which was never written; it was made in {made}")
            }
        }
    }
}

/// Block numbers as their own hash: they are handed out in order, so they spread well already.
#[derive(Default)]
pub struct Plain(u64);

impl Hasher for Plain {
    fn finish(&self) -> u64 {
        self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 << 8) | b as u64;
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = n as u64;
    }
}

type Map<V> = HashMap<u32, V, BuildHasherDefault<Plain>>;

/// The tags of addresses that are not in memory: functions, foreign functions and handles. Each
/// has the top bit set, which no block's address has (block numbers stay below 2^31).
pub const FN_TAG: u64 = 0xFFFF_0000_0000_0000;
pub const EXTERN_TAG: u64 = 0xFFFE_0000_0000_0000;
pub const HANDLE_TAG: u64 = 0xFFFD_0000_0000_0000;
pub const TAG_MASK: u64 = 0xFFFF_0000_0000_0000;

/// Whether `addr` is a tag rather than an address in a block.
pub fn tagged(addr: u64) -> bool {
    addr >> 63 != 0
}

/// How many recent block numbers [`Memory`] keeps the place of, ahead of its map.
const CACHED: usize = 16;

pub struct Memory {
    /// The live blocks, where [`Memory::index`] finds them; a gone one leaves `None`, its place
    /// taken by the next made.
    slab: Vec<Option<Block>>,
    /// Each live block's place in the slab, by number, and the places free.
    place_of: Map<usize>,
    free_places: Vec<usize>,
    /// Recent block numbers and their places, by number modulo `CACHED`; 0 is no block.
    cache: [std::cell::Cell<(u32, usize)>; CACHED],
    gone: Map<Gone>,
    /// Locals whose blocks have ended, for the message: what each was and where it was made.
    ended: Map<(Kind, Place)>,
    next: u32,
}

impl Default for Memory {
    fn default() -> Self {
        Memory {
            slab: Vec::new(),
            place_of: Map::default(),
            free_places: Vec::new(),
            cache: std::array::from_fn(|_| std::cell::Cell::new((0, 0))),
            gone: Map::default(),
            ended: Map::default(),
            next: 1,
        }
    }
}

/// Which of up to 8 bytes, each 0 or 1, are 1: bit `i` for byte `i`.
fn gather(flags: &[u8]) -> u8 {
    let mut word = [0u8; 8];
    word[..flags.len()].copy_from_slice(flags);
    // Byte `i` (bit 8i) moves to bit 56 + i; no two land on one bit, so nothing carries.
    (u64::from_le_bytes(word).wrapping_mul(0x0102_0408_1020_4080) >> 56) as u8
}

impl Memory {
    /// Where block `id` is in the slab, if it is live.
    fn index(&self, id: u32) -> Option<usize> {
        let c = &self.cache[id as usize % CACHED];
        let (cached, at) = c.get();
        if cached == id && id != 0 {
            return Some(at);
        }
        let at = *self.place_of.get(&id)?;
        c.set((id, at));
        Some(at)
    }

    fn live(&self, id: u32) -> Option<&Block> {
        self.index(id).map(|i| self.slab[i].as_ref().expect("a live block's place holds it"))
    }

    fn live_mut(&mut self, id: u32) -> Option<&mut Block> {
        self.index(id).map(|i| self.slab[i].as_mut().expect("a live block's place holds it"))
    }

    /// Block `id` taken out of memory.
    fn take(&mut self, id: u32) -> Option<Block> {
        let at = self.place_of.remove(&id)?;
        let c = &self.cache[id as usize % CACHED];
        if c.get().0 == id {
            c.set((0, 0));
        }
        self.free_places.push(at);
        self.slab[at].take()
    }

    /// A new block of `size` bytes, its bytes unwritten unless `written`.
    pub fn alloc(&mut self, size: usize, kind: Kind, written: bool, made: Place) -> u64 {
        let id = self.next;
        self.next = self.next.checked_add(1).filter(|n| *n < 0x7FFF_FFFF).expect("rails ran out of block numbers");
        let writable = !matches!(kind, Kind::Constant);
        let block = Block { bytes: vec![0; size], init: vec![written as u8; size], kind, writable, made };
        let at = match self.free_places.pop() {
            Some(at) => {
                self.slab[at] = Some(block);
                at
            }
            None => {
                self.slab.push(Some(block));
                self.slab.len() - 1
            }
        };
        self.place_of.insert(id, at);
        (id as u64) << 32
    }

    /// A block holding `bytes`, all written.
    pub fn alloc_with(&mut self, bytes: Vec<u8>, kind: Kind, made: Place) -> u64 {
        let addr = self.alloc(0, kind, true, made);
        let b = self.live_mut((addr >> 32) as u32).unwrap();
        b.init = vec![1; bytes.len()];
        b.bytes = bytes;
        addr
    }

    pub fn set_writable(&mut self, addr: u64, writable: bool) {
        if let Some(b) = self.live_mut((addr >> 32) as u32) {
            b.writable = writable;
        }
    }

    /// A stack block whose call has returned.
    pub fn release(&mut self, addr: u64) {
        self.take((addr >> 32) as u32);
    }

    /// A local whose block has ended. What it was is kept for the message, the last few thousand of them.
    pub fn end(&mut self, addr: u64) {
        let id = (addr >> 32) as u32;
        if let Some(b) = self.take(id) {
            if self.ended.len() >= ENDED_KEPT {
                self.ended.clear();
            }
            self.ended.insert(id, (b.kind, b.made));
        }
    }

    pub fn block(&self, addr: u64) -> Option<&Block> {
        if tagged(addr) {
            return None;
        }
        self.live((addr >> 32) as u32)
    }

    /// The block `source` made that starts at `addr`, freed: or why it cannot be.
    pub fn free(&mut self, addr: u64, source: Source, at: Place) -> Result<usize, String> {
        let id = (addr >> 32) as u32;
        let (alloc, free) = (source.alloc_name(), source.free_name());
        if addr & 0xFFFF_FFFF != 0 || tagged(addr) {
            return match self.live(id) {
                Some(b) if !tagged(addr) => Err(format!(
                    "frees an address {} bytes into {}, not the start of a block {alloc} made; it was made in {}",
                    addr & 0xFFFF_FFFF,
                    b.kind.describe(),
                    b.made
                )),
                _ => Err(format!("frees address {addr:#x}, which {alloc} did not give out")),
            };
        }
        if let Some(g) = self.gone.get(&id) {
            return Err(format!(
                "frees {} of {} bytes a second time; it was made in {} and first freed in {}",
                g.kind.describe(),
                g.size,
                g.made,
                g.freed
            ));
        }
        match self.live(id) {
            Some(b) if b.kind == Kind::Heap(source) => {}
            Some(b) => {
                let how = match &b.kind {
                    Kind::Heap(other) => format!(", which {} made and {} must free", other.alloc_name(), other.free_name()),
                    _ => format!(", which {alloc} did not give out"),
                };
                return Err(format!("frees {} with {free}{how}; it was made in {}", b.kind.describe(), b.made));
            }
            None => return Err(format!("frees address {addr:#x}, which {alloc} did not give out")),
        }
        let b = self.take(id).unwrap();
        let size = b.bytes.len();
        self.gone.insert(id, Gone { kind: b.kind, size, made: b.made, freed: at });
        Ok(size)
    }

    /// The live blocks the allocators made, for the leaks at exit: what each is, its size and where
    /// it was made, oldest first.
    pub fn heap_blocks(&self) -> Vec<(String, usize, Place)> {
        let mut out: Vec<(u32, String, usize, Place)> = self
            .place_of
            .iter()
            .filter_map(|(id, &at)| {
                self.slab[at].as_ref().filter(|b| matches!(b.kind, Kind::Heap(_))).map(|b| (*id, b.kind.describe(), b.bytes.len(), b.made.clone()))
            })
            .collect();
        out.sort_by_key(|(id, _, _, _)| *id);
        out.into_iter().map(|(_, what, size, made)| (what, size, made)).collect()
    }

    /// The allocator that made the live block starting at `addr`, if one did.
    pub fn source_at(&self, addr: u64) -> Option<Source> {
        if addr & 0xFFFF_FFFF != 0 {
            return None;
        }
        match self.block(addr)?.kind {
            Kind::Heap(s) => Some(s),
            _ => None,
        }
    }

    /// The block's place in the slab and the offset of `len` bytes at `addr`.
    fn find(&self, addr: u64, len: usize, write: bool) -> Result<(usize, usize), Fault> {
        if addr == 0 {
            return Err(Fault::Null { write });
        }
        // An offset of 2^31 or more is an address below the start of the next block: subtracting
        // from an address borrows from its block's number.
        let raw = (addr & 0xFFFF_FFFF) as usize;
        let (id, at) = if raw >= 1 << 31 {
            (((addr >> 32) as u32).wrapping_add(1), raw as i64 - (1i64 << 32))
        } else {
            ((addr >> 32) as u32, raw as i64)
        };
        let found = if tagged(addr) { None } else { self.index(id) };
        let Some(place) = found else {
            if let Some(g) = self.gone.get(&id) {
                return Err(Fault::Freed { what: g.kind.describe(), size: g.size, made: Box::new(g.made.clone()), freed: Box::new(g.freed.clone()), write });
            }
            if !tagged(addr) && id != 0 && id < self.next {
                if let Some((kind, made)) = self.ended.get(&id) {
                    return Err(Fault::Ended { what: kind.describe(), made: Box::new(made.clone()), write });
                }
                return Err(Fault::Returned { write });
            }
            return Err(Fault::Nowhere { addr, write });
        };
        let b = self.slab[place].as_ref().expect("a live block's place holds it");
        // (A length may be any number: one that goes round is outside too.)
        if at < 0 || raw > b.bytes.len() || len > b.bytes.len() - raw {
            return Err(Fault::Outside { what: b.kind.describe(), size: b.bytes.len(), at, len, write, made: Box::new(b.made.clone()) });
        }
        if write && !b.writable {
            return Err(Fault::ReadOnly { what: b.kind.describe() });
        }
        Ok((place, raw))
    }

    /// The freed block `addr` is in, as a message says it.
    pub fn freed_at(&self, addr: u64) -> Option<String> {
        let g = self.gone.get(&((addr >> 32) as u32)).filter(|_| !tagged(addr))?;
        Some(format!("{} of {} bytes after it was freed; it was made in {} and freed in {}", g.kind.describe(), g.size, g.made, g.freed))
    }

    /// Whether the `len` bytes at `addr` are there to be written.
    pub fn may_write(&self, addr: u64, len: usize) -> Result<(), Fault> {
        self.find(addr, len, true).map(|_| ())
    }

    fn at(&self, place: usize) -> &Block {
        self.slab[place].as_ref().expect("a live block's place holds it")
    }

    fn at_mut(&mut self, place: usize) -> &mut Block {
        self.slab[place].as_mut().expect("a live block's place holds it")
    }

    /// `len` bytes at `addr` (1 to 8) as a little-endian number, and which of its bytes were
    /// written (bit `i` for byte `i`).
    pub fn load(&self, addr: u64, len: usize) -> Result<(u64, u8), Fault> {
        let (place, off) = self.find(addr, len, false)?;
        let b = self.at(place);
        let mut word = [0u8; 8];
        word[..len].copy_from_slice(&b.bytes[off..off + len]);
        Ok((u64::from_le_bytes(word), gather(&b.init[off..off + len])))
    }

    /// Like [`Memory::load`], refusing bytes never written.
    pub fn load_written(&self, addr: u64, len: usize) -> Result<u64, Fault> {
        let (v, mask) = self.load(addr, len)?;
        let full = if len == 8 { 0xFF } else { (1u8 << len) - 1 };
        if mask & full != full {
            let first = (0..len).find(|i| mask & (1 << i) == 0).unwrap_or(0);
            let b = self.block(addr).expect("just found");
            return Err(Fault::Unwritten { what: b.kind.describe(), at: (addr & 0xFFFF_FFFF) as usize + first, made: Box::new(b.made.clone()) });
        }
        Ok(v)
    }

    pub fn store(&mut self, addr: u64, len: usize, v: u64, mask: u8) -> Result<(), Fault> {
        let (place, off) = self.find(addr, len, true)?;
        let b = self.at_mut(place);
        b.bytes[off..off + len].copy_from_slice(&v.to_le_bytes()[..len]);
        for (i, flag) in b.init[off..off + len].iter_mut().enumerate() {
            *flag = (mask >> i) & 1;
        }
        Ok(())
    }

    /// The block that starts at `addr` has zeros where it was never written.
    pub fn fill(&mut self, addr: u64) {
        if let Ok((place, _)) = self.find(addr, 0, true) {
            let b = self.at_mut(place);
            for (byte, written) in b.bytes.iter_mut().zip(b.init.iter_mut()).filter(|(_, w)| **w == 0) {
                (*byte, *written) = (0, 1);
            }
        }
    }

    /// `len` bytes at `addr`, with which were written.
    pub fn read_bytes(&self, addr: u64, len: usize) -> Result<(Vec<u8>, Vec<u8>), Fault> {
        if len == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let (place, off) = self.find(addr, len, false)?;
        let b = self.at(place);
        Ok((b.bytes[off..off + len].to_vec(), b.init[off..off + len].to_vec()))
    }

    /// Like [`Memory::read_bytes`], refusing bytes never written.
    pub fn read_written(&self, addr: u64, len: usize) -> Result<Vec<u8>, Fault> {
        let (bytes, init) = self.read_bytes(addr, len)?;
        if let Some(i) = init.iter().position(|&w| w == 0) {
            let b = self.block(addr).expect("just read");
            return Err(Fault::Unwritten { what: b.kind.describe(), at: (addr & 0xFFFF_FFFF) as usize + i, made: Box::new(b.made.clone()) });
        }
        Ok(bytes)
    }

    pub fn write_bytes(&mut self, addr: u64, bytes: &[u8], init: &[u8]) -> Result<(), Fault> {
        if bytes.is_empty() {
            return Ok(());
        }
        let (place, off) = self.find(addr, bytes.len(), true)?;
        let b = self.at_mut(place);
        b.bytes[off..off + bytes.len()].copy_from_slice(bytes);
        b.init[off..off + bytes.len()].copy_from_slice(init);
        Ok(())
    }

    /// Copy `len` bytes, and whether each was written, from `src` to `dst`.
    pub fn copy(&mut self, dst: u64, src: u64, len: usize) -> Result<(), Fault> {
        if len == 0 {
            return Ok(());
        }
        let (from, s) = self.find(src, len, false)?;
        let (to, d) = self.find(dst, len, true)?;
        if from == to {
            let b = self.at_mut(to);
            b.bytes.copy_within(s..s + len, d);
            b.init.copy_within(s..s + len, d);
            return Ok(());
        }
        // Two places in the slab: split it to borrow both.
        let (a, b) = if from < to {
            let (lo, hi) = self.slab.split_at_mut(to);
            (lo[from].as_ref().unwrap(), hi[0].as_mut().unwrap())
        } else {
            let (lo, hi) = self.slab.split_at_mut(from);
            (hi[0].as_ref().unwrap(), lo[to].as_mut().unwrap())
        };
        b.bytes[d..d + len].copy_from_slice(&a.bytes[s..s + len]);
        b.init[d..d + len].copy_from_slice(&a.init[s..s + len]);
        Ok(())
    }

    pub fn zero(&mut self, dst: u64, len: usize) -> Result<(), Fault> {
        if len == 0 {
            return Ok(());
        }
        let (place, off) = self.find(dst, len, true)?;
        let b = self.at_mut(place);
        b.bytes[off..off + len].fill(0);
        b.init[off..off + len].fill(1);
        Ok(())
    }

    /// The heap block at `addr` made `size` bytes long, in place, as `HeapReAlloc` with
    /// `HEAP_REALLOC_IN_PLACE_ONLY` may when it shrinks.
    pub fn shrink(&mut self, addr: u64, size: usize) {
        if let Some(b) = self.live_mut((addr >> 32) as u32) {
            b.bytes.truncate(size);
            b.init.truncate(size);
        }
    }

    /// The size of the live block at `addr`, if it is one and `addr` its start.
    pub fn size_at_start(&self, addr: u64) -> Option<usize> {
        if addr & 0xFFFF_FFFF != 0 {
            return None;
        }
        self.block(addr).map(|b| b.bytes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> Place {
        Place { function: "main".into(), file: "a.str".into(), line: 3, from: None }
    }

    #[test]
    fn accesses_are_checked_against_their_block() {
        let mut m = Memory::default();
        let a = m.alloc(8, Kind::Heap(Source::Heap), false, at());
        assert!(matches!(m.load_written(a, 4), Err(Fault::Unwritten { at: 0, .. })));
        m.store(a, 4, 0x01020304, 0xF).unwrap();
        assert_eq!(m.load_written(a, 4), Ok(0x01020304));
        assert!(matches!(m.load(a + 6, 4), Err(Fault::Outside { at: 6, size: 8, .. })));
        assert!(matches!(m.load(a.wrapping_sub(1), 1), Err(Fault::Outside { at: -1, .. })));
        // A length that goes round, as a negative one made unsigned does.
        assert!(matches!(m.read_bytes(a + 4, usize::MAX - 2), Err(Fault::Outside { at: 4, .. })));
        assert_eq!(m.free(a, Source::Heap, at()), Ok(8));
        assert!(matches!(m.load(a, 1), Err(Fault::Freed { size: 8, .. })));
        assert!(m.free(a, Source::Heap, at()).unwrap_err().contains("a second time"));
        // Each allocator's blocks are freed by it alone.
        let l = m.alloc(8, Kind::Heap(Source::Local), false, at());
        let why = m.free(l, Source::Heap, at()).unwrap_err();
        assert!(why.contains("frees a block from LocalAlloc with HeapFree, which LocalAlloc made and LocalFree must free"), "{why}");
        assert_eq!(m.free(l, Source::Local, at()), Ok(8));
        let s = m.alloc(4, Kind::Stack(Some("`x`".into())), false, at());
        m.release(s);
        assert_eq!(m.load(s, 1), Err(Fault::Returned { write: false }));
        assert!(matches!(m.load(0x1234, 1), Err(Fault::Nowhere { .. })));
        assert_eq!(m.load(0, 1), Err(Fault::Null { write: false }));
    }

    #[test]
    fn written_flags_are_gathered_a_word_at_a_time() {
        assert_eq!(gather(&[1, 0, 1, 1]), 0b1101);
        assert_eq!(gather(&[1; 8]), 0xFF);
        assert_eq!(gather(&[0, 0, 0, 0, 0, 0, 0, 1]), 0x80);
    }

    #[test]
    fn copies_carry_what_was_written() {
        let mut m = Memory::default();
        let a = m.alloc(4, Kind::Heap(Source::Heap), false, at());
        let b = m.alloc(4, Kind::Heap(Source::Heap), false, at());
        m.store(a, 1, 7, 1).unwrap();
        m.copy(b, a, 4).unwrap();
        assert_eq!(m.load(b, 4), Ok((7, 0b0001)));
        let c = m.alloc_with(b"hi\0".to_vec(), Kind::Constant, at());
        assert!(matches!(m.store(c, 1, 0, 1), Err(Fault::ReadOnly { .. })));
        assert!(m.free(c, Source::Heap, at()).unwrap_err().contains("did not give out"));
        assert_eq!(m.heap_blocks().len(), 2);
    }
}
