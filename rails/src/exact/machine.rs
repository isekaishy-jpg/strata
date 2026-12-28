//! The exact engine's interpreter (REFERENCE.md §12): the program's IR, one instruction at a time,
//! with every value carrying which of its bytes were ever written and every access checked by
//! [`Memory`]. Calls go on a stack of its own, so a program's recursion never reaches rails' own.
//!
//! A run ends when the program exits, when its own check stops it (a `--debug` stop goes through
//! `std.trace.stop`, which rails answers itself), at the first finding, or at a foreign call rails
//! cannot make.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::rc::Rc;

use strata::ast::{BinaryOp, UnaryOp};
use strata::builtins::{AtomicRmw, Intrinsic, MemOrder};
use strata::codegen::processor::set;
use strata::ir::{Instr, IrGlobal, IrProgram, IrTy, MemSize, TailTarget, VReg};
use strata::types::FnId;

use super::code::{Code, Op, decode};
use strata::diag::readable;
use super::host::Host;
use super::memory::{EXTERN_TAG, FN_TAG, Fault, Kind, Memory, Place, TAG_MASK};
use super::race::{self, Race, Sync};
use super::rewrite::{LIBRARY, Site, Sites};
use super::shims::Handle;
use super::threads::{Blocked, Event, QUANTUM, State, Thread};

/// How deep calls may nest before rails calls it a stack overflow. A native program has a stack
/// of a megabyte or so, which holds some tens of thousands of ordinary calls.
const DEPTH_LIMIT: usize = 200_000;
/// How many instructions run between rails' looks at the memory it has taken.
const LOOK_EVERY: u64 = 1_000_000;

/// Something the program did wrong: what, and the stack where it did it, innermost first.
#[derive(Debug, Clone)]
pub struct Finding {
    pub message: String,
    pub stack: Vec<Place>,
}

/// How a run ended.
#[derive(Debug)]
pub enum End {
    /// The program ended itself, with this exit code.
    Exit(i64),
    /// One of the program's own checks stopped it, with this exit code, after writing why.
    Stopped(i64),
    /// Rails found something wrong, and stopped the program there.
    Finding(Finding),
    /// The program called foreign code rails cannot run.
    Foreign { call: String, stack: Vec<Place> },
    /// Checking it took more memory than rails may: why, and where the program was.
    Limit { why: String, stack: Vec<Place> },
}

pub struct Outcome {
    pub end: End,
    /// Blocks the allocators made, not freed when the program exited: what each is, its size and
    /// where it was made.
    pub leaks: Vec<(String, usize, Place)>,
    /// Memory handed to foreign code with `--native-calls`, checked no more.
    pub unchecked: Vec<String>,
    /// Instructions run.
    pub steps: u64,
    /// With `threads`: the synchronising steps taken, and the choices made where there was more
    /// than one (for the next order of an exhaustive search).
    pub sync_steps: u64,
    pub choices: Vec<(usize, usize)>,
}

/// Why running stopped before an instruction finished.
pub(super) enum Stop {
    Finding(String),
    /// An access memory refused: a finding, unless foreign code made the address.
    Fault(Box<Fault>),
    End(Box<End>),
    /// The running thread waits, in the call it is making.
    Block(Box<Blocked>),
    /// The running thread gives way to the next that can go on.
    Yield,
    /// The running thread (not the program's first) has ended, with this exit code.
    ThreadDone(i64),
}

type Run<T> = Result<T, Stop>;

impl From<Fault> for Stop {
    fn from(f: Fault) -> Self {
        Stop::Fault(Box::new(f))
    }
}

impl Frame {
    /// Where the call is, as `threads` keeps it: code, file and line.
    pub(super) fn at_triple(&self) -> race::At {
        (self.code, self.at.0, self.at.1)
    }
}

pub(super) struct Frame {
    code: usize,
    pc: usize,
    regs: Vec<u64>,
    /// Which bytes of each register were written: bit `i` for byte `i`.
    init: Vec<u8>,
    /// Each stack slot's block, made when its address is first taken.
    slots: Vec<u64>,
    /// The caller's register for the result.
    ret_to: Option<VReg>,
    /// The file and line of the statement running.
    at: (u32, u32),
    /// For a register holding bytes never written, where they were read from (`Origin`).
    origins: HashMap<VReg, Box<Origin>>,
}

/// Where a register's unwritten bytes were read: the first of them, in which block, made where,
/// and the statement that read them.
#[derive(Clone)]
pub(super) struct Origin {
    what: String,
    byte: usize,
    made: Place,
    read: Place,
}

pub struct Machine<'a> {
    pub(super) ir: &'a IrProgram,
    pub(super) sites: &'a Sites,
    codes: Rc<[Code]>,
    /// Each function's code, by function number (`usize::MAX` for a number no function has).
    index: Vec<usize>,
    pub(super) mem: Memory,
    strings: Vec<u64>,
    globals: Vec<u64>,
    /// The running thread's calls; the others keep theirs in `threads`.
    pub(super) frames: Vec<Frame>,
    pub(super) steps: u64,
    pub(super) out: Box<dyn Write + 'a>,
    pub(super) err: Box<dyn Write + 'a>,
    pub(super) host: Host,
    pub(super) threads: Vec<Thread>,
    /// The running thread.
    pub(super) cur: usize,
    /// When the running thread's slice ends, in instructions.
    quantum_end: u64,
    /// Which thread holds each slim reader/writer lock, by its address.
    pub(super) locks: HashMap<u64, usize>,
    /// Which threads hold each to read.
    pub(super) readers: HashMap<u64, Vec<usize>>,
    /// Which thread is doing each one-time setup under way, by its address.
    pub(super) setups: HashMap<u64, usize>,
    /// When each waitable timer goes off (in `Host::millis`), by its handle.
    pub(super) timers: HashMap<u64, u64>,
    /// What each fiber-local slot calls when a thread ends, or 0.
    pub(super) fls: Vec<u64>,
    /// The threads waiting on each condition variable, by its address, first first.
    pub(super) conds: HashMap<u64, Vec<usize>>,
    pub(super) events: HashMap<u64, Event>,
    /// Each semaphore's count and most, by its handle.
    pub(super) semaphores: HashMap<u64, (i64, i64)>,
    pub(super) handles: HashMap<u64, Handle>,
    pub(super) next_handle: u64,
    /// Set while the last call of a function runs: a wait in it then returns from the function.
    pub(super) in_tail: Option<bool>,
    /// The command line, as `GetCommandLineW` (true) and `GetCommandLineA` give it, once asked.
    pub(super) command_lines: HashMap<bool, u64>,
    /// Which of the program's files are `std`'s, by number.
    in_std: Vec<bool>,
    /// Each file's name without its folder, by number, for places.
    short_files: Vec<Rc<str>>,
    /// Each foreign function's library, in lower case, by number.
    dlls: Vec<Rc<str>>,
    /// `--native-calls`: make a foreign call rails has no shim for for real.
    pub(super) native_calls: bool,
    pub(super) natives: super::native::Natives,
    pub(super) unchecked: Vec<String>,
    /// A native call has been made: an address in no block may be foreign code's.
    pub(super) went_native: bool,
    /// Where the unwritten bytes of a value stored at each address were first read from, so
    /// that moving them through a local keeps their story.
    stored_origins: BTreeMap<u64, Box<Origin>>,
    /// `threads` (R2): clocks, the bytes' last accesses, the lock order and the scheduler.
    pub(super) race: Option<Box<race::Threads>>,
    /// The running thread was made to give way at a choice point, rather than giving way itself.
    pub(super) preempted: bool,
    /// A cycle in the lock order found while a waiting thread took its lock, reported as it runs.
    pub(super) pending: Option<String>,
    /// The most memory rails may take (0: no limit), and the step at which it next looks.
    pub(super) max_memory: u64,
    next_look: u64,
    /// Bytes the program's allocations have asked for since rails last looked.
    pub(super) asked_since_look: u64,
}

