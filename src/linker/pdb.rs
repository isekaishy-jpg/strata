//! The `.pdb` a `--debug` build names in its debug directory: functions, their statements' lines
//! (M258), their locals and the types of those, so Visual Studio, WinDbg and `dbghelp` show
//! Strata source and step through it.
//!
//! The layout follows the PDB format as LLVM documents and writes it (llvm.org/docs/PDB, and
//! `GSIStreamBuilder.cpp`, `PDBStringTableBuilder.cpp`): an MSF container of numbered streams.
//!
//! | Stream | Holds |
//! |---|---|
//! | 0 | the old directory (empty) |
//! | 1 | PDB info: version, GUID and age (matching the executable's `RSDS` record), named streams |
//! | 2, 4 | types (TPI) and ids (IPI) |
//! | 3 | DBI: the module, its section contribution, the section map, the source files |
//! | 5, 6 | the TPI and IPI hash streams |
//! | 7 | the module: its symbols (`S_GPROC32` ... `S_END` per function) and C13 line tables |
//! | 8, 9 | the global and public symbol hash streams |
//! | 10 | the symbol records the hash streams point into |
//! | 11 | the executable's section headers |
//! | 12 | `/names`, the string table the line tables name files by |

use crate::codegen::CompiledObject;

const BLOCK: usize = 4096;

/// What the PDB is written from.
pub struct PdbInput<'a> {
    pub obj: &'a CompiledObject,
    /// The functions of the object files joined with it, and where each is in the code: names alone.
    pub joined: &'a [(String, u32)],
    pub guid: [u8; 16],
    pub age: u32,
    /// The executable's section headers, 40 bytes each, `.text` first.
    pub section_headers: &'a [u8],
    /// The module's name, the program's own file name.
    pub module_name: &'a str,
    /// The types the module's locals use (`crate::debuginfo`).
    pub types: &'a [crate::debuginfo::DebugType],
}

// ---------------------------------------------------------------------- bytes

#[derive(Default)]
struct Buf(Vec<u8>);