fn mem_len(size: MemSize) -> usize {
    strata::opt::mem_size_bytes(size) as usize
}

fn is_int(size: MemSize) -> bool {
    !matches!(size, MemSize::F32 | MemSize::F64)
}

/// The low `len` bytes of `v` widened to 64 bits by their sign or by zeros, with which of the
/// widened bytes count as written: the zeros always, a sign when its byte was.
pub(super) fn extend(v: u64, mask: u8, len: usize, signed: bool) -> (u64, u8) {
    if len >= 8 {
        return (v, mask);
    }
    let bits = 8 * len as u32;
    let low = v & ((1u64 << bits) - 1);
    let low_mask = mask & ((1u8 << len) - 1);
    if signed {
        let wide = ((low << (64 - bits)) as i64 >> (64 - bits)) as u64;
        let top_written = low_mask & (1 << (len - 1)) != 0;
        (wide, if top_written { low_mask | !((1u8 << len) - 1) } else { low_mask })
    } else {
        (low, low_mask | !((1u8 << len) - 1))
    }
}

fn f64_of(v: u64) -> f64 {
    f64::from_bits(v)
}

fn f32_of(v: u64) -> f32 {
    f32::from_bits(v as u32)
}

impl<'a> Machine<'a> {
    pub fn new(ir: &'a IrProgram, sites: &'a Sites, host: Host, out: Box<dyn Write + 'a>, err: Box<dyn Write + 'a>) -> Self {
        let codes: Rc<[Code]> = ir.functions.iter().map(decode).collect();
        let mut index = vec![usize::MAX; ir.functions.iter().map(|f| f.id + 1).max().unwrap_or(0)];
        for (i, f) in ir.functions.iter().enumerate() {
            index[f.id] = i;
        }
        let mut m = Machine {
            ir,
            sites,
            codes,
            index,
            mem: Memory::default(),
            strings: Vec::new(),
            globals: Vec::new(),
            frames: Vec::new(),
            steps: 0,
            out,
            err,
            host,
            threads: vec![Thread::new(0, Vec::new())],
            cur: 0,
            quantum_end: QUANTUM,
            locks: HashMap::new(),
            readers: HashMap::new(),
            setups: HashMap::new(),
            timers: HashMap::new(),
            fls: Vec::new(),
            conds: HashMap::new(),
            events: HashMap::new(),
            semaphores: HashMap::new(),
            handles: HashMap::new(),
            next_handle: 0x100,
            in_tail: None,
            command_lines: HashMap::new(),
            in_std: Vec::new(),
            short_files: ir.files.iter().map(|p| Rc::from(p.rsplit(['/', '\\']).next().unwrap_or(""))).collect(),
            dlls: ir.externs.iter().map(|e| Rc::from(e.dll.to_ascii_lowercase())).collect(),
            native_calls: false,
            natives: Default::default(),
            unchecked: Vec::new(),
            went_native: false,
            stored_origins: BTreeMap::new(),
            race: None,
            preempted: false,
            pending: None,
            max_memory: 0,
            next_look: LOOK_EVERY,
            asked_since_look: 0,
        };
        // A path as a comparable string: one kind of slash, one case, no `\\?\` before it.
        let norm = |p: &str| {
            let p = p.replace('/', "\\").to_ascii_lowercase();
            p.strip_prefix("\\\\?\\").map(str::to_string).unwrap_or(p)
        };
        let std_dir = strata::locate::Libraries::find().and_then(|l| std::fs::canonicalize(&l.std).ok()).map(|d| {
            let d = norm(&d.display().to_string());
            let d = d.strip_prefix("\\\\?\\").map(str::to_string).unwrap_or(d);
            if d.ends_with('\\') { d } else { d + "\\" }
        });
        m.in_std = ir.files.iter().map(|f| std_dir.as_ref().is_some_and(|d| norm(f).starts_with(d.as_str()))).collect();
        let start = Place { function: "the program's start".into(), ..Place::default() };
        for s in &ir.strings {
            // As the linker places it: the bytes, then a NUL.
            let mut bytes = s.clone();
            bytes.push(0);
            let addr = m.mem.alloc_with(bytes, Kind::Constant, start.clone());
            m.strings.push(addr);
        }
        for g in &ir.globals {
            let addr = m.mem.alloc_with(g.init_bytes.clone(), Kind::Global(readable(&g.name)), start.clone());
            m.globals.push(addr);
        }
        for (g, &addr) in ir.globals.iter().zip(&m.globals.clone()) {
            m.place_strings(g, addr);
            for &(at, f) in &g.init_fns {
                let _ = m.mem.store(addr + at as u64, 8, FN_TAG | f as u64, 0xFF);
            }
            for &(at, to) in &g.init_self {
                let _ = m.mem.store(addr + at as u64, 8, addr + to as u64, 0xFF);
            }
            m.mem.set_writable(addr, !g.read_only);
        }
        m
    }

    /// Write into `g`'s bytes at `addr` where the strings it starts with are.
    fn place_strings(&mut self, g: &IrGlobal, addr: u64) {
        for (at, s) in g.init_str.map(|s| (0, s)).into_iter().chain(g.init_strs.iter().copied()) {
            let _ = self.mem.store(addr + at as u64, 8, self.strings[s], 0xFF);
        }
    }

    // ------------------------------------------------------------------ places

    /// Where the running thread is; inside `std`, with the nearest call from the program's own code.
    pub(super) fn place(&self) -> Place {
        let Some(f) = self.frames.last() else {
            return Place { function: "the program's start".into(), ..Place::default() };
        };
        let mut here = self.place_of(f);
        if self.is_std(f) {
            here.from = self.frames.iter().rev().find(|g| !self.is_std(g)).map(|g| Rc::new(self.place_of(g)));
        }
        here
    }

    /// What `std`'s function `name` was given, where it is the one running.
    pub(super) fn given_to(&self, name: &str) -> Option<Vec<u64>> {
        let f = self.frames.last()?;
        let c = &self.codes[f.code];
        (*c.name == *name && self.is_std(f)).then(|| c.params.iter().map(|p| f.regs[*p]).collect())
    }

    fn is_std(&self, f: &Frame) -> bool {
        self.in_std.get(f.at.0 as usize).copied().unwrap_or(false)
    }

    fn place_of(&self, f: &Frame) -> Place {
        let file = self.short_files.get(f.at.0 as usize).cloned().unwrap_or_default();
        Place { function: Rc::clone(&self.codes[f.code].name), file, line: f.at.1, from: None }
    }

    pub(super) fn stack(&self) -> Vec<Place> {
        self.frames.iter().rev().map(|f| self.place_of(f)).collect()
    }

    // ------------------------------------------------------------------ registers

    fn get(&self, r: VReg) -> (u64, u8) {
        let f = self.frames.last().unwrap();
        (f.regs[r], f.init[r])
    }

    /// A register's value, which must have been written in full: used, not only moved. Bytes
    /// never written may be moved about (a record's padding goes with it, word by word); a value
    /// that holds some is wrong where it is used, and named by where they were read from.
    fn used(&self, r: VReg) -> Run<u64> {
        let (v, m) = self.get(r);
        if m != 0xFF {
            let f = self.frames.last().unwrap();
            return Err(Stop::Finding(match f.origins.get(&r) {
                Some(o) => format!(
                    "uses a value read from memory that was never written: byte {} of {}, made in {}, read in {}",
                    o.byte, o.what, o.made, o.read
                ),
                None => "uses a value with bytes read from memory that was never written".to_string(),
            }));
        }
        Ok(v)
    }

    fn set(&mut self, r: VReg, v: u64, m: u8) {
        let f = self.frames.last_mut().unwrap();
        f.regs[r] = v;
        f.init[r] = m;
        if !f.origins.is_empty() {
            f.origins.remove(&r);
        }
    }

    /// Register `dst` takes `src`'s record of where its unwritten bytes came from, if any.
    fn carry_origin(&mut self, src: VReg, dst: VReg) {
        let f = self.frames.last_mut().unwrap();
        if let Some(o) = f.origins.get(&src).cloned() {
            f.origins.insert(dst, o);
        }
    }

    /// The call just made takes along where its arguments' unwritten bytes came from; `given` are the
    /// caller's registers.
    fn carry_origins_in(&mut self, given: &[(VReg, IrTy)]) {
        let [.., from, to] = &mut self.frames[..] else { return };
        if from.origins.is_empty() {
            return;
        }
        for (p, (r, _)) in self.codes[to.code].params.iter().zip(given) {
            if to.init[*p] != 0xFF && let Some(o) = from.origins.get(r) {
                to.origins.insert(*p, o.clone());
            }
        }
    }

    /// What foreign function `id` is given must have been written: it is used there, where rails
    /// does not look. A record given by value may have padding.
    fn given_out(&self, id: usize, args: &[(VReg, IrTy)]) -> Run<()> {
        if self.ir.externs[id].dll == LIBRARY {
            return Ok(());
        }
        let records = self.sites.records.get(id);
        for (i, (r, _)) in args.iter().enumerate() {
            if !records.and_then(|of| of.get(i)).copied().unwrap_or(false) {
                self.used(*r)?;
            }
        }
        Ok(())
    }

    /// The `len` bytes at `dst` were copied from `src`, or set where there is none: what is known of
    /// where unwritten ones came from goes with them.
    pub(super) fn move_origins(&mut self, dst: u64, src: Option<u64>, len: usize) {
        if self.stored_origins.is_empty() || len == 0 {
            return;
        }
        let of = |a: u64| a..a + len as u64;
        let moved: Vec<_> = src.map_or(Vec::new(), |s| self.stored_origins.range(of(s)).map(|(a, o)| (a - s + dst, o.clone())).collect());
        let gone: Vec<u64> = self.stored_origins.range(of(dst)).map(|(a, _)| *a).collect();
        for a in gone {
            self.stored_origins.remove(&a);
        }
        self.stored_origins.extend(moved);
    }

    fn put(&mut self, r: VReg, v: u64) {
        self.set(r, v, 0xFF);
    }

    pub(super) fn put_reg(&mut self, r: VReg, v: u64) {
        self.put(r, v);
    }

    /// The function at address `addr`, by its place in the decoded code.
    pub(super) fn code_of(&self, addr: u64) -> Option<usize> {
        if addr & TAG_MASK != FN_TAG {
            return None;
        }
        self.code_index((addr & !TAG_MASK) as usize)
    }

    // ------------------------------------------------------------------ calls

    /// The code of function `fn_id`, if the program has that function.
    fn code_index(&self, fn_id: FnId) -> Option<usize> {
        self.index.get(fn_id).copied().filter(|c| *c != usize::MAX)
    }

    fn push_frame(&mut self, code: usize, args: &[(u64, u8)], ret_to: Option<VReg>) -> Run<()> {
        if self.frames.len() >= DEPTH_LIMIT {
            return Err(Stop::Finding(format!("calls nest more than {DEPTH_LIMIT} deep, past any stack a native program would have")));
        }
        let frame = self.new_frame(code, args, ret_to);
        self.frames.push(frame);
        Ok(())
    }

    /// A call of `code` with `args`, its result to `ret_to`, ready to run.
    pub(super) fn new_frame(&self, code: usize, args: &[(u64, u8)], ret_to: Option<VReg>) -> Frame {
        let c = &self.codes[code];
        let n = c.vregs.len();
        let mut frame = Frame {
            code,
            pc: 0,
            regs: vec![0; n],
            init: vec![0; n],
            slots: vec![0; c.slots.len()],
            ret_to,
            at: self.frames.last().map_or((u32::MAX, 0), |f| f.at),
            origins: HashMap::new(),
        };
        for (p, &(v, m)) in c.params.iter().zip(args) {
            frame.regs[*p] = v;
            frame.init[*p] = m;
        }
        frame
    }

    fn pop_frame(&mut self) -> Frame {
        let f = self.frames.pop().unwrap();
        for &s in &f.slots {
            if s != 0 {
                self.mem.release(s);
                if let Some(r) = &mut self.race {
                    r.forget(s);
                }
            }
        }
        f
    }

    pub(super) fn finish_call(&mut self, value: Option<(u64, u8)>) -> Run<()> {
        self.finish(value)
    }

    /// Return `value` from the running call; at the outermost, the thread's end, and the first
    /// thread's is the program's.
    fn finish(&mut self, value: Option<(u64, u8)>) -> Run<()> {
        let f = self.pop_frame();
        if self.frames.is_empty() {
            let code = if self.codes[f.code].returns { value.map_or(0, |(v, _)| v as i64) } else { 0 };
            if self.cur != 0 {
                let code = *self.threads[self.cur].ended.get_or_insert(code as u32 as i64);
                // What its fiber-local slots hold is handed to what each slot was made with, each a
                // call of its own, before the thread is over.
                while let Some((slot, value)) = self.threads[self.cur].fls.pop() {
                    let call = self.fls.get(slot).copied().filter(|c| *c != super::threads::FREED).unwrap_or(0);
                    if call != 0 && value != 0 {
                        let Some(code) = self.code_of(call) else {
                            return Err(Stop::Finding(format!("ends a thread whose FlsAlloc callback, at {call:#x}, is no function of the program")));
                        };
                        let frame = self.new_frame(code, &[(value, 0xFF)], None);
                        self.frames.push(frame);
                        return Ok(());
                    }
                }
                return Err(Stop::ThreadDone(code));
            }
            // A thread never joined is stopped where it is as the program ends, or before it begins.
            let left = self.handles.values().filter(|h| matches!(h, Handle::Thread(t) if !self.threads[*t].waited_for)).count();
            if self.race.is_some() && left > 0 {
                return Err(Stop::Finding(format!("returns from `main` without joining {left} thread{} it started", if left == 1 { "" } else { "s" })));
            }
            return Err(Stop::End(Box::new(End::Exit(code))));
        }
        if let (Some(r), Some((v, m))) = (f.ret_to, value) {
            self.set(r, v, m);
        }
        Ok(())
    }