impl Buf {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    fn cstr(&mut self, s: &str) {
        self.0.extend_from_slice(s.as_bytes());
        self.0.push(0);
    }
    /// A name in a record.
    fn name(&mut self, s: &str) {
        self.cstr(cut(s));
    }
    fn align(&mut self, to: usize) {
        while !self.0.len().is_multiple_of(to) {
            self.0.push(0);
        }
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn patch_u32(&mut self, at: usize, v: u32) {
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
}

/// As much of a name as a record is given, whose length is two bytes: a type made of types made of
/// types can have a name longer than that.
fn cut(name: &str) -> &str {
    &name[..name.floor_char_boundary(4000)]
}

/// `hashStringV1`: the PDB's hash of a name, for the GSI buckets and `/names`.
pub fn hash_v1(s: &[u8]) -> u32 {
    let mut r: u32 = 0;
    let words = s.len() / 4;
    for i in 0..words {
        r ^= u32::from_le_bytes(s[i * 4..i * 4 + 4].try_into().unwrap());
    }
    let mut rest = &s[words * 4..];
    if rest.len() >= 2 {
        r ^= u16::from_le_bytes([rest[0], rest[1]]) as u32;
        rest = &rest[2..];
    }
    if rest.len() == 1 {
        r ^= rest[0] as u32;
    }
    r |= 0x2020_2020;
    r ^= r >> 11;
    r ^ (r >> 16)
}

// ---------------------------------------------------------------------- symbols

/// A CodeView record: its length and kind, then `body`, padded to 4 bytes.
fn record(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut len = 2 + body.len();
    while !(len + 2).is_multiple_of(4) {
        len += 1;
    }
    let mut out = Vec::with_capacity(len + 2);
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(body);
    out.resize(len + 2, 0);
    out
}

const S_END: u16 = 0x0006;
const S_FRAMEPROC: u16 = 0x1012;
const S_OBJNAME: u16 = 0x1101;
const S_PUB32: u16 = 0x110E;
const S_GPROC32: u16 = 0x1110;
const S_REGREL32: u16 = 0x1111;
const S_BLOCK32: u16 = 0x1103;
const S_PROCREF: u16 = 0x1125;
const S_COMPILE3: u16 = 0x113C;
/// CodeView's number for RBP.
const CV_AMD64_RBP: u16 = 334;
const CV_AMD64_RSP: u16 = 335;

/// The string table `/names`: offset 0 is the empty string.
struct Names {
    buf: Vec<u8>,
    at: crate::quick::HashMap<String, u32>,
}

impl Names {
    fn new() -> Self {
        Names { buf: vec![0], at: std::iter::once((String::new(), 0)).collect() }
    }
    fn add(&mut self, s: &str) -> u32 {
        if let Some(&o) = self.at.get(s) {
            return o;
        }
        let o = self.buf.len() as u32;
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
        self.at.insert(s.to_string(), o);
        o
    }
    /// The `/names` stream: header, strings, a hash table of their offsets, and their count.
    fn stream(&self) -> Vec<u8> {
        let mut b = Buf::default();
        b.u32(0xEFFE_EFFE);
        b.u32(1);
        b.u32(self.buf.len() as u32);
        b.bytes(&self.buf);
        let count = self.at.len() as u32;
        // The reference grows its table by half again whenever it is three-quarters full.
        let mut buckets: u32 = 1;
        let mut n = 0;
        while n < count {
            n += 1;
            if buckets * 3 / 4 < n {
                buckets = buckets * 3 / 2 + 1;
            }
        }
        let mut table = vec![0u32; buckets as usize];
        let mut entries: Vec<(&String, &u32)> = self.at.iter().collect();
        entries.sort_by_key(|e| *e.1);
        for (s, &off) in entries {
            if off == 0 {
                continue;
            }
            let h = hash_v1(s.as_bytes());
            for i in 0..buckets {
                let slot = ((h + i) % buckets) as usize;
                if table[slot] == 0 {
                    table[slot] = off;
                    break;
                }
            }
        }
        b.u32(buckets);
        for t in table {
            b.u32(t);
        }
        b.u32(count);
        b.0
    }
}

/// A GSI hash stream part (`GSIStreamBuilder::finalizeBuckets`), for `(name, offset of its
/// record in the symbol record stream)` pairs.
fn gsi_hash(records: &[(String, u32)]) -> Vec<u8> {
    const BUCKETS: usize = 4096;
    let mut order: Vec<(usize, usize)> = records.iter().enumerate().map(|(i, (n, _))| ((hash_v1(n.as_bytes()) as usize) % BUCKETS, i)).collect();
    let cmp_names = |a: &str, b: &str| -> std::cmp::Ordering {
        if a.len() != b.len() {
            return a.len().cmp(&b.len());
        }
        if a.is_ascii() && b.is_ascii() {
            a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
        } else {
            a.as_bytes().cmp(b.as_bytes())
        }
    };
    order.sort_by(|x, y| {
        x.0.cmp(&y.0)
            .then_with(|| cmp_names(&records[x.1].0, &records[y.1].0))
            .then_with(|| records[x.1].1.cmp(&records[y.1].1))
    });
    let mut b = Buf::default();
    b.u32(0xFFFF_FFFF);
    b.u32(0xEFFE_0000 + 19990810);
    b.u32((records.len() * 8) as u32);
    let mut starts = vec![None; BUCKETS];
    for (k, &(bucket, _)) in order.iter().enumerate() {
        starts[bucket].get_or_insert(k);
    }
    let nonempty = starts.iter().filter(|s| s.is_some()).count();
    let words = BUCKETS.div_ceil(32) + 1;
    b.u32((words * 4 + nonempty * 4) as u32);
    for &(_, i) in &order {
        b.u32(records[i].1 + 1);
        b.u32(1);
    }
    for w in 0..words {
        let mut word = 0u32;
        for j in 0..32 {
            let bucket = w * 32 + j;
            if bucket < BUCKETS && starts[bucket].is_some() {
                word |= 1 << j;
            }
        }
        b.u32(word);
    }
    for s in starts.iter().flatten() {
        b.u32((*s * 12) as u32);
    }
    b.0
}

// ---------------------------------------------------------------------- types

/// A type record: its length and kind, then `body`, padded to 4 bytes with the bytes
/// `0xF3 0xF2 0xF1` that say how much padding is left.
fn type_record(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(body);
    pad_leaf(&mut out);
    let len = (out.len() - 2) as u16;
    out[0..2].copy_from_slice(&len.to_le_bytes());
    out
}

/// Pad to 4 bytes with LF_PAD bytes.
fn pad_leaf(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        let left = 4 - out.len() % 4;
        out.push(0xF0 + left as u8);
    }
}

/// A number in a type record: two bytes below 0x8000, or a leaf kind then the number.
fn numeric(b: &mut Buf, v: u64) {
    if v < 0x8000 {
        b.u16(v as u16);
    } else if v <= u32::MAX as u64 {
        b.u16(0x8004);
        b.u32(v as u32);
    } else {
        b.u16(0x800A);
        b.bytes(&v.to_le_bytes());
    }
}

const LF_POINTER: u16 = 0x1002;
const LF_FIELDLIST: u16 = 0x1203;
const LF_ARRAY: u16 = 0x1503;
const LF_STRUCTURE: u16 = 0x1505;
const LF_MEMBER: u16 = 0x150D;
const LF_BITFIELD: u16 = 0x1205;
/// `unsigned char`, and the 64-bit unsigned index type arrays are indexed by.
const T_UCHAR: u32 = 0x20;
const T_UQUAD: u32 = 0x23;

/// The TPI records for `types`, in order, and each type's index.
fn type_records(types: &[crate::debuginfo::DebugType]) -> (Vec<Vec<u8>>, Vec<u32>) {
    use crate::debuginfo::DebugType as D;
    let mut records: Vec<Vec<u8>> = Vec::new();
    let mut index: Vec<u32> = Vec::with_capacity(types.len());
    let push = |records: &mut Vec<Vec<u8>>, r: Vec<u8>| -> u32 {
        records.push(r);
        0x1000 + records.len() as u32 - 1
    };
    for t in types {
        let ix = match t {
            D::Int { bytes, signed } => match (bytes, signed) {
                (1, true) => 0x68,
                (1, false) => 0x69,
                (2, true) => 0x72,
                (2, false) => 0x73,
                (4, true) => 0x74,
                (4, false) => 0x75,
                (_, true) => 0x76,
                (_, false) => 0x77,
            },
            D::Float { bytes } => if *bytes == 4 { 0x40 } else { 0x41 },
            D::Bool => 0x30,
            D::Ptr(e) => {
                let target = index[*e];
                // A basic type's own pointer is a mark on its number, and there is one mark: a
                // pointer to that is a record.
                if target < 0x600 {
                    0x600 | target
                } else {
                    let mut b = Buf::default();
                    b.u32(target);
                    b.u32(0x0C | (8 << 13)); // a 64-bit pointer of 8 bytes
                    push(&mut records, type_record(LF_POINTER, &b.0))
                }
            }
            D::Array { elem, bytes, .. } => {
                let mut b = Buf::default();
                b.u32(index[*elem]);
                b.u32(T_UQUAD);
                numeric(&mut b, *bytes);
                b.cstr("");
                push(&mut records, type_record(LF_ARRAY, &b.0))
            }
            D::BitField { base, length, position } => {
                let mut b = Buf::default();
                b.u32(index[*base]);
                b.bytes(&[*length, *position]);
                push(&mut records, type_record(LF_BITFIELD, &b.0))
            }
            D::Opaque { bytes } => {
                if *bytes == 0 {
                    0x03 // void
                } else {
                    let mut b = Buf::default();
                    b.u32(T_UCHAR);
                    b.u32(T_UQUAD);
                    numeric(&mut b, *bytes);
                    b.cstr("");
                    push(&mut records, type_record(LF_ARRAY, &b.0))
                }
            }
            D::ForwardRecord { name } => {
                let mut b = Buf::default();
                b.u16(0);
                b.u16(0x80); // a forward reference
                b.u32(0);
                b.u32(0);
                b.u32(0);
                numeric(&mut b, 0);
                b.name(name);
                push(&mut records, type_record(LF_STRUCTURE, &b.0))
            }
            D::Record { name, bytes, fields } => {
                let mut list = Vec::new();
                let mut listed = 0u16;
                for (fname, off, fty) in fields {
                    let mut m = Buf::default();
                    m.u16(LF_MEMBER);
                    m.u16(3); // public
                    m.u32(index[*fty]);
                    numeric(&mut m, *off);
                    m.name(fname);
                    list.extend_from_slice(&m.0);
                    pad_leaf(&mut list);
                    listed += 1;
                    // A field list longer than a record can hold is cut short.
                    if list.len() > 0xE000 {
                        break;
                    }
                }
                let fl = push(&mut records, type_record(LF_FIELDLIST, &list));
                let mut b = Buf::default();
                b.u16(listed);
                b.u16(0);
                b.u32(fl);
                b.u32(0);
                b.u32(0);
                numeric(&mut b, *bytes);
                b.name(name);
                push(&mut records, type_record(LF_STRUCTURE, &b.0))
            }
        };
        index.push(ix);
    }
    (records, index)
}

/// JamCRC: a CRC-32 from 0 with no final inversion (`hashBufferV8`).
fn jam_crc(data: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    crc
}

/// A type record's hash: its name for a complete record, otherwise its bytes (LLVM's
/// `hashTypeRecord`).
fn type_hash(r: &[u8]) -> u32 {
    let kind = u16::from_le_bytes([r[2], r[3]]);
    if kind == LF_STRUCTURE {
        let props = u16::from_le_bytes([r[6], r[7]]);
        if props & 0x80 == 0 {
            // count, props, fieldlist, derived, vshape, then the size and the name.
            let mut at = 4 + 2 + 2 + 12;
            let leaf = u16::from_le_bytes([r[at], r[at + 1]]);
            at += match leaf {
                0x8004 => 6,
                0x800A => 10,
                _ => 2,
            };
            let end = r[at..].iter().position(|&c| c == 0).map_or(r.len(), |p| at + p);
            return hash_v1(&r[at..end]);
        }
    }
    jam_crc(r)
}

// ---------------------------------------------------------------------- the container

/// Lay out `streams` in an MSF file with 4 KiB blocks.
fn msf(streams: &[Vec<u8>]) -> Vec<u8> {
    // Blocks 1 and 2 of every 4096 hold the free block maps.
    let mut next = 3usize;
    let mut take = || {
        while next % BLOCK == 1 || next % BLOCK == 2 {
            next += 1;
        }
        let b = next;
        next += 1;
        b
    };
    let mut placed: Vec<Vec<usize>> = Vec::new();
    for s in streams {
        placed.push((0..s.len().div_ceil(BLOCK)).map(|_| take()).collect());
    }
    let mut dir = Buf::default();
    dir.u32(streams.len() as u32);
    for s in streams {
        dir.u32(s.len() as u32);
    }
    for blocks in &placed {
        for &bl in blocks {
            dir.u32(bl as u32);
        }
    }
    let dir_blocks: Vec<usize> = (0..dir.len().div_ceil(BLOCK)).map(|_| take()).collect();
    let map_block = take();
    let num_blocks = next;

    let mut file = vec![0u8; num_blocks * BLOCK];
    let mut put = |block: usize, data: &[u8]| {
        file[block * BLOCK..block * BLOCK + data.len()].copy_from_slice(data);
    };
    for (s, blocks) in streams.iter().zip(&placed) {
        for (k, &bl) in blocks.iter().enumerate() {
            put(bl, &s[k * BLOCK..((k + 1) * BLOCK).min(s.len())]);
        }
    }
    for (k, &bl) in dir_blocks.iter().enumerate() {
        put(bl, &dir.0[k * BLOCK..((k + 1) * BLOCK).min(dir.len())]);
    }
    let mut map = Buf::default();
    for &bl in &dir_blocks {
        map.u32(bl as u32);
    }
    put(map_block, &map.0);
    // Every block is in use; the bits past the end say free.
    let mut fpm = vec![0xFFu8; num_blocks.div_ceil(BLOCK * 8) * BLOCK];
    for bl in 0..num_blocks {
        fpm[bl / 8] &= !(1 << (bl % 8));
    }
    for (k, chunk) in fpm.chunks(BLOCK).enumerate() {
        for which in [1, 2] {
            let bl = k * BLOCK + which;
            if bl < num_blocks {
                put(bl, chunk);
            }
        }
    }
    let mut sb = Buf::default();
    sb.bytes(b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0");
    sb.u32(BLOCK as u32);
    sb.u32(1);
    sb.u32(num_blocks as u32);
    sb.u32(dir.len() as u32);
    sb.u32(0);
    sb.u32(map_block as u32);
    put(0, &sb.0);
    file
}

// ---------------------------------------------------------------------- the PDB

/// The type stream (TPI or IPI) for `records` (each already a whole record), and its hash
/// stream: the records' hash values and an index of their offsets.
fn type_stream(records: &[Vec<u8>], hash_stream: u16) -> (Vec<u8>, Vec<u8>) {
    let mut body = Buf::default();
    let mut offsets = Vec::new();
    let mut hashes = Buf::default();
    for r in records {
        offsets.push(body.len() as u32);
        body.bytes(r);
        hashes.u32(type_hash(r) % 0x3FFFF);
    }
    let mut index = Buf::default();
    for (i, off) in offsets.iter().enumerate().step_by(64) {
        index.u32(0x1000 + i as u32);
        index.u32(*off);
    }
    let mut hash = Buf::default();
    let hash_values_at = 0;
    hash.bytes(&hashes.0);
    let index_at = hash.len();
    hash.bytes(&index.0);
    let mut h = Buf::default();
    h.u32(20040203);
    h.u32(56);
    h.u32(0x1000);
    h.u32(0x1000 + records.len() as u32);
    h.u32(body.len() as u32);
    h.u16(hash_stream);
    h.u16(0xFFFF);
    h.u32(4);
    h.u32(0x3FFFF);
    h.i32(hash_values_at);
    h.u32(hashes.len() as u32);
    h.i32(index_at as i32);
    h.u32(index.len() as u32);
    h.i32(hash.len() as i32);
    h.u32(0);
    h.bytes(&body.0);
    (h.0, hash.0)
}

/// A block of names not yet closed: where its record is, where its code starts in the function, and how many
/// scopes were open before it.
struct Open {
    at: usize,
    from: u32,
    holds: usize,
}

impl Open {
    /// End it, before the code at `to`, and tell its record so.
    fn close(&self, syms: &mut Buf, to: u32) {
        let end = syms.len() as u32;
        syms.bytes(&record(S_END, &[]));
        // After the record's length, its kind and the block it is in.
        syms.patch_u32(self.at + 8, end);
        syms.patch_u32(self.at + 12, to - self.from);
    }
}

/// The bytes of the `.pdb`.
pub fn write_pdb(input: &PdbInput) -> Vec<u8> {
    let obj = input.obj;
    let mut names = Names::new();
    let files: Vec<u32> = obj.files.iter().map(|f| names.add(f)).collect();

    // Types first: locals name them by index.
    let (type_records, local_types) = type_records(input.types);

    // ---- the module stream: symbols, then line tables
    let mut syms = Buf::default();
    syms.u32(4); // C13
    let mut objname = Buf::default();
    objname.u32(0);
    objname.cstr(input.module_name);
    syms.bytes(&record(S_OBJNAME, &objname.0));
    let mut comp = Buf::default();
    comp.u32(0); // language: C, as nothing is closer
    comp.u16(0xD0); // x64
    for v in [1u16, 6, 0, 0, 1, 6, 0, 0] {
        comp.u16(v);
    }
    comp.cstr("Strata");
    syms.bytes(&record(S_COMPILE3, &comp.0));

    let mut publics: Vec<(String, u16, u32)> = Vec::new(); // name, segment, offset
    let mut procrefs: Vec<(String, u32)> = Vec::new(); // name, offset of its S_GPROC32
    let mut lines = Buf::default();
    publics.extend(input.joined.iter().map(|(name, at)| (cut(name).to_string(), 1, *at)));
    for f in &obj.fn_symbols {
        let name = cut(&crate::diag::readable(&f.name)).to_string();
        publics.push((name.clone(), 1, f.offset as u32));
        if f.lines.is_empty() && f.locals.is_empty() {
            continue;
        }
        let at = syms.len() as u32;
        procrefs.push((name.clone(), at));
        let mut p = Buf::default();
        p.u32(0); // parent
        let end_patch = p.len();
        p.u32(0); // end, patched below
        p.u32(0); // next
        p.u32(f.size as u32);
        p.u32(f.unwind.prolog_size as u32);
        p.u32(f.size as u32);
        p.u32(0); // no function type
        p.u32(f.offset as u32);
        p.u16(1);
        p.u8(0);
        p.cstr(&name);
        let proc_at = syms.len();
        syms.bytes(&record(S_GPROC32, &p.0));
        let mut fp = Buf::default();
        fp.u32(f.frame_size);
        fp.u32(0);
        fp.u32(0);
        fp.u32(0);
        fp.u32(0);
        fp.u16(0);
        // What locals and parameters are found from: RSP or RBP.
        let by = if f.locals.iter().any(|l| l.from_rsp) { 1 } else { 2 };
        fp.u32((by << 14) | (by << 16));
        syms.bytes(&record(S_FRAMEPROC, &fp.0));
        // Each name where it can be read, as blocks in one another: from one statement's code to the next, the
        // blocks with a name that is gone are closed, and one is opened for the names that are new.
        let mut open: Vec<Open> = Vec::new();
        // The scopes that are open, each in the one before it, and the place there of each, counted from 1.
        let mut path: Vec<u32> = Vec::new();
        let mut place = vec![0usize; f.scopes.len()];
        for m in &f.lines {
            let mut new: Vec<u32> = Vec::new();
            let mut at_scope = m.scope;
            while at_scope != 0 && place[at_scope as usize] == 0 {
                new.push(at_scope);
                at_scope = f.scopes[at_scope as usize].0;
            }
            let mut kept = if at_scope == 0 { 0 } else { place[at_scope as usize] };
            while let Some(last) = open.pop_if(|_| path.len() > kept) {
                last.close(&mut syms, m.offset);
                // Of a block that is left in part, what stays is new again.
                new.extend(path[last.holds..].iter().take(kept.saturating_sub(last.holds)).rev());
                path.drain(last.holds..).for_each(|s| place[s as usize] = 0);
                kept = kept.min(last.holds);
            }
            if new.is_empty() {
                continue;
            }
            let mut b = Buf::default();
            b.u32(open.last().map_or(at, |o| o.at as u32)); // the block it is in, or the function
            b.u32(0); // its end and its length, told when it is closed
            b.u32(0);
            b.u32(f.offset as u32 + m.offset);
            b.u16(1);
            b.cstr("");
            open.push(Open { at: syms.len(), from: m.offset, holds: path.len() });
            syms.bytes(&record(S_BLOCK32, &b.0));
            for &s in new.iter().rev() {
                path.push(s);
                place[s as usize] = path.len();
                let Some(l) = f.scopes[s as usize].1.map(|l| &f.locals[l]) else { continue };
                let mut r = Buf::default();
                r.i32(l.offset);
                r.u32(local_types[l.ty]);
                r.u16(if l.from_rsp { CV_AMD64_RSP } else { CV_AMD64_RBP });
                r.name(&l.name);
                syms.bytes(&record(S_REGREL32, &r.0));
            }
        }
        open.into_iter().rev().for_each(|o| o.close(&mut syms, f.size as u32));
        let end_at = syms.len() as u32;
        syms.bytes(&record(S_END, &[]));
        // pEnd is the offset of the S_END, 4 bytes into the record (after its length and kind).
        syms.patch_u32(proc_at + 4 + end_patch, end_at);

        // One block of lines per run of one file: inlined code keeps its own.
        if !f.lines.is_empty() {
            let mut blocks: Vec<(u32, Vec<(u32, u32)>)> = Vec::new();
            for m in &f.lines {
                match blocks.last_mut() {
                    Some((file, ls)) if *file == m.file => ls.push((m.offset, m.line)),
                    _ => blocks.push((m.file, vec![(m.offset, m.line)])),
                }
            }
            let mut sub = Buf::default();
            sub.u32(f.offset as u32);
            sub.u16(1);
            sub.u16(0);
            sub.u32(f.size as u32);
            for (file, ls) in &blocks {
                sub.u32(*file * 8); // its entry in the checksum subsection
                sub.u32(ls.len() as u32);
                sub.u32(12 + 8 * ls.len() as u32);
                for &(off, line) in ls {
                    sub.u32(off);
                    // The number that tells a debugger of code that has no line, and to step over it.
                    let line = if line == 0 { 0xFE_EFEE } else { line };
                    sub.u32(line | 0x8000_0000);
                }
            }
            lines.u32(0xF2);
            lines.u32(sub.len() as u32);
            lines.bytes(&sub.0);
            lines.align(4);
        }
    }
    let sym_bytes = syms.len();
    let mut checks = Buf::default();
    for &f in &files {
        checks.u32(f);
        checks.u8(0);
        checks.u8(0);
        checks.align(4);
    }
    let mut c13 = Buf::default();
    c13.u32(0xF4);
    c13.u32(checks.len() as u32);
    c13.bytes(&checks.0);
    c13.bytes(&lines.0);
    let c13_bytes = c13.len();
    let mut module = syms;
    module.bytes(&c13.0);
    module.u32(0); // global refs

    // ---- symbol records: publics sorted by name, then globals
    publics.sort_by(|a, b| a.0.cmp(&b.0));
    let mut records = Buf::default();
    let mut pub_index = Vec::new();
    for (name, seg, off) in &publics {
        let at = records.len() as u32;
        let mut r = Buf::default();
        r.u32(2); // a function
        r.u32(*off);
        r.u16(*seg);
        r.cstr(name);
        records.bytes(&record(S_PUB32, &r.0));
        pub_index.push((name.clone(), at, *seg, *off));
    }
    let mut glob_index = Vec::new();
    for (name, at) in &procrefs {
        let rec_at = records.len() as u32;
        let mut r = Buf::default();
        r.u32(0);
        r.u32(*at);
        r.u16(1); // module 0, counted from 1
        r.cstr(name);
        records.bytes(&record(S_PROCREF, &r.0));
        glob_index.push((name.clone(), rec_at));
    }
    let globals = gsi_hash(&glob_index);
    let pub_hash = gsi_hash(&pub_index.iter().map(|(n, at, _, _)| (n.clone(), *at)).collect::<Vec<_>>());
    let mut by_addr: Vec<&(String, u32, u16, u32)> = pub_index.iter().collect();
    by_addr.sort_by(|a, b| (a.2, a.3, &a.0).cmp(&(b.2, b.3, &b.0)));
    let mut publics_stream = Buf::default();
    publics_stream.u32(pub_hash.len() as u32);
    publics_stream.u32((by_addr.len() * 4) as u32);
    for _ in 0..3 {
        publics_stream.u32(0);
    }
    publics_stream.u16(0);
    publics_stream.u16(0);
    publics_stream.u32(0);
    publics_stream.u32(0);
    publics_stream.bytes(&pub_hash);
    for p in by_addr {
        publics_stream.u32(p.1);
    }

    // ---- DBI
    let text_size = obj.text.len() as u32;
    let contrib = |b: &mut Buf| {
        b.u16(1);
        b.u16(0);
        b.i32(0);
        b.i32(text_size as i32);
        b.u32(0x6000_0020);
        b.u16(0);
        b.u16(0);
        b.u32(0);
        b.u32(0);
    };
    let mut modi = Buf::default();
    modi.u32(0);
    contrib(&mut modi);
    modi.u16(0);
    modi.u16(7); // the module stream
    modi.u32(sym_bytes as u32);
    modi.u32(0);
    modi.u32(c13_bytes as u32);
    modi.u16(obj.files.len() as u16);
    modi.u16(0);
    modi.u32(0);
    modi.u32(0);
    modi.u32(0);
    modi.cstr(input.module_name);
    modi.cstr(input.module_name);
    modi.align(4);
    let mut contribs = Buf::default();
    contribs.u32(0xEFFE_0000 + 19970605);
    contrib(&mut contribs);
    let nsect = input.section_headers.len() / 40;
    let mut secmap = Buf::default();
    secmap.u16(nsect as u16 + 1);
    secmap.u16(nsect as u16 + 1);
    for (i, h) in input.section_headers.chunks(40).enumerate() {
        let size = u32::from_le_bytes(h[8..12].try_into().unwrap());
        let chars = u32::from_le_bytes(h[36..40].try_into().unwrap());
        let mut flags = 0x8u16 | 0x100; // a 32-bit address; the frame is a selector
        if chars & 0x4000_0000 != 0 {
            flags |= 1;
        }
        if chars & 0x8000_0000 != 0 {
            flags |= 2;
        }
        if chars & 0x2000_0000 != 0 {
            flags |= 4;
        }
        secmap.u16(flags);
        secmap.u16(0);
        secmap.u16(0);
        secmap.u16(i as u16 + 1);
        secmap.u16(0xFFFF);
        secmap.u16(0xFFFF);
        secmap.u32(0);
        secmap.u32(size);
    }
    secmap.u16(0x208);
    secmap.u16(0);
    secmap.u16(0);
    secmap.u16(nsect as u16 + 1);
    secmap.u16(0xFFFF);
    secmap.u16(0xFFFF);
    secmap.u32(0);
    secmap.u32(0xFFFF_FFFF);
    let mut fileinfo = Buf::default();
    fileinfo.u16(1);
    fileinfo.u16(obj.files.len() as u16);
    fileinfo.u16(0);
    fileinfo.u16(obj.files.len() as u16);
    let mut fnames = Buf::default();
    for f in &obj.files {
        fileinfo.u32(fnames.len() as u32);
        fnames.cstr(f);
    }
    fileinfo.bytes(&fnames.0);
    fileinfo.align(4);
    let mut dbghdr = Buf::default();
    for i in 0..11 {
        dbghdr.u16(if i == 5 { 11 } else { 0xFFFF });
    }
    let mut dbi = Buf::default();
    dbi.i32(-1);
    dbi.u32(19990903);
    dbi.u32(input.age);
    dbi.u16(8); // globals
    dbi.u16(0x8E00); // 14.0, the new version format
    dbi.u16(9); // publics
    dbi.u16(0);
    dbi.u16(10); // symbol records
    dbi.u16(0);
    dbi.i32(modi.len() as i32);
    dbi.i32(contribs.len() as i32);
    dbi.i32(secmap.len() as i32);
    dbi.i32(fileinfo.len() as i32);
    dbi.i32(0);
    dbi.u32(0);
    dbi.i32(dbghdr.len() as i32);
    dbi.i32(0);
    dbi.u16(0);
    dbi.u16(0x8664);
    dbi.u32(0);
    dbi.bytes(&modi.0);
    dbi.bytes(&contribs.0);
    dbi.bytes(&secmap.0);
    dbi.bytes(&fileinfo.0);
    dbi.bytes(&dbghdr.0);

    // ---- PDB info
    let mut info = Buf::default();
    info.u32(20000404);
    info.u32(0);
    info.u32(input.age);
    info.bytes(&input.guid);
    let mut strs = Buf::default();
    strs.cstr("/names");
    info.u32(strs.len() as u32);
    info.bytes(&strs.0);
    info.u32(1); // size
    info.u32(1); // capacity
    info.u32(1); // present words
    info.u32(1);
    info.u32(0); // deleted words
    info.u32(0); // key: offset of "/names"
    info.u32(12); // value: its stream
    info.u32(0); // niMac
    info.u32(20140508); // VC140: an IPI stream is present

    let (tpi, tpi_hash) = type_stream(&type_records, 5);
    let (ipi, ipi_hash) = type_stream(&[], 6);
    msf(&[
        Vec::new(),
        info.0,
        tpi,
        dbi.0,
        ipi,
        tpi_hash,
        ipi_hash,
        module.0,
        globals,
        publics_stream.0,
        records.0,
        input.section_headers.to_vec(),
        names.stream(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_matches_the_reference() {
        // hashStringV1 of the empty string is the fold of 0x20202020.
        let r: u32 = 0x2020_2020;
        let r = r ^ (r >> 11);
        assert_eq!(hash_v1(b""), r ^ (r >> 16));
        // Case is folded: the hash is for case-insensitive lookups.
        assert_eq!(hash_v1(b"MAIN"), hash_v1(b"main"));
    }

    #[test]
    fn msf_lays_out_streams_in_blocks() {
        let file = msf(&[Vec::new(), vec![7u8; 5000], vec![9u8; 10]]);
        assert_eq!(&file[..32], b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0");
        assert_eq!(file.len() % BLOCK, 0);
        let num_blocks = u32::from_le_bytes(file[40..44].try_into().unwrap()) as usize;
        assert_eq!(num_blocks * BLOCK, file.len());
    }
}