    /// Call function `fn_id` with `args`, its result to `dst`.
    fn call(&mut self, fn_id: FnId, args: Vec<(u64, u8)>, dst: Option<VReg>) -> Run<()> {
        if Some(fn_id) == self.ir.trace_stop {
            // `std.trace.stop`: the program's own check has written why; rails gives the stack.
            let code = args.first().map_or(1, |a| a.0 as i64);
            return Err(Stop::End(Box::new(End::Stopped(code))));
        }
        let Some(code) = self.code_index(fn_id) else {
            return Err(Stop::Finding(format!("calls function number {fn_id}, which the program does not have")));
        };
        self.push_frame(code, &args, dst)
    }

    /// Call the function at address `callee`: a Strata function or a foreign one.
    fn call_address(&mut self, callee: u64, args: Vec<(u64, u8)>, dst: Option<VReg>, floats: bool) -> Run<()> {
        match callee & TAG_MASK {
            FN_TAG => self.call((callee & !TAG_MASK) as usize, args, dst),
            EXTERN_TAG => {
                let r = self.call_extern((callee & !TAG_MASK) as usize, &args, dst, floats)?;
                if let (Some(d), Some(v)) = (dst, r) {
                    self.put(d, v);
                }
                Ok(())
            }
            _ if callee == 0 => Err(Stop::Finding("calls through a null function pointer".to_string())),
            // One a library gave, by its address: `GetProcAddress`, a COM object's.
            _ if self.went_native && self.mem.block(callee).is_none() => Err(Stop::End(Box::new(End::Foreign { call: "a function at an address foreign code gave it".to_string(), stack: self.stack() }))),
            _ if !super::memory::tagged(callee) => Err(Stop::Finding(format!("calls address {callee:#x}, which is in a block of memory, not a function"))),
            _ => Err(Stop::Finding(format!("calls address {callee:#x}, which is no function"))),
        }
    }

    /// A foreign call: one of rails' checks, a shim, or one rails cannot make.
    fn call_extern(&mut self, id: usize, args: &[(u64, u8)], dst: Option<VReg>, floats: bool) -> Run<Option<u64>> {
        // Borrowed from the program, not the machine, and the library lowered once (BUG 253).
        let ir = self.ir;
        let e = &ir.externs[id];
        if e.dll == LIBRARY {
            return self.rails_check(&e.name, args);
        }
        let (dll, name) = (&e.dll, &e.name);
        let lower = Rc::clone(&self.dlls[id]);
        // A DLL the program brings is none that rails knows, whatever its name.
        let own = e.own.map(|n| ir.dlls[n].path.as_path());
        match if own.is_some() { None } else { self.shim(&lower, name, args, dst)? } {
            Some(result) => Ok(result),
            // One rails does not know, given what is gone. (What wakes the waiters at an address may be: it
            // does not look there.)
            None if let Some(gone) = args.iter().find_map(|a| self.mem.freed_at(a.0)).filter(|_| !name.starts_with("WakeByAddress")) => {
                Err(Stop::Finding(format!("hands `{name}` {gone}")))
            }
            None if self.native_calls => match self.native_call(dll, own, name, args, floats) {
                Ok(Some(r)) => Ok(Some(r)),
                Ok(None) => Err(Stop::End(Box::new(End::Foreign { call: format!("`{name}` from {dll}"), stack: self.stack() }))),
                Err(Stop::End(end)) => Err(Stop::End(Box::new(match *end {
                    End::Foreign { call, .. } => End::Foreign { call, stack: self.stack() },
                    other => other,
                }))),
                Err(other) => Err(other),
            },
            None => Err(Stop::End(Box::new(End::Foreign { call: format!("`{name}` from {dll}"), stack: self.stack() }))),
        }
    }

    /// The checks rails put into the program (`rewrite.rs`).
    fn rails_check(&mut self, name: &str, args: &[(u64, u8)]) -> Run<Option<u64>> {
        let site = &self.sites.sites[args[1].0 as usize];
        match (name, site) {
            ("check_bool", _) => {
                let (v, m) = args[0];
                if m & 1 == 0 {
                    return Err(Stop::Finding("reads a `bool` that was never written".to_string()));
                }
                if v & 0xFF > 1 {
                    return Err(Stop::Finding(format!("reads a `bool` whose byte is {}, neither 0 (false) nor 1 (true)", v & 0xFF)));
                }
                Ok(Some(v & 1))
            }
            ("check_tag", Site::Tag { bytes, signed, tags, name }) => {
                let addr = args[0].0;
                let (raw, mask) = self.mem.load(addr, *bytes)?;
                let full = ((1u16 << bytes) - 1) as u8;
                if mask & full != full {
                    return Err(Stop::Finding(format!("reads a `{name}` whose tag was never written")));
                }
                let tag = extend(raw, 0xFF, *bytes, *signed).0 as i64;
                if !tags.contains(&tag) {
                    return Err(Stop::Finding(format!("reads a `{name}` whose tag is {tag}, which names none of its variants")));
                }
                Ok(None)
            }
            ("int_to_ptr", Site::IntToPtr { to }) => {
                Err(Stop::Finding(format!("makes a `{to}` from an integer with `as`, which --strict refuses")))
            }
            _ => Err(Stop::Finding(format!("rails' own check `{name}` was given the wrong site: a fault in rails"))),
        }
    }

    // ------------------------------------------------------------------ running

    /// Run the program from `main` to its end.
    pub fn run(mut self) -> Outcome {
        let end = match self.ir.entry_fn.and_then(|f| self.code_index(f)) {
            None => End::Finding(Finding { message: "the program has no `main`".to_string(), stack: Vec::new() }),
            Some(main) => {
                let mut next = self.push_frame(main, &[], None).and_then(|_| self.go());
                loop {
                    match next {
                        Ok(()) => unreachable!("running ends only by stopping"),
                        Err(Stop::End(end)) => break *end,
                        Err(Stop::Finding(message)) => break End::Finding(Finding { message: self.on_thread(message), stack: self.stack() }),
                        // An address in no block, after foreign code ran: its own memory, maybe.
                        Err(Stop::Fault(f)) if self.went_native && matches!(*f, Fault::Nowhere { .. }) => {
                            break End::Foreign { call: format!("foreign code's memory, it seems ({})", f.message()), stack: self.stack() };
                        }
                        Err(Stop::Fault(f)) => break End::Finding(Finding { message: self.on_thread(f.message()), stack: self.stack() }),
                        Err(Stop::Yield) => {}
                        Err(Stop::Block(b)) => self.threads[self.cur].state = State::Blocked(*b),
                        Err(Stop::ThreadDone(code)) => {
                            self.threads[self.cur].state = State::Done(code);
                            if let Some(r) = &mut self.race {
                                r.release(self.cur, Sync::End(self.cur));
                            }
                        }
                    }
                    next = self.schedule().and_then(|_| self.go());
                }
            }
        };
        let _ = self.out.flush();
        let _ = self.err.flush();
        let leaks = match end {
            End::Exit(_) => self.mem.heap_blocks(),
            _ => Vec::new(),
        };
        let (sync_steps, choices) = match &mut self.race {
            Some(r) => (r.scheduler.steps, std::mem::take(&mut r.scheduler.made)),
            None => (0, Vec::new()),
        };
        Outcome { end, leaks, unchecked: std::mem::take(&mut self.unchecked), steps: self.steps, sync_steps, choices }
    }

    fn go(&mut self) -> Run<()> {
        let codes = Rc::clone(&self.codes);
        self.go_with(&codes)
    }

    fn go_with(&mut self, codes: &[Code]) -> Run<()> {
        loop {
            if self.steps >= self.quantum_end {
                if self.steps >= self.next_look {
                    self.look(0)?;
                }
                self.quantum_end = self.steps + QUANTUM;
                if self.others_alive() {
                    return Err(Stop::Yield);
                }
            }
            let (code, pc) = {
                let f = self.frames.last_mut().unwrap();
                let at = (f.code, f.pc);
                f.pc += 1;
                at
            };
            self.steps += 1;
            let c = &codes[code];
            match &c.ops[pc] {
                Op::I(ins) => self.instr(c, ins)?,
                Op::Jump(to) => self.frames.last_mut().unwrap().pc = *to,
                Op::Branch { cond, then_at, else_at } => {
                    let v = self.used(*cond)?;
                    self.frames.last_mut().unwrap().pc = if v != 0 { *then_at } else { *else_at };
                }
                Op::Switch { val, lo, targets, default } => {
                    let v = self.used(*val)?.wrapping_sub(*lo as u64);
                    let to = targets.get(v as usize).copied().filter(|_| v < targets.len() as u64).unwrap_or(*default);
                    self.frames.last_mut().unwrap().pc = to;
                }
                Op::Ret(v) => {
                    // What the outermost call gives is the exit code: used.
                    if let (Some(r), 1) = (v, self.frames.len()) {
                        self.used(*r)?;
                    }
                    let value = v.map(|r| self.get(r));
                    let f = self.frames.last_mut().unwrap();
                    let (to, origin) = (f.ret_to, v.and_then(|r| f.origins.remove(&r)));
                    self.finish(value)?;
                    if let (Some(to), Some(origin), Some(f)) = (to, origin, self.frames.last_mut()) {
                        f.origins.insert(to, origin);
                    }
                }
                Op::Tail { target, args } => {
                    let args: Vec<(u64, u8)> = args.iter().map(|(r, _)| self.get(*r)).collect();
                    let callee = match target {
                        TailTarget::Direct(f) => FN_TAG | *f as u64,
                        TailTarget::Extern(e) => EXTERN_TAG | *e as u64,
                        TailTarget::Indirect(r) => self.used(*r)?,
                    };
                    if callee & TAG_MASK == FN_TAG && Some((callee & !TAG_MASK) as usize) != self.ir.trace_stop {
                        // The call takes the place of this one, and returns where it would have.
                        let ret_to = self.pop_frame().ret_to;
                        self.call((callee & !TAG_MASK) as usize, args, ret_to)?;
                    } else {
                        let returns = c.returns;
                        let r = self.frames.last().unwrap().regs.len();
                        // A foreign call (or the program's stop), then this function's return.
                        let scratch = r;
                        self.frames.last_mut().unwrap().regs.push(0);
                        self.frames.last_mut().unwrap().init.push(0);
                        self.in_tail = Some(returns);
                        let called = self.call_address(callee, args, Some(scratch), false);
                        self.in_tail = None;
                        called?;
                        let v = self.get(scratch);
                        self.finish(returns.then_some(v))?;
                    }
                }
                Op::Unreached => return Err(Stop::Finding(format!("ran off the end of a block of `{}`: a fault in the compiler's code", c.name))),
            }
        }
    }

    fn instr(&mut self, c: &Code, ins: &Instr) -> Run<()> {
        match ins {
            // A note of which values belong together; lanes are made by the optimizer, after which
            // rails never looks.
            Instr::Lanes { .. } | Instr::Below { .. } => {}
            Instr::WideLoad { .. } | Instr::WideStore { .. } | Instr::LoadWhere { .. } | Instr::StoreWhere { .. } | Instr::WideOp { .. } | Instr::WideMath { .. } | Instr::Splat { .. } | Instr::Shuffle { .. } | Instr::WideSelect { .. } | Instr::WideMask { .. } => {
                unreachable!("made by the optimizer")
            }
            Instr::ConstInt { dst, val } => self.put(*dst, *val as u64),
            Instr::ConstFloat { dst, val } => {
                let bits = if c.vregs[*dst] == IrTy::F32 { (*val as f32).to_bits() as u64 } else { val.to_bits() };
                self.put(*dst, bits);
            }
            Instr::Copy { dst, src } => {
                let (v, m) = self.get(*src);
                self.set(*dst, v, m);
                self.carry_origin(*src, *dst);
            }
            Instr::StringAddr { dst, str_id } => self.put(*dst, self.strings[*str_id]),
            Instr::GlobalAddr { dst, global_id } => {
                // A `threadlocal var` of another thread than the first is its own copy.
                let addr = if self.cur != 0 && self.ir.globals[*global_id].thread_local {
                    match self.threads[self.cur].locals.get(global_id) {
                        Some(&a) => a,
                        None => {
                            // Strings are the only addresses one starts with (`sema.rs`).
                            let ir = self.ir;
                            let g = &ir.globals[*global_id];
                            let made = self.place();
                            let a = self.mem.alloc_with(g.init_bytes.clone(), Kind::Global(readable(&g.name)), made);
                            self.place_strings(g, a);
                            self.threads[self.cur].locals.insert(*global_id, a);
                            a
                        }
                    }
                } else {
                    self.globals[*global_id]
                };
                self.put(*dst, addr);
            }
            Instr::FnAddr { dst, fn_id } => self.put(*dst, FN_TAG | *fn_id as u64),
            Instr::ExternAddr { dst, extern_id } => self.put(*dst, EXTERN_TAG | *extern_id as u64),
            Instr::SlotAddr { dst, slot } => {
                let mut addr = self.frames.last().unwrap().slots[*slot];
                // (A thread's slot, like any other: it dies with the call.)
                if addr == 0 {
                    let (size, name) = c.slots[*slot].clone();
                    addr = self.mem.alloc(size, Kind::Stack(name), false, self.place());
                    self.frames.last_mut().unwrap().slots[*slot] = addr;
                }
                self.put(*dst, addr);
            }
            Instr::Load { dst, addr, size, signed } => {
                let a = self.used(*addr)?;
                let len = mem_len(*size);
                let (v, m) = self.mem.load(a, len)?;
                self.access(a, len, false, false)?;
                let (v, m2) = extend(v, m, len, *signed && is_int(*size));
                self.set(*dst, v, m2);
                // Bytes never written are checked where they are used: a word of a record may be
                // moved whole, its padding (or a null `?T`'s value) with it.
                let full = ((1u16 << len) - 1) as u8;
                if m & full != full {
                    let first = (0..len).find(|i| m & (1 << i) == 0).unwrap_or(0);
                    let block = self.mem.block(a).map(|b| (b.kind.describe(), b.made.clone()));
                    if let Some(o) = self.stored_origins.get(&a) {
                        // Stored there from elsewhere: where the bytes were first read.
                        let o = o.clone();
                        self.frames.last_mut().unwrap().origins.insert(*dst, o);
                    } else if let Some((what, made)) = block {
                        let o = Box::new(Origin { what, byte: (a & 0xFFFF_FFFF) as usize + first, made, read: self.place() });
                        self.frames.last_mut().unwrap().origins.insert(*dst, o);
                    }
                }
            }
            Instr::Store { addr, val, size } => {
                let a = self.used(*addr)?;
                let (v, m) = self.get(*val);
                let len = mem_len(*size);
                self.mem.store(a, len, v, m)?;
                self.access(a, len, true, false)?;
                let full = ((1u16 << len) - 1) as u8;
                if m & full != full {
                    let f = self.frames.last().unwrap();
                    if let Some(o) = f.origins.get(val).cloned() {
                        self.stored_origins.insert(a, o);
                    }
                } else if !self.stored_origins.is_empty() {
                    self.stored_origins.remove(&a);
                }
            }
            Instr::MemCopy { dst, src, size, .. } => {
                let (d, s) = (self.used(*dst)?, self.used(*src)?);
                self.mem.copy(d, s, *size)?;
                self.move_origins(d, Some(s), *size);
                self.access(s, *size, false, false)?;
                self.access(d, *size, true, false)?;
            }
            Instr::MemZero { dst, size } => {
                let d = self.used(*dst)?;
                self.mem.zero(d, *size)?;
                self.move_origins(d, None, *size);
                self.access(d, *size, true, false)?;
            }
            Instr::AddImm { dst, src, imm } => {
                let v = self.used(*src)?;
                self.put(*dst, v.wrapping_add(*imm as u64));
            }
            Instr::MulImm { dst, src, imm } => {
                let v = self.used(*src)?;
                self.put(*dst, v.wrapping_mul(*imm as i64 as u64));
            }
            Instr::DivImm { dst, src, divisor, signed, rem } => {
                let v = self.used(*src)?;
                let r = match (*signed, *rem) {
                    (true, false) => (v as i64).wrapping_div(*divisor) as u64,
                    (true, true) => (v as i64).wrapping_rem(*divisor) as u64,
                    (false, false) => v / *divisor as u64,
                    (false, true) => v % *divisor as u64,
                };
                self.put(*dst, r);
            }
            Instr::ShlImm { dst, src, shift } => {
                let v = self.used(*src)?;
                self.put(*dst, v << (shift & 63));
            }
            Instr::ShrImm { dst, src, shift, signed } => {
                let v = self.used(*src)?;
                self.put(*dst, if *signed { ((v as i64) >> (shift & 63)) as u64 } else { v >> (shift & 63) });
            }
            Instr::BinOp { dst, op, lhs, rhs, ty, signed } => {
                let (l, r) = (self.used(*lhs)?, self.used(*rhs)?);
                let v = match ty {
                    IrTy::I64 => int_op(*op, l, r, *signed)?,
                    IrTy::F64 => float_op(*op, f64_of(l), f64_of(r), |x| x.to_bits())?,
                    IrTy::F32 => float_op(*op, f32_of(l) as f64, f32_of(r) as f64, |x| (x as f32).to_bits() as u64)?,
                    IrTy::Wide { .. } => unreachable!("made by the optimizer"),
                };
                self.put(*dst, v);
            }
            Instr::UnOp { dst, op, src, ty } => {
                let v = self.used(*src)?;
                let r = match (ty, op) {
                    (IrTy::I64, UnaryOp::Neg) => (v as i64).wrapping_neg() as u64,
                    (IrTy::I64, UnaryOp::Not) => (v == 0) as u64,
                    (IrTy::I64, UnaryOp::BitNot) => !v,
                    (IrTy::F64, UnaryOp::Neg) => (-f64_of(v)).to_bits(),
                    (IrTy::F32, UnaryOp::Neg) => (-f32_of(v)).to_bits() as u64,
                    _ => return Err(Stop::Finding(format!("rails cannot run `{op:?}` on {ty:?}: a fault in rails"))),
                };
                self.put(*dst, r);
            }
            // A square root or a fused multiply-add, whose bodies are long; of every other function the
            // processor has an instruction for, the body is run.
            Instr::Math { dst, op, args, ty } => {
                let single = *ty == IrTy::F32;
                let mut of = [0; 3];
                for (o, &a) in of.iter_mut().zip(&args[..op.takes()]) {
                    let v = self.used(a)?;
                    *o = if single { (f32_of(v) as f64).to_bits() } else { v };
                }
                let r = strata::comptime::arith::math(*op, of, *ty).ok_or_else(|| Stop::Finding(format!("rails cannot run `{op:?}` on {ty:?}: a fault in rails")))?;
                self.put(*dst, if single { (f64_of(r) as f32).to_bits() as u64 } else { r });
            }
            Instr::IntToFloat { dst, src, signed } => {
                let v = self.used(*src)?;
                let bits = match (c.vregs[*dst], *signed) {
                    (IrTy::F32, true) => (v as i64 as f32).to_bits() as u64,
                    (IrTy::F32, false) => (v as f32).to_bits() as u64,
                    (_, true) => (v as i64 as f64).to_bits(),
                    (_, false) => (v as f64).to_bits(),
                };
                self.put(*dst, bits);
            }
            Instr::FloatToInt { dst, src, size, signed } => {
                let v = self.used(*src)?;
                let x = if c.vregs[*src] == IrTy::F32 { f32_of(v) as f64 } else { f64_of(v) };
                // Toward zero, a value past the type's range its nearest limit, NaN zero: as `as` is.
                let r = match (mem_len(*size), *signed) {
                    (1, true) => x as i8 as i64 as u64,
                    (1, false) => x as u8 as u64,
                    (2, true) => x as i16 as i64 as u64,
                    (2, false) => x as u16 as u64,
                    (4, true) => x as i32 as i64 as u64,
                    (4, false) => x as u32 as u64,
                    (_, true) => x as i64 as u64,
                    (_, false) => x as u64,
                };
                self.put(*dst, r);
            }
            Instr::FloatCast { dst, src, to_f32 } => {
                let v = self.used(*src)?;
                self.put(*dst, if *to_f32 { (f64_of(v) as f32).to_bits() as u64 } else { (f32_of(v) as f64).to_bits() });
            }
            // Formed by the optimizer, after which rails never looks.
            Instr::Select { .. } | Instr::Taken { .. } | Instr::Give { .. } => unreachable!("the program is run as lowered"),
            Instr::Trunc { dst, src, size, signed } => {
                let (v, m) = self.get(*src);
                let (v, m) = extend(v, m, mem_len(*size), *signed);
                self.set(*dst, v, m);
                if m != 0xFF {
                    self.carry_origin(*src, *dst);
                }
            }
            Instr::Call { dst, fn_id, args, .. } => {
                self.call(*fn_id, args.iter().map(|(r, _)| self.get(*r)).collect(), *dst)?;
                self.carry_origins_in(args);
            }
            Instr::CallExtern { dst, extern_id, args, ret_ty } => {
                let floats = args.iter().any(|(_, t)| t.is_float()) || ret_ty.is_some_and(|t| t.is_float());
                self.given_out(*extern_id, args)?;
                let args: Vec<(u64, u8)> = args.iter().map(|(r, _)| self.get(*r)).collect();
                let r = self.call_extern(*extern_id, &args, *dst, floats)?;
                if let (Some(d), Some(v)) = (dst, r) {
                    self.put(*d, v);
                }
            }
            Instr::CallIndirect { dst, callee, args, ret_ty, .. } => {
                let floats = args.iter().any(|(_, t)| t.is_float()) || ret_ty.is_some_and(|t| t.is_float());
                let f = self.used(*callee)?;
                if f & TAG_MASK == EXTERN_TAG {
                    self.given_out((f & !TAG_MASK) as usize, args)?;
                }
                self.call_address(f, args.iter().map(|(r, _)| self.get(*r)).collect(), *dst, floats)?;
                if f & TAG_MASK == FN_TAG {
                    self.carry_origins_in(args);
                }
            }
            Instr::Intrinsic { op, dst, args } => self.intrinsic(*op, *dst, args)?,
            Instr::Pos { file, line, .. } => self.frames.last_mut().unwrap().at = (*file, *line),
            Instr::Filled { slot } => {
                let addr = self.frames.last().unwrap().slots[*slot];
                if addr != 0 {
                    self.mem.fill(addr);
                }
            }
            // The next turn's local of the same name is another one.
            Instr::Ended { slot } => {
                let addr = std::mem::take(&mut self.frames.last_mut().unwrap().slots[*slot]);
                if addr != 0 {
                    self.mem.end(addr);
                    if let Some(r) = &mut self.race {
                        r.forget(addr);
                    }
                }
            }
        }
        Ok(())
    }

    /// Rails' look at the memory it has taken, with `coming` more about to be: the end of the run
    /// when that passes its limit.
    pub(super) fn look(&mut self, coming: u64) -> Run<()> {
        self.next_look = self.steps + LOOK_EVERY;
        self.asked_since_look = 0;
        if self.max_memory == 0 {
            return Ok(());
        }
        let used = crate::limit::used();
        if used.saturating_add(coming) <= self.max_memory {
            return Ok(());
        }
        let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
        let why = if coming > 0 && used <= self.max_memory {
            format!(
                "the program asks for a block of {:.1} GB, which checking would take past rails' limit of {:.1} GB (--max-memory sets it)",
                gb(coming / 2),
                gb(self.max_memory)
            )
        } else {
            format!("checking it took {:.1} GB of memory, past rails' limit of {:.1} GB (--max-memory sets it)", gb(used), gb(self.max_memory))
        };
        Err(Stop::End(Box::new(End::Limit { why, stack: self.stack() })))
    }

    // ------------------------------------------------------------------ threads (R2)

    /// Where the running thread is, as `threads` keeps it: code, file and line, of the program's
    /// own call when inside `std` (its stack says where in `std`).
    fn at_now(&self) -> race::At {
        self.program_at(&self.frames)
    }

    /// The innermost call of `frames` in the program's own code, else the innermost.
    pub(super) fn program_at(&self, frames: &[Frame]) -> race::At {
        frames.iter().rev().find(|f| !self.is_std(f)).or(frames.last()).map_or((0, 0, 0), Frame::at_triple)
    }

    pub(super) fn at_now_pub(&self) -> race::At {
        self.at_now()
    }

    /// The running thread's access to the `len` bytes at `a`: a race with another's, if any.
    pub(super) fn access(&mut self, a: u64, len: usize, write: bool, atomic: bool) -> Run<()> {
        if !self.race.as_ref().is_some_and(|r| r.tracking) {
            return Ok(());
        }
        let at = self.at_now();
        let (cur, r) = (self.cur, self.race.as_mut().unwrap());
        match r.access(cur, a, len, write, atomic, at) {
            Some(found) => Err(Stop::Finding(self.race_message(found, if found.write { "writes" } else { "reads" }))),
            None => Ok(()),
        }
    }

    /// An atomic access, writing or not, in `order`: the synchronisation it asks for, the
    /// access itself, and a point where another thread may run.
    fn atomic(&mut self, a: u64, bytes: u8, write: bool, order: MemOrder) -> Run<()> {
        if self.race.is_none() {
            return Ok(());
        }
        let cur = self.cur;
        self.race.as_mut().unwrap().atomic_takes(cur, a, order.acquires());
        self.access(a, bytes as usize, write, true)?;
        self.race.as_mut().unwrap().atomic_gives(cur, a, write, order.releases());
        self.choice_point();
        Ok(())
    }

    /// What is at address `a`, for a message: the block and the byte.
    pub(super) fn describe_addr(&self, a: u64) -> String {
        match self.mem.block(a) {
            Some(b) => format!("byte {} of {}", a & 0xFFFF_FFFF, b.kind.describe()),
            None => format!("address {a:#x}"),
        }
    }

    /// The place `threads` kept for an access.
    pub(super) fn place_at(&self, at: race::At) -> Place {
        Place {
            function: Rc::clone(&self.codes[at.0].name),
            file: self.short_files.get(at.1 as usize).cloned().unwrap_or_default(),
            line: at.2,
            from: None,
        }
    }

    pub(super) fn race_message(&self, r: Race, does: &str) -> String {
        format!(
            "races with thread {}: it {} {}, which thread {} {} in {}, with nothing ordering the two (no lock, wait or atomic between them)",
            self.threads[r.other.thread].id,
            does,
            self.describe_addr(r.addr),
            self.threads[r.other.thread].id,
            if r.other.write { "wrote" } else { "read" },
            self.place_at(r.other.at)
        )
    }

    /// A synchronising step: with `threads`, the scheduler may have another thread run now, from
    /// the next instruction.
    pub(super) fn choice_point(&mut self) {
        if self.race.is_none() {
            return;
        }
        let cur = self.cur;
        let others: Vec<usize> = (0..self.threads.len()).filter(|&t| t != cur && self.can_go(t)).collect();
        let r = self.race.as_mut().unwrap();
        if r.scheduler.step(cur, &others) {
            self.preempted = true;
            self.quantum_end = self.steps;
        }
    }

    fn intrinsic(&mut self, op: Intrinsic, dst: Option<VReg>, args: &[VReg]) -> Run<()> {
        // An atomic access must be aligned to its size, or it is not atomic.
        let atomic_at = |m: &Self, bytes: u8| -> Run<u64> {
            let a = m.used(args[0])?;
            if a & (bytes as u64 - 1) != 0 {
                return Err(Stop::Finding(format!(
                    "makes an atomic {bytes}-byte access at an address {} bytes into its block, not a multiple of {bytes}, so it is not atomic",
                    a & 0xFFFF_FFFF
                )));
            }
            Ok(a)
        };
        let result = match op {
            Intrinsic::AtomicLoad { bytes, signed, order } => {
                let a = atomic_at(self, bytes)?;
                let (v, m) = self.mem.load(a, bytes as usize)?;
                self.atomic(a, bytes, false, order)?;
                let (v, m) = extend(v, m, bytes as usize, signed);
                if let Some(d) = dst {
                    self.set(d, v, m);
                }
                None
            }
            Intrinsic::AtomicStore { bytes, order } => {
                let a = atomic_at(self, bytes)?;
                let (v, m) = self.get(args[1]);
                self.mem.store(a, bytes as usize, v, m)?;
                if let Some(r) = &mut self.race {
                    r.atomic_replaced(a);
                }
                self.atomic(a, bytes, true, order)?;
                None
            }
            Intrinsic::AtomicXchg { bytes, signed, order } => {
                let a = atomic_at(self, bytes)?;
                let old = self.mem.load_written(a, bytes as usize)?;
                let (v, m) = self.get(args[1]);
                self.mem.store(a, bytes as usize, v, m)?;
                self.atomic(a, bytes, true, order)?;
                Some(extend(old, 0xFF, bytes as usize, signed).0)
            }
            Intrinsic::AtomicCas { bytes, signed, order } => {
                let a = atomic_at(self, bytes)?;
                let old = self.mem.load_written(a, bytes as usize)?;
                let expected = self.used(args[1])?;
                let width = if bytes >= 8 { u64::MAX } else { (1u64 << (8 * bytes as u32)) - 1 };
                let swapped = old & width == expected & width;
                if swapped {
                    let new = self.used(args[2])?;
                    self.mem.store(a, bytes as usize, new, 0xFF)?;
                }
                self.atomic(a, bytes, swapped, order)?;
                Some(extend(old, 0xFF, bytes as usize, signed).0)
            }
            Intrinsic::AtomicFetch { op, bytes, signed, order } => {
                let a = atomic_at(self, bytes)?;
                let old = self.mem.load_written(a, bytes as usize)?;
                let v = self.used(args[1])?;
                let new = match op {
                    AtomicRmw::Add => old.wrapping_add(v),
                    AtomicRmw::Sub => old.wrapping_sub(v),
                    AtomicRmw::And => old & v,
                    AtomicRmw::Or => old | v,
                    AtomicRmw::Xor => old ^ v,
                };
                self.mem.store(a, bytes as usize, new, 0xFF)?;
                self.atomic(a, bytes, true, order)?;
                Some(extend(old, 0xFF, bytes as usize, signed).0)
            }
            // A thread spinning waits for another: that one runs.
            Intrinsic::SpinHint if self.others_alive() => return Err(Stop::Yield),
            Intrinsic::Fence { order } => {
                if let Some(r) = &mut self.race {
                    r.fence(self.cur, order.acquires(), order.releases());
                }
                None
            }
            Intrinsic::SpinHint | Intrinsic::Prefetch | Intrinsic::Keep => None,
            Intrinsic::Same => Some(self.used(args[0])?),
            Intrinsic::Cpuid => {
                let (leaf, at) = (self.used(args[0])? as u32, self.used(args[2])?);
                for (i, word) in processor(leaf).into_iter().enumerate() {
                    self.mem.store(at + 4 * i as u64, 4, word as u64, 0xFF)?;
                }
                None
            }
            // The x87 registers, always there, and those the set needs.
            Intrinsic::Xcr0 => Some(1 | set::XCR0 as u64),
            Intrinsic::Cycles => Some(self.steps),
            Intrinsic::DebugBuild | Intrinsic::Checked => unreachable!("answered when lowered"),
            Intrinsic::Fault => return Err(Stop::Finding("ran a compile-time fault: a fault in the compiler's code".to_string())),
        };
        if let (Some(d), Some(v)) = (dst, result) {
            self.put(d, v);
        }
        Ok(())
    }

}

/// What `cpuid` gives for `leaf` (`eax`, `ebx`, `ecx`, `edx`): a processor with the instructions
/// the compiler assumes and no others, since a program built by it runs on no less.
fn processor(leaf: u32) -> [u32; 4] {
    let letters = |s: &[u8; 4]| u32::from_le_bytes(*s);
    match leaf {
        0 => [set::TOP_LEAF, letters(b"Stra"), letters(b"ails"), letters(b"ta R")],
        // SSE and SSE2, which every 64-bit processor has.
        1 => [0, 0, set::LEAF_1_ECX, 1 << 25 | 1 << 26],
        set::TOP_LEAF => [0, set::LEAF_7_EBX, 0, 0],
        0x8000_0000 => [0x8000_0001, 0, 0, 0],
        0x8000_0001 => [0, 0, set::EXTENDED_ECX, 0],
        _ => [0; 4],
    }
}

/// An integer operation as the processor does it: 64 bits, wrapping; a signed division by -1
/// wraps rather than faulting, as the compiler's code does.
fn int_op(op: BinaryOp, l: u64, r: u64, signed: bool) -> Run<u64> {
    let (sl, sr) = (l as i64, r as i64);
    Ok(match op {
        BinaryOp::Add => l.wrapping_add(r),
        BinaryOp::Sub => l.wrapping_sub(r),
        BinaryOp::Mul => l.wrapping_mul(r),
        BinaryOp::Div | BinaryOp::Mod if r == 0 => return Err(Stop::Finding("divides by zero".to_string())),
        BinaryOp::Div => {
            if signed {
                sl.wrapping_div(sr) as u64
            } else {
                l / r
            }
        }
        BinaryOp::Mod => {
            if signed {
                sl.wrapping_rem(sr) as u64
            } else {
                l % r
            }
        }
        BinaryOp::BitAnd => l & r,
        BinaryOp::BitOr => l | r,
        BinaryOp::BitXor => l ^ r,
        BinaryOp::Shl => l << (r & 63),
        BinaryOp::Shr => {
            if signed {
                (sl >> (r & 63)) as u64
            } else {
                l >> (r & 63)
            }
        }
        BinaryOp::Eq => (l == r) as u64,
        BinaryOp::Ne => (l != r) as u64,
        BinaryOp::Lt => (if signed { sl < sr } else { l < r }) as u64,
        BinaryOp::Le => (if signed { sl <= sr } else { l <= r }) as u64,
        BinaryOp::Gt => (if signed { sl > sr } else { l > r }) as u64,
        BinaryOp::Ge => (if signed { sl >= sr } else { l >= r }) as u64,
        BinaryOp::Rotl64 => l.rotate_left((r & 63) as u32),
        BinaryOp::Rotr64 => l.rotate_right((r & 63) as u32),
        BinaryOp::Rotl32 => (l as u32).rotate_left((r & 31) as u32) as u64,
        BinaryOp::Rotr32 => (l as u32).rotate_right((r & 31) as u32) as u64,
        BinaryOp::And | BinaryOp::Or => return Err(Stop::Finding("ran `&&` or `||` as an instruction: a fault in the compiler's code".to_string())),
    })
}

/// A floating-point operation, its result as `bits` makes it; a comparison gives 0 or 1.
fn float_op(op: BinaryOp, l: f64, r: f64, bits: impl Fn(f64) -> u64) -> Run<u64> {
    Ok(match op {
        BinaryOp::Add => bits(l + r),
        BinaryOp::Sub => bits(l - r),
        BinaryOp::Mul => bits(l * r),
        BinaryOp::Div => bits(l / r),
        BinaryOp::Eq => (l == r) as u64,
        BinaryOp::Ne => (l != r) as u64,
        BinaryOp::Lt => (l < r) as u64,
        BinaryOp::Le => (l <= r) as u64,
        BinaryOp::Gt => (l > r) as u64,
        BinaryOp::Ge => (l >= r) as u64,
        _ => return Err(Stop::Finding(format!("rails cannot run `{op:?}` on a float: a fault in rails"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_values_widen_with_what_was_written() {
        assert_eq!(extend(0xFF, 0xFF, 1, true), (u64::MAX, 0xFF));
        assert_eq!(extend(0xFF, 0x01, 1, false), (0xFF, 0xFF));
        // A sign never written leaves the widened bytes unwritten.
        assert_eq!(extend(0x80, 0x00, 1, true).1, 0x00);
        assert_eq!(extend(0x1234, 0x01, 2, false), (0x1234, 0xFD));
    }

    #[test]
    fn integer_operations_are_the_processors() {
        assert_eq!(int_op(BinaryOp::Div, i64::MIN as u64, -1i64 as u64, true).ok(), Some(i64::MIN as u64));
        assert_eq!(int_op(BinaryOp::Shl, 1, 65, false).ok(), Some(2));
        assert_eq!(int_op(BinaryOp::Lt, -1i64 as u64, 0, true).ok(), Some(1));
        assert_eq!(int_op(BinaryOp::Lt, -1i64 as u64, 0, false).ok(), Some(0));
        assert!(int_op(BinaryOp::Mod, 1, 0, false).is_err());
        assert_eq!(int_op(BinaryOp::Rotl32, 0x8000_0001, 1, false).ok(), Some(3));
    }
}
