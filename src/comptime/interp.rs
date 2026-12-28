//! The compile-time interpreter: runs a function's IR where a constant is required.
//!
//! An expression the evaluator does not work out itself, such as a call, is wrapped in a
//! function of its own (`fn() { return expr }`), lowered with the `--debug` checks and
//! statement positions on, and run here. Code is lowered the first time it is called and kept.
//! It may use locals, records, arrays, slices and pointers into them, loops, recursion and
//! interface calls. It may not call foreign code, touch a module-level `var`, or use an
//! intrinsic with effects: each is an error that names the chain of calls that led to it.
//!
//! Memory is a set of regions: every stack slot, string and global the code touches is one.
//! An address is the region's number in its top 32 bits and the offset in the bottom 32, so
//! address arithmetic within a value works as it does on the machine, and an access outside
//! any value is caught.

use super::arith;
use super::eval::EvalError;
use super::fixed::{Init, Worked};
use super::kept::{self, Kept};
use super::value::Value;
use crate::ast::{BinaryOp, CallConv, UnaryOp};
use crate::builtins::Intrinsic;
use crate::ir::{BlockId, Instr, IrFn, IrLowerer, IrTy, MemSize, ProgramView, Terminator, VReg};
use crate::typed_ast::{NOWHERE, TypedBlock, TypedExpr, TypedExprKind, TypedFn, TypedStmt};
use crate::types::{FnId, GlobalId, Ty};
use crate::quick::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// Instructions one constant may run.
const STEP_LIMIT: u64 = 100_000_000;
/// Calls one constant may have in progress at once.
const DEPTH_LIMIT: usize = 1_000;
/// Memory one constant may use.
const MEMORY_LIMIT: usize = 256 << 20;

/// The tag of an address of a Strata function, and of a foreign one: as the number of a region, past any there is.
const FN_TAG: u64 = 0xFFFF_0000_0000_0000;
const EXTERN_TAG: u64 = 0xFFFE_0000_0000_0000;
const TAG_MASK: u64 = 0xFFFF_0000_0000_0000;
/// The tag of a string a constant holds inside an array or a record: its number among
/// `SEALED`, where its text is kept once the memory it was made in is gone.
const STR_TAG: u64 = 0xFFFD_0000_0000_0000;

/// Texts in the order they were met, and the number of each.
type Sealed = (Vec<std::sync::Arc<[u8]>>, Option<HashMap<std::sync::Arc<[u8]>, usize>>);

/// The texts of the strings constants hold inside arrays and records (BUG 370), each once.
static SEALED: std::sync::Mutex<Sealed> = std::sync::Mutex::new((Vec::new(), None));

pub(super) fn seal(text: &[u8]) -> u64 {
    let mut held = SEALED.lock().unwrap_or_else(|e| e.into_inner());
    let (texts, numbers) = &mut *held;
    let numbers = numbers.get_or_insert_with(HashMap::default);
    if let Some(&n) = numbers.get(text) {
        return STR_TAG | n as u64;
    }
    let kept: std::sync::Arc<[u8]> = text.into();
    texts.push(kept.clone());
    numbers.insert(kept, texts.len() - 1);
    STR_TAG | (texts.len() - 1) as u64
}

/// The text of the string a word of a compile-time value names, if it names one.
pub fn str_of(word: u64) -> Option<Vec<u8>> {
    if word & TAG_MASK != STR_TAG {
        return None;
    }
    let held = SEALED.lock().unwrap_or_else(|e| e.into_inner());
    held.0.get((word & !TAG_MASK) as usize).map(|t| t.to_vec())
}

/// The strings the value of `ty` at `bytes[at..]` holds, added to `out` as the place of each
/// one's pointer and its text: the words of a global the linker fills in
/// (`IrGlobal::init_strs`).
pub fn str_words(ty: &Ty, bytes: &[u8], at: usize, types: &crate::types::TypeTable, out: &mut Vec<(usize, Vec<u8>)>) {
    let word = |o: usize| bytes.get(o..o + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    match ty.base() {
        Ty::Slice(elem) if *elem.base() == Ty::U8 => out.extend(str_of(word(at)).map(|text| (at, text))),
        Ty::Optional(inner)
            if !matches!(inner.base(), Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. })
                && bytes.get(at + types.opt_flag_offset(ty.base())).copied().unwrap_or(0) != 0 =>
        {
            str_words(inner, bytes, at, types, out);
        }
        Ty::Array { elem, len } => {
            let size = types.size_of(elem);
            for i in 0..*len {
                str_words(elem, bytes, at + i * size, types, out);
            }
        }
        Ty::Struct(id) => {
            for f in &types.structs[*id].fields {
                str_words(&f.ty, bytes, at + f.offset, types, out);
            }
        }
        Ty::Union(_) | Ty::ErrorUnion { .. } => {
            for (t, off) in carried(ty.base(), bytes, at, types) {
                str_words(t, bytes, at + off, types, out);
            }
        }
        _ => {}
    }
}

/// What the choice or the result of type `ty` at `bytes[at..]` carries, by its tag: the type of each
/// thing, and where in the value it is.
fn carried<'a>(ty: &'a Ty, bytes: &[u8], at: usize, types: &'a crate::types::TypeTable) -> Vec<(&'a Ty, usize)> {
    let Some(value) = bytes.get(at..at + types.size_of(ty)) else { return Vec::new() };
    let tag = types.tag_of_bytes(ty, value);
    match ty {
        Ty::Union(id) => {
            let live = types.unions[*id].variants.iter().find(|v| v.tag == tag);
            live.map_or(Vec::new(), |v| v.payload_tys.iter().zip(v.payload_offsets.iter().copied()).collect())
        }
        Ty::ErrorUnion { ok, err } => vec![(if tag == 0 { &**ok } else { &**err }, types.error_payload_offset(ty))],
        _ => Vec::new(),
    }
}

struct Region {
    bytes: Vec<u8>,
    writable: bool,
}

/// One call in progress, for the chain an error names.
struct Frame {
    /// The function, whose name is made readable only if an error names it.
    func: Rc<IrFn>,
    line: u32,
}

/// The interpreter for one constant.
pub struct Machine<'a> {
    view: ProgramView<'a>,
    lowerer: IrLowerer<'a>,
    /// True for a function whose body is checked and so may run.
    ready: &'a dyn Fn(FnId) -> bool,
    fns: HashMap<FnId, Rc<IrFn>>,
    /// Each function's block positions by block number, made once per function.
    block_maps: HashMap<*const IrFn, Rc<HashMap<BlockId, usize>>>,
    regions: Vec<Region>,
    free: Vec<usize>,
    used: usize,
    strings: HashMap<usize, u64>,
    globals: HashMap<GlobalId, u64>,
    /// The fixed values worked out so far, and those being worked out now, outermost first.
    worked: &'a Worked,
    working: Vec<GlobalId>,
    /// The results of earlier builds; and one found there, which ends the run that was to make it.
    kept: &'a Kept,
    found: Option<Value>,
    /// A function was asked for that is still being checked.
    unready: bool,
    /// The memory in use when the value being worked out was begun.
    used_before: usize,
    /// How many types the descriptions held when last copied in.
    described: usize,
    /// Where what the headers of the descriptions point at is.
    described_rest: u64,
    /// Where what each type described starts as is, or 0; for as many as were worked out so far.
    started: Vec<u64>,
    steps: u64,
    /// The step at which to look for a kept result, or to give up.
    stop_at: u64,
    frames: Vec<Frame>,
    /// Register files of finished calls, kept to be used again.
    spare_regs: Vec<Vec<u64>>,
}

/// Why running stopped: an error to report, with the chain of calls at the point it happened.
struct Stop {
    chain: Vec<String>,
    error: EvalError,
}

type Run<T> = Result<T, Stop>;

impl<'a> Machine<'a> {
    pub fn new(view: ProgramView<'a>, ready: &'a dyn Fn(FnId) -> bool, worked: &'a Worked, kept: &'a Kept) -> Self {
        Machine {
            view,
            lowerer: IrLowerer::new(view, true, true, true),
            ready,
            fns: HashMap::default(),
            block_maps: HashMap::default(),
            // Region 0 is never handed out, so the null address is outside every value.
            regions: vec![Region { bytes: Vec::new(), writable: false }],
            free: Vec::new(),
            used: 0,
            strings: HashMap::default(),
            globals: HashMap::default(),
            worked,
            working: Vec::new(),
            kept,
            found: None,
            unready: false,
            used_before: 0,
            described: 0,
            described_rest: 0,
            started: Vec::new(),
            steps: 0,
            stop_at: STEP_LIMIT,
            frames: Vec::new(),
            spare_regs: Vec::new(),
        }
    }

    /// The value of the module-level `let` or `var` `gid`, worked out now if it is not yet: with
    /// steps and memory of its own, whatever the value that asks for it has used.
    pub fn fixed(&mut self, gid: GlobalId) -> Result<Arc<Value>, EvalError> {
        if let Some(v) = self.worked.borrow().get(&gid) {
            return Ok(v.clone());
        }
        let globals = self.view.globals;
        let Some(pending) = &globals[gid].pending else { return Err(EvalError::NotConstantGlobal(gid)) };
        if self.working.contains(&gid) {
            return Err(EvalError::Fault(format!("{} is needed to work itself out", pending.what)));
        }
        self.working.push(gid);
        // A mutable one is no other value's to read, but is made in the same way.
        let place = pending.place.as_ref();
        let look = place.is_some() && !self.kept.compare;
        let (mut result, steps) = self.eval_apart(&pending.expr, if look { kept::LOOK_AFTER } else { STEP_LIMIT });
        let types = self.view.types;
        if let Some(value) = self.found.take() {
            result = Ok(value);
        } else if steps >= kept::KEEP_AFTER
            && let (Ok(value), Some(place)) = (&result, place)
        {
            if !self.kept.compare {
                self.kept.keep(place, value, &pending.expr.ty, types);
            } else if let Err(why) = self.kept.compare(place, value, &pending.expr.ty, types) {
                result = Err(EvalError::Fault(why));
            }
        }
        self.working.pop();
        match result {
            Ok(value) => {
                let value = Arc::new(value);
                self.worked.borrow_mut().insert(gid, value.clone());
                Ok(value)
            }
            Err(e @ EvalError::Of(..)) => Err(e),
            Err(e) => Err(EvalError::Of(gid, Box::new(e))),
        }
    }

    /// The value of `e`, with steps and memory of its own, whatever is being run now; and the steps it took.
    fn eval_apart(&mut self, e: &TypedExpr, stop_at: u64) -> (Result<Value, EvalError>, u64) {
        let frames = std::mem::take(&mut self.frames);
        let steps = std::mem::take(&mut self.steps);
        let used_before = std::mem::replace(&mut self.used_before, self.used);
        let stop_at = std::mem::replace(&mut self.stop_at, stop_at);
        let result = self.eval(e);
        self.stop_at = stop_at;
        self.used_before = used_before;
        self.frames = frames;
        (result, std::mem::replace(&mut self.steps, steps))
    }

    /// What `e`, a field's default, gives; `None` of one that cannot be known when compiling. An error only of
    /// one that uses a function still being checked, which may be known later.
    pub fn default(&mut self, e: &TypedExpr) -> Result<Option<Init>, EvalError> {
        self.unready = false;
        // Asked for while the program is being checked, it is still as the checker has it.
        let mut e = e.clone();
        e.made_ready();
        match self.eval_apart(&e, STEP_LIMIT).0 {
            Ok(v) => Ok(Some(Init::of(&v, &e.ty, self.view.types, self.view.functions.len()))),
            Err(e) if self.unready => Err(e),
            Err(_) => Ok(None),
        }
    }

    /// The run has come to `stop_at`: it goes on, unless an earlier build's result makes the rest of
    /// it needless, or it has gone on too long.
    #[cold]
    fn past_stop(&mut self) -> Run<()> {
        if self.stop_at < STEP_LIMIT {
            self.stop_at = STEP_LIMIT;
            let pending = self.working.last().and_then(|&gid| self.view.globals[gid].pending.as_ref());
            self.found = pending.and_then(|p| self.kept.find(p.place.as_ref()?, &p.expr.ty, self.view.types));
            if self.found.is_none() {
                return Ok(());
            }
        }
        Err(self.stop(EvalError::Fault(format!("runs more than {STEP_LIMIT} steps"))))
    }

    /// The value of `e`, of a type a constant may hold, by running it.
    pub fn eval(&mut self, e: &TypedExpr) -> Result<Value, EvalError> {
        // The wrapper `e` runs in has no locals of its own: one read from outside `e` has no
        // value here (BUGS 184).
        if let Some(name) = outside_local(e) {
            return Err(EvalError::NotConstant(format!("the local variable `{name}`")));
        }
        // `fn() { return e }`, numbered past every real function so nothing calls it.
        let id = self.view.functions.len() + 1_000_000;
        let wrapper = TypedFn {
            id,
            name: "constant".to_string(),
            file: String::new(),
            params: Vec::new(),
            ret: e.ty.clone(),
            body: TypedBlock::made(vec![TypedStmt::Return(Some(e.clone()))]),
            conv: CallConv::Strata,
            instead: None,
        };
        let f = Rc::new(self.lowerer.lower_fn(&wrapper));
        let result = self.run_wrapper(&f, &e.ty);
        // It is run once, and its place in memory may be the next one's.
        self.block_maps.remove(&Rc::as_ptr(&f));
        result.map_err(|stop| {
            if stop.chain.is_empty() || matches!(stop.error, EvalError::Of(..)) {
                stop.error
            } else {
                EvalError::InCall { chain: stop.chain, reason: Box::new(stop.error) }
            }
        })
    }

    fn run_wrapper(&mut self, f: &Rc<IrFn>, ty: &Ty) -> Run<Value> {
        let types = self.view.types;
        let sret = if f.has_sret {
            let r = self.alloc(types.size_of(ty), true).map_err(|e| self.stop(e))?;
            Some(r)
        } else {
            None
        };
        let args: Vec<u64> = sret.into_iter().collect();
        let result = self.call(f, &args).and_then(|ret| self.value_of(ty, sret, ret));
        if let Some(addr) = sret {
            self.release(addr);
        }
        result
    }

    /// The value of type `ty` that a wrapper gave as `ret`, or wrote at `sret`.
    fn value_of(&self, ty: &Ty, sret: Option<u64>, ret: Option<u64>) -> Run<Value> {
        let types = self.view.types;
        let fault = |m: &str| Stop { chain: Vec::new(), error: EvalError::NotConstant(m.to_string()) };
        if let Some(addr) = sret {
            // A string is copied out; any other address would point into memory that is gone.
            if ty.is_byte_run() {
                let (ptr, len) = (self.read_u64(addr).map_err(|e| self.stop(e))?, self.read_u64(addr + 8).map_err(|e| self.stop(e))?);
                // One that nobody has filled may be any: it is empty.
                let len = if ptr == UNFILLED { 0 } else { len as usize };
                let bytes = self.read_bytes(ptr, len).map_err(|e| self.stop(e))?;
                return Ok(Value::Str(bytes.iter().map(|&b| b as char).collect()));
            }
            let mut bytes = self.read_bytes(addr, types.size_of(ty)).map_err(|e| self.stop(e))?;
            // A string inside it is kept by its text: its memory here is about to go.
            self.seal_strings(ty, &mut bytes, 0);
            if value_holds_address(ty, &bytes, 0, types) {
                return Err(fault("a value that holds an address into compile-time memory"));
            }
            return Ok(Value::Bytes(bytes));
        }
        let v = ret.unwrap_or(0);
        if ty.is_float() {
            return Ok(Value::Float(arith::round(f64::from_bits(v), *ty == Ty::F32)));
        }
        if value_holds_address(ty, &v.to_le_bytes(), 0, types) {
            return Err(fault("an address into compile-time memory"));
        }
        let (bits, signed) = arith::int_shape(ty).unwrap_or((64, true));
        Ok(Value::Int(arith::hold(v as i64, bits, signed)))
    }

    /// Replace each `str` the value of `ty` at `bytes[at..]` holds by a mark for its text
    /// (`seal`), read from where its pointer points while that memory is still here.
    fn seal_strings(&self, ty: &Ty, bytes: &mut [u8], at: usize) {
        let types = self.view.types;
        let word = |bytes: &[u8], o: usize| bytes.get(o..o + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
        match ty.base() {
            Ty::Slice(elem) if *elem.base() == Ty::U8 => {
                let (ptr, len) = (word(bytes, at), word(bytes, at + 8));
                let marked = matches!(ptr & TAG_MASK, FN_TAG | EXTERN_TAG | STR_TAG);
                if ptr >> 32 != 0
                    && !marked
                    && let Ok(text) = self.read_bytes(ptr, len as usize)
                    && let Some(to) = bytes.get_mut(at..at + 8)
                {
                    to.copy_from_slice(&seal(&text).to_le_bytes());
                }
            }
            Ty::Optional(inner)
                if !matches!(inner.base(), Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. })
                    && bytes.get(at + types.opt_flag_offset(ty.base())).copied().unwrap_or(0) != 0 =>
            {
                self.seal_strings(inner, bytes, at);
            }
            Ty::Array { elem, len } => {
                let size = types.size_of(elem);
                for i in 0..*len {
                    self.seal_strings(elem, bytes, at + i * size);
                }
            }
            Ty::Struct(id) => {
                for f in &types.structs[*id].fields {
                    self.seal_strings(&f.ty, bytes, at + f.offset);
                }
            }
            Ty::Union(_) | Ty::ErrorUnion { .. } => {
                for (t, off) in carried(ty.base(), bytes, at, types) {
                    self.seal_strings(t, bytes, at + off);
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------ memory

    fn alloc(&mut self, size: usize, writable: bool) -> Result<u64, EvalError> {
        self.used += size;
        if self.used - self.used_before.min(self.used) > MEMORY_LIMIT {
            return Err(EvalError::Fault(format!("uses more than {} MiB of memory", MEMORY_LIMIT >> 20)));
        }
        // A freed region's buffer is used again, zeroed, so a call's locals cost no allocation.
        let n = match self.free.pop() {
            Some(n) => {
                let r = &mut self.regions[n];
                r.bytes.clear();
                r.bytes.resize(size, 0);
                r.writable = writable;
                n
            }
            None => {
                self.regions.push(Region { bytes: vec![0; size], writable });
                self.regions.len() - 1
            }
        };
        Ok((n as u64) << 32)
    }

    fn release(&mut self, addr: u64) {
        let n = (addr >> 32) as usize;
        self.used -= self.regions[n].bytes.len();
        let r = &mut self.regions[n];
        r.bytes.clear();
        r.writable = false;
        self.free.push(n);
    }

    /// The region and offset of `len` bytes at `addr`, if they lie inside one value.
    fn locate(&self, addr: u64, len: usize, write: bool) -> Result<(usize, usize), EvalError> {
        let (n, off) = ((addr >> 32) as usize, (addr & 0xFFFF_FFFF) as usize);
        if addr == 0 {
            return Err(EvalError::Fault("reads or writes through a null pointer".into()));
        }
        match self.regions.get(n) {
            Some(r) if n != 0 && off + len <= r.bytes.len() => {
                if write && !r.writable {
                    return Err(EvalError::Fault("writes to a constant".into()));
                }
                Ok((n, off))
            }
            _ => Err(EvalError::Fault("reads or writes outside any value".into())),
        }
    }

    fn read_bytes(&self, addr: u64, len: usize) -> Result<Vec<u8>, EvalError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let (n, off) = self.locate(addr, len, false)?;
        Ok(self.regions[n].bytes[off..off + len].to_vec())
    }

    fn read_u64(&self, addr: u64) -> Result<u64, EvalError> {
        let b = self.read_bytes(addr, 8)?;
        Ok(u64::from_le_bytes(b.try_into().unwrap()))
    }

    fn load(&self, addr: u64, size: MemSize, signed: bool) -> Result<u64, EvalError> {
        let len = mem_len(size);
        let (n, off) = self.locate(addr, len, false)?;
        let b = &self.regions[n].bytes[off..off + len];
        let mut w = [0u8; 8];
        w[..len].copy_from_slice(b);
        let raw = u64::from_le_bytes(w);
        Ok(match size {
            MemSize::F32 => match arith::held_f32(raw as u32) {
                Some(v) => v.to_bits(),
                None => return Err(EvalError::NotConstant("an `f32` that is a signalling NaN".into())),
            },
            MemSize::F64 | MemSize::B8 => raw,
            _ => arith::hold(raw as i64, len as u32 * 8, signed) as u64,
        })
    }

    fn store(&mut self, addr: u64, val: u64, size: MemSize) -> Result<(), EvalError> {
        let len = mem_len(size);
        let (n, off) = self.locate(addr, len, true)?;
        let word = match size {
            MemSize::F32 => (f64::from_bits(val) as f32).to_bits() as u64,
            _ => val,
        };
        self.regions[n].bytes[off..off + len].copy_from_slice(&word.to_le_bytes()[..len]);
        Ok(())
    }

    /// The address of string constant `sid`, placed the first time it is used, with the zero after it
    /// that a built program's has.
    fn string_addr(&mut self, sid: usize) -> Result<u64, EvalError> {
        if let Some(&a) = self.strings.get(&sid) {
            return Ok(a);
        }
        let bytes = self.lowerer.strings()[sid].clone();
        let a = self.alloc(bytes.len() + 1, false)?;
        self.regions[(a >> 32) as usize].bytes[..bytes.len()].copy_from_slice(&bytes);
        self.strings.insert(sid, a);
        Ok(a)
    }

    /// The address of global `gid`. A module-level `var` is refused: it may change before the
    /// program reads it. Globals the compiler makes, such as interface tables, are writable.
    fn global_addr(&mut self, gid: GlobalId) -> Result<u64, EvalError> {
        if self.lowerer.type_info_global() == Some(gid) {
            return self.descriptions(gid);
        }
        if let Some(&a) = self.globals.get(&gid) {
            return Ok(a);
        }
        let user = self.view.globals.get(gid);
        if user.is_some_and(|g| g.mutable) {
            return Err(EvalError::NotConstantGlobal(gid));
        }
        if let Some(g) = user.filter(|g| g.pending.is_some()) {
            let value = self.fixed(gid)?;
            let types = self.view.types;
            self.lowerer.give(g, &Init::of(&value, &g.ty, types, self.view.functions.len()));
        }
        let g = self.lowerer.globals()[gid].clone();
        let a = self.alloc(g.size, user.is_none())?;
        self.regions[(a >> 32) as usize].bytes.copy_from_slice(&g.init_bytes);
        // A string constant's address is filled in when the program is linked.
        if let Some(sid) = g.init_str {
            let p = self.string_addr(sid)?;
            self.regions[(a >> 32) as usize].bytes[..8].copy_from_slice(&p.to_le_bytes());
        }
        for &(at, sid) in &g.init_strs {
            let p = self.string_addr(sid)?;
            self.regions[(a >> 32) as usize].bytes[at..at + 8].copy_from_slice(&p.to_le_bytes());
        }
        // So is each function's address, such as a method in an interface's table.
        for &(at, fid) in &g.init_fns {
            self.regions[(a >> 32) as usize].bytes[at..at + 8].copy_from_slice(&(FN_TAG | fid as u64).to_le_bytes());
        }
        self.globals.insert(gid, a);
        Ok(a)
    }

    /// The descriptions `type_info` gives, read-only. Code lowered while running may ask for a
    /// type not yet described: more is then added to the end of them. The headers, one for each
    /// type, and what they point at are each a region that grows, so a description stays where it
    /// is and a type has one address, by which types are compared (BUG 475).
    fn descriptions(&mut self, gid: GlobalId) -> Result<u64, EvalError> {
        let first = self.described(gid)?;
        if self.lowerer.asks_starts() && self.started.len() < self.described {
            while self.started.len() < self.described {
                let index = self.started.len();
                // A default that asks for its own record's start finds none.
                self.started.push(0);
                match self.start(index) {
                    Ok(a) => self.started[index] = a,
                    Err(e) => {
                        self.started.truncate(index);
                        return Err(e);
                    }
                }
            }
            self.point_to_starts(first);
        }
        Ok(first)
    }

    /// Where what the type described as number `index` starts as is, made now; 0 for one with no default.
    fn start(&mut self, index: usize) -> Result<u64, EvalError> {
        let Some(id) = self.lowerer.record_described(index) else { return Ok(0) };
        let mut unready = None;
        let start = crate::starts::of(self.view, id, &mut |e| self.default(e).unwrap_or_else(|e| {
            unready = Some(e);
            None
        }));
        if let Some(e) = unready {
            return Err(e);
        }
        let Some(mut start) = start else { return Ok(0) };
        for (at, text) in start.strs {
            let sid = self.lowerer.intern_string(&text);
            start.bytes[at..at + 8].copy_from_slice(&self.string_addr(sid)?.to_le_bytes());
        }
        for (at, f) in start.fns {
            start.bytes[at..at + 8].copy_from_slice(&(FN_TAG | f as u64).to_le_bytes());
        }
        let a = self.alloc(start.bytes.len(), false)?;
        self.regions[(a >> 32) as usize].bytes = start.bytes;
        Ok(a)
    }

    /// Write where each start is into the descriptions, whose headers are at `first`.
    fn point_to_starts(&mut self, first: u64) {
        for (index, a) in self.started.iter().enumerate().filter(|(_, a)| **a != 0) {
            let at = self.lowerer.start_word(index);
            self.regions[(first >> 32) as usize].bytes[at..at + 8].copy_from_slice(&a.to_le_bytes());
        }
    }

    /// The descriptions without what each type starts as, but for those worked out before.
    fn described(&mut self, gid: GlobalId) -> Result<u64, EvalError> {
        if let Some(&a) = self.globals.get(&gid)
            && self.lowerer.type_info_count() == self.described
        {
            return Ok(a);
        }
        self.lowerer.finish_type_infos();
        let g = self.lowerer.globals()[gid].clone();
        let headers = self.lowerer.type_info_headers();
        let (first, rest) = match self.globals.get(&gid) {
            Some(&a) => (a, self.described_rest),
            None => (self.alloc(0, false)?, self.alloc(0, false)?),
        };
        let place = |at: usize| if at < headers { (first, at) } else { (rest, at - headers) };
        let mut bytes = g.init_bytes;
        // The words that point into the descriptions point to where each part of them is.
        for &(at, target) in &g.init_self {
            let (region, off) = place(target);
            bytes[at..at + 8].copy_from_slice(&(region + off as u64).to_le_bytes());
        }
        let tail = bytes.split_off(headers);
        for (region, now) in [(first, bytes), (rest, tail)] {
            let r = &mut self.regions[(region >> 32) as usize];
            self.used += now.len() - r.bytes.len();
            r.bytes = now;
        }
        self.globals.insert(gid, first);
        self.described_rest = rest;
        self.described = self.lowerer.type_info_count();
        self.point_to_starts(first);
        Ok(first)
    }

    // ------------------------------------------------------------------ running

    fn stop(&self, error: EvalError) -> Stop {
        let chain = self
            .frames
            .iter()
            .map(|f| {
                let name = crate::diag::readable(&f.func.name);
                if f.line > 0 { format!("{name} (line {})", f.line) } else { name }
            })
            .collect();
        Stop { chain, error }
    }

    /// The function `id`, lowered the first time it is called.
    fn function(&mut self, id: FnId) -> Result<Rc<IrFn>, EvalError> {
        if let Some(f) = self.fns.get(&id) {
            return Ok(f.clone());
        }
        let tf = &self.view.functions[id];
        if tf.conv.is_foreign() {
            return Err(EvalError::NotConstant(format!("`{}`, a function for foreign code", crate::diag::readable(&tf.name))));
        }
        if !(self.ready)(id) {
            self.unready = true;
            return Err(EvalError::NotConstant(format!(
                "`{}`, which is still being checked: a function cannot run at compile time from inside itself or its group",
                crate::diag::readable(&tf.name)
            )));
        }
        let asked = self.lowerer.asks_starts();
        let f = Rc::new(match tf.instead {
            Some(crate::builtins::Instead::WhenCompiling(n)) => {
                let number = TypedExpr { ty: tf.ret.clone(), kind: TypedExprKind::Int(n), at: NOWHERE };
                let gives = if tf.ret == Ty::Void { None } else { Some(number) };
                let body = TypedBlock::made(vec![TypedStmt::Return(gives)]);
                self.lowerer.lower_fn(&TypedFn { body, ..tf.clone() })
            }
            _ => self.lowerer.lower_fn(tf),
        });
        self.fns.insert(id, f.clone());
        // The first that reads what a record starts as: the descriptions at hand have none yet.
        if !asked && self.lowerer.asks_starts()
            && let Some(gid) = self.lowerer.type_info_global().filter(|gid| self.globals.contains_key(gid))
        {
            self.descriptions(gid)?;
        }
        Ok(f)
    }

    fn call(&mut self, f: &Rc<IrFn>, args: &[u64]) -> Run<Option<u64>> {
        if self.frames.len() >= DEPTH_LIMIT {
            return Err(self.stop(EvalError::Fault(format!("goes more than {DEPTH_LIMIT} calls deep"))));
        }
        // A value worked out for another, in the midst of its calls, has a count of its own.
        if crate::stack::nesting_too_deep() {
            return Err(self.stop(EvalError::Fault("goes too deep: it needs values that need others in turn, each some way into its calls".into())));
        }
        // The wrapper the constant runs in is not a call the programmer wrote.
        let named = f.id < self.view.functions.len();
        if named {
            self.frames.push(Frame { func: f.clone(), line: 0 });
        }
        let mut slots = Vec::with_capacity(f.slots.len());
        for s in &f.slots {
            match self.alloc(s.size.max(1), true) {
                Ok(a) => slots.push(a),
                Err(e) => {
                    let stop = self.stop(e);
                    for &a in &slots {
                        self.release(a);
                    }
                    return Err(stop);
                }
            }
        }
        let blocks = match self.block_maps.get(&Rc::as_ptr(f)) {
            Some(m) => m.clone(),
            None => {
                let m: Rc<HashMap<BlockId, usize>> = Rc::new(f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect());
                self.block_maps.insert(Rc::as_ptr(f), m.clone());
                m
            }
        };
        let result = self.run_body(f, args, &slots, &blocks);
        for &a in &slots {
            self.release(a);
        }
        if named && result.is_ok() {
            self.frames.pop();
        }
        result
    }

    fn run_body(&mut self, f: &IrFn, args: &[u64], slots: &[u64], block_at: &HashMap<BlockId, usize>) -> Run<Option<u64>> {
        let mut regs = self.spare_regs.pop().unwrap_or_default();
        regs.clear();
        regs.resize(f.vreg_types.len().max(1), 0);
        let result = self.run_blocks(f, args, slots, block_at, &mut regs);
        self.spare_regs.push(regs);
        result
    }

    fn run_blocks(
        &mut self,
        f: &IrFn,
        args: &[u64],
        slots: &[u64],
        block_at: &HashMap<BlockId, usize>,
        regs: &mut [u64],
    ) -> Run<Option<u64>> {
        for (&(p, _), &a) in f.params.iter().zip(args) {
            regs[p] = a;
        }
        let mut bi = 0usize;
        loop {
            let bb = &f.blocks[bi];
            for ins in &bb.instrs {
                self.steps += 1;
                if self.steps > self.stop_at {
                    self.past_stop()?;
                }
                self.step(f, ins, regs, slots)?;
            }
            // A block's ending is a step too: a loop with an empty body is only jumps (BUGS 183).
            self.steps += 1;
            if self.steps > self.stop_at {
                self.past_stop()?;
            }
            let next = match &bb.term {
                Terminator::Jump(t) => *t,
                Terminator::Branch { cond, then_bb, else_bb } => {
                    if regs[*cond] != 0 { *then_bb } else { *else_bb }
                }
                Terminator::Ret(v) => return Ok(v.map(|(r, _)| regs[r])),
                Terminator::Switch { val, lo, targets, default } => {
                    let k = (regs[*val] as i64).wrapping_sub(*lo) as u64;
                    targets.get(k as usize).copied().unwrap_or(*default)
                }
                Terminator::TailCall { .. } | Terminator::None => {
                    return Err(self.stop(EvalError::NotConstant("code compile time cannot follow".into())));
                }
            };
            // Blocks are usually numbered by their position; the map is for those that are not.
            bi = if f.blocks.get(next).is_some_and(|b| b.id == next) { next } else { block_at[&next] };
        }
    }

    fn step(&mut self, f: &IrFn, ins: &Instr, regs: &mut [u64], slots: &[u64]) -> Run<()> {
        let is_f32 = |r: VReg| f.vreg_types[r] == IrTy::F32;
        macro_rules! check {
            ($e:expr) => {
                match $e {
                    Ok(v) => v,
                    Err(e) => return Err(self.stop(e)),
                }
            };
        }
        match ins {
            Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } => {}
            Instr::WideLoad { .. } | Instr::WideStore { .. } | Instr::LoadWhere { .. } | Instr::StoreWhere { .. } | Instr::WideOp { .. } | Instr::WideMath { .. } | Instr::Splat { .. } | Instr::Shuffle { .. } | Instr::WideSelect { .. } | Instr::WideMask { .. } => {
                unreachable!("lanes are made by the optimizer, after which nothing is interpreted")
            }
            Instr::Pos { line, .. } => {
                if f.id < self.view.functions.len()
                    && let Some(fr) = self.frames.last_mut()
                {
                    fr.line = *line;
                }
            }
            Instr::ConstInt { dst, val } => regs[*dst] = *val as u64,
            Instr::ConstFloat { dst, val } => regs[*dst] = arith::round(*val, is_f32(*dst)).to_bits(),
            Instr::Copy { dst, src } => regs[*dst] = regs[*src],
            Instr::StringAddr { dst, str_id } => regs[*dst] = check!(self.string_addr(*str_id)),
            Instr::GlobalAddr { dst, global_id } => regs[*dst] = check!(self.global_addr(*global_id)),
            Instr::FnAddr { dst, fn_id } => regs[*dst] = FN_TAG | *fn_id as u64,
            Instr::ExternAddr { dst, extern_id } => regs[*dst] = EXTERN_TAG | *extern_id as u64,
            Instr::SlotAddr { dst, slot } => regs[*dst] = slots[*slot],
            Instr::Load { dst, addr, size, signed } => regs[*dst] = check!(self.load(regs[*addr], *size, *signed)),
            Instr::Store { addr, val, size } => check!(self.store(regs[*addr], regs[*val], *size)),
            Instr::MemCopy { dst, src, size, .. } => {
                if *size > 0 {
                    let (sn, soff) = check!(self.locate(regs[*src], *size, false));
                    let (n, off) = check!(self.locate(regs[*dst], *size, true));
                    if sn == n {
                        self.regions[n].bytes.copy_within(soff..soff + size, off);
                    } else {
                        // Two regions: borrow both, the lower first.
                        let (lo, hi) = self.regions.split_at_mut(n.max(sn));
                        let (from, to) = if sn < n { (&lo[sn], &mut hi[0]) } else { (&hi[0], &mut lo[n]) };
                        to.bytes[off..off + size].copy_from_slice(&from.bytes[soff..soff + size]);
                    }
                }
            }
            Instr::MemZero { dst, size } => {
                if *size > 0 {
                    let (n, off) = check!(self.locate(regs[*dst], *size, true));
                    self.regions[n].bytes[off..off + size].fill(0);
                }
            }
            Instr::AddImm { dst, src, imm } => regs[*dst] = regs[*src].wrapping_add(*imm as u64),
            Instr::MulImm { dst, src, imm } => regs[*dst] = (regs[*src] as i64).wrapping_mul(*imm as i64) as u64,
            Instr::DivImm { dst, src, divisor, signed, rem } => {
                let op = if *rem { BinaryOp::Mod } else { BinaryOp::Div };
                regs[*dst] = arith::int_binop(op, regs[*src] as i64, *divisor, *signed).unwrap_or(0) as u64;
            }
            Instr::ShlImm { dst, src, shift } => regs[*dst] = regs[*src].wrapping_shl(*shift as u32),
            Instr::ShrImm { dst, src, shift, signed } => {
                regs[*dst] = if *signed {
                    ((regs[*src] as i64) >> *shift) as u64
                } else {
                    regs[*src] >> *shift
                };
            }
            Instr::BinOp { dst, op, lhs, rhs, ty, signed } => {
                let (a, b) = (regs[*lhs], regs[*rhs]);
                regs[*dst] = match ty {
                    IrTy::F32 | IrTy::F64 => {
                        let r = check!(
                            arith::float_binop(*op, f64::from_bits(a), f64::from_bits(b), *ty == IrTy::F32)
                                .ok_or_else(|| EvalError::NotConstant("an operation floats do not have".into()))
                        );
                        if is_comparison(*op) { r as u64 } else { r.to_bits() }
                    }
                    _ => check!(
                        arith::int_binop(*op, a as i64, b as i64, *signed)
                            .ok_or_else(|| EvalError::Fault("division by zero".into()))
                    ) as u64,
                };
            }
            Instr::UnOp { dst, op, src, ty } => {
                let v = regs[*src];
                let float = matches!(ty, IrTy::F32 | IrTy::F64);
                regs[*dst] = match op {
                    UnaryOp::Neg if float => arith::round(-f64::from_bits(v), *ty == IrTy::F32).to_bits(),
                    UnaryOp::Neg => (v as i64).wrapping_neg() as u64,
                    UnaryOp::Not => (v == 0) as u64,
                    UnaryOp::BitNot => !v,
                };
            }
            Instr::Math { dst, op, args, ty } => {
                let r = arith::math(*op, args.map(|a| regs[a]), *ty);
                regs[*dst] = check!(r.ok_or_else(|| EvalError::NotConstant("the bits of an `f32` that is a NaN".into())));
            }
            Instr::IntToFloat { dst, src, signed } => {
                regs[*dst] = arith::int_to_float(regs[*src] as i64, 64, *signed, is_f32(*dst)).to_bits();
            }
            Instr::FloatToInt { dst, src, size, signed } => {
                regs[*dst] = arith::float_to_int(f64::from_bits(regs[*src]), mem_len(*size) as u32 * 8, *signed) as u64;
            }
            Instr::FloatCast { dst, src, to_f32 } => regs[*dst] = arith::round(f64::from_bits(regs[*src]), *to_f32).to_bits(),
            Instr::Trunc { dst, src, size, signed } => {
                regs[*dst] = arith::hold(regs[*src] as i64, mem_len(*size) as u32 * 8, *signed) as u64;
            }
            // Formed by the optimizer, after which no program is run here.
            Instr::Taken { .. } | Instr::Give { .. } => unreachable!("the program is run as lowered"),
            Instr::Select { dst, cond, yes, no } => regs[*dst] = regs[if regs[*cond] != 0 { *yes } else { *no }],
            Instr::Call { dst, fn_id, args, .. } => {
                let callee = check!(self.function(*fn_id));
                let vals: Vec<u64> = args.iter().map(|&(r, _)| regs[r]).collect();
                let r = self.call(&callee, &vals)?;
                if let Some(d) = dst {
                    regs[*d] = r.unwrap_or(0);
                }
            }
            Instr::CallIndirect { dst, callee, args, .. } => {
                let target = regs[*callee];
                let vals: Vec<u64> = args.iter().map(|&(r, _)| regs[r]).collect();
                let r = match target & TAG_MASK {
                    FN_TAG => {
                        let callee = check!(self.function((target & !TAG_MASK) as usize));
                        self.call(&callee, &vals)?
                    }
                    EXTERN_TAG => return Err(self.stop(self.foreign((target & !TAG_MASK) as usize))),
                    _ => return Err(self.stop(EvalError::Fault("calls through an address that is not a function".into()))),
                };
                if let Some(d) = dst {
                    regs[*d] = r.unwrap_or(0);
                }
            }
            Instr::CallExtern { extern_id, .. } => return Err(self.stop(self.foreign(*extern_id))),
            Instr::Intrinsic { op: Intrinsic::Fault, args, .. } => {
                let msg = check!(self.read_bytes(regs[args[0]], regs[args[1]] as usize));
                return Err(self.stop(EvalError::Fault(String::from_utf8_lossy(&msg).trim_end().to_string())));
            }
            Instr::Intrinsic { op: Intrinsic::Keep, .. } => {}
            Instr::Intrinsic { op: Intrinsic::Same, dst, args } => {
                if let Some(d) = dst {
                    regs[*d] = regs[args[0]];
                }
            }
            Instr::Intrinsic { op, .. } => {
                let what = match op {
                    Intrinsic::AtomicLoad { .. }
                    | Intrinsic::AtomicStore { .. }
                    | Intrinsic::AtomicXchg { .. }
                    | Intrinsic::AtomicCas { .. }
                    | Intrinsic::AtomicFetch { .. }
                    | Intrinsic::Fence { .. }
                    | Intrinsic::SpinHint => "an atomic operation",
                    Intrinsic::DebugBuild => "`debug_build()`, which differs between builds",
                    Intrinsic::Cpuid | Intrinsic::Xcr0 | Intrinsic::Cycles | Intrinsic::Prefetch => {
                        "a std.cpu instruction, which asks the processor running the program"
                    }
                    _ => "a vector instruction",
                };
                return Err(self.stop(EvalError::NotConstant(what.into())));
            }
        }
        Ok(())
    }

    fn foreign(&self, extern_id: usize) -> EvalError {
        let e = &self.lowerer.externs()[extern_id];
        EvalError::NotConstant(format!("foreign code, `{}!{}`", e.dll, e.name))
    }
}

fn mem_len(size: MemSize) -> usize {
    match size {
        MemSize::B1 => 1,
        MemSize::B2 => 2,
        MemSize::B4 | MemSize::F32 => 4,
        MemSize::B8 | MemSize::F64 => 8,
        MemSize::Row { .. } => unreachable!("a program run when compiling is lowered without rows"),
    }
}

fn is_comparison(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge)
}

/// The function a word of a compile-time value names, if it is a function's address.
pub fn fn_of(word: u64) -> Option<FnId> {
    (word & TAG_MASK == FN_TAG).then_some((word & !TAG_MASK) as FnId)
}

/// The functions whose addresses the value of `ty` at `bytes[at..]` holds, added to `out` as
/// each one's place in the value: the words of a global the linker fills in
/// (`IrGlobal::init_fns`). What `value_holds_address` lets through, this finds.
pub fn fn_words(ty: &Ty, bytes: &[u8], at: usize, types: &crate::types::TypeTable, out: &mut Vec<(usize, FnId)>) {
    let word = |o: usize| bytes.get(o..o + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    match ty.base() {
        Ty::Fn { .. } => out.extend(fn_of(word(at)).map(|f| (at, f))),
        Ty::Optional(inner) => match inner.base() {
            Ty::Fn { .. } => out.extend(fn_of(word(at)).map(|f| (at, f))),
            Ty::Ptr(_) | Ty::Row(_) => {}
            _ => {
                if bytes.get(at + types.opt_flag_offset(ty.base())).copied().unwrap_or(0) != 0 {
                    fn_words(inner, bytes, at, types, out);
                }
            }
        },
        Ty::Array { elem, len } => {
            let size = types.size_of(elem);
            for i in 0..*len {
                fn_words(elem, bytes, at + i * size, types, out);
            }
        }
        Ty::Struct(id) => {
            for f in &types.structs[*id].fields {
                fn_words(&f.ty, bytes, at + f.offset, types, out);
            }
        }
        Ty::Union(_) | Ty::ErrorUnion { .. } => {
            for (t, off) in carried(ty.base(), bytes, at, types) {
                fn_words(t, bytes, at + off, types, out);
            }
        }
        _ => {}
    }
}

/// What `mem.unfilled` leaves in each word of a checked build; in another, 0.
const UNFILLED: u64 = 0xAAAA_AAAA_AAAA_AAAA;

/// Whether the value of `ty` at `bytes[at..]` holds an address into compile-time memory, which a
/// constant cannot keep. Every such address is at least `1 << 32` (region 0 is never handed
/// out), so a null pointer, or the aligned pointer of an empty slice or `Vec`, is not one; nor is a word that
/// nobody has filled. An interface value is one, unless nobody has filled it. A choice or a result holds what its tag says it carries. A function's
/// address is not one: it is the function's number under a mark, which the linker makes its
/// address (`fn_words`).
fn value_holds_address(ty: &Ty, bytes: &[u8], at: usize, types: &crate::types::TypeTable) -> bool {
    let word = |o: usize| bytes.get(o..o + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    let address = |word: u64| word >> 32 != 0 && word != UNFILLED;
    match ty.base() {
        // A string kept by its text is no address (`seal`).
        Ty::Slice(elem) if *elem.base() == Ty::U8 => address(word(at)) && word(at) & TAG_MASK != STR_TAG,
        Ty::Ptr(_) | Ty::Row(_) | Ty::Slice(_) => address(word(at)),
        Ty::Fn { .. } => ![0, UNFILLED].contains(&word(at)) && fn_of(word(at)).is_none(),
        Ty::Interface(_) => [at, at + 8].iter().any(|&at| ![0, UNFILLED].contains(&word(at))),
        Ty::Optional(inner) => match inner.base() {
            Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. } => value_holds_address(inner, bytes, at, types),
            // A `?T` that holds nothing holds no address, whatever `T` could hold.
            _ => {
                let has = bytes.get(at + types.opt_flag_offset(ty.base())).copied().unwrap_or(1);
                has != 0 && value_holds_address(inner, bytes, at, types)
            }
        },
        Ty::Array { elem, len } => {
            let size = types.size_of(elem);
            (0..*len).any(|i| value_holds_address(elem, bytes, at + i * size, types))
        }
        Ty::Struct(id) => types.structs[*id].fields.iter().any(|f| value_holds_address(&f.ty, bytes, at + f.offset, types)),
        Ty::Union(_) | Ty::ErrorUnion { .. } => carried(ty.base(), bytes, at, types).into_iter().any(|(t, off)| value_holds_address(t, bytes, at + off, types)),
        _ => false,
    }
}

/// A local variable `e` reads that is declared outside it, if there is one.
pub fn outside_local(e: &TypedExpr) -> Option<String> {
    let mut names = Names::default();
    names.expr(e);
    names.outside
}

/// The names in scope at a place in an expression, which are those declared in it before that place.
#[derive(Default)]
struct Names<'e> {
    declared: Vec<&'e str>,
    /// The first by name of those read where no one in scope declares them.
    outside: Option<String>,
}

impl<'e> Names<'e> {
    /// What `walk` declares ends with it.
    fn within(&mut self, walk: impl FnOnce(&mut Self)) {
        let open = self.declared.len();
        walk(self);
        self.declared.truncate(open);
    }

    fn expr(&mut self, e: &'e TypedExpr) {
        use crate::typed_ast::TypedExprKind as K;
        match &e.kind {
            K::Local(n) => {
                if !self.declared.contains(&n.as_str()) && self.outside.as_ref().is_none_or(|first| n < first) {
                    self.outside = Some(n.clone());
                }
            }
            K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Global(_) | K::FnRef(_) | K::ExternRef(_) => {}
            K::Unary { expr, .. } | K::Cast { expr, .. } | K::OptWrap(expr) | K::OptHas(expr) | K::OptValue(expr) => self.expr(expr),
            K::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            K::Call { args, .. } | K::CallExtern { args, .. } | K::Intrinsic { args, .. } => args.iter().for_each(|x| self.expr(x)),
            K::CallIndirect { callee: first, args } | K::InterfaceCall { receiver: first, args, .. } => {
                self.expr(first);
                args.iter().for_each(|x| self.expr(x));
            }
            K::MakeInterface { data_ptr, .. } => self.expr(data_ptr),
            K::Field { base, .. } | K::BitField { base, .. } | K::SlicePtr(base) | K::SliceLen(base) | K::Deref(base) | K::AddrOf(base) | K::Try(base) | K::Err(base) => self.expr(base),
            K::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            K::SliceExpr { base, start, end } => {
                self.expr(base);
                start.iter().chain(end).for_each(|x| self.expr(x));
            }
            K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => fields.iter().for_each(|(_, x)| self.expr(x)),
            K::ArrayLit(items) => items.iter().for_each(|x| self.expr(x)),
            K::ArrayRepeat { val, .. } => self.expr(val),
            K::Ok(inner) => inner.iter().for_each(|x| self.expr(x)),
            K::Catch { expr, err_binding, handler } => {
                self.expr(expr);
                self.within(|names| {
                    names.declared.extend(err_binding.as_deref().map(|(n, _)| n.as_str()));
                    names.block(handler);
                });
            }
            K::IfExpr { cond, then_expr, else_expr } => {
                self.expr(cond);
                self.expr(then_expr);
                self.expr(else_expr);
            }
            K::MatchExpr { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.within(|names| {
                        names.pattern(&arm.pattern);
                        arm.guard.iter().for_each(|g| names.expr(g));
                        names.expr(&arm.body);
                    });
                }
            }
            K::Bits { x, n, .. } => {
                self.expr(x);
                self.expr(n);
            }
            // The value reads the names the statements before it declared.
            K::Block { body, value } => self.within(|names| {
                body.stmts.iter().for_each(|s| names.stmt(s));
                names.expr(value);
            }),
        }
    }

    /// The names a pattern gives are in scope for what it compares with.
    fn pattern(&mut self, p: &'e crate::typed_ast::TypedPattern) {
        self.declared.extend(p.bindings().iter().map(|b| b.name.as_str()));
        p.each(&mut |p| {
            if let crate::typed_ast::TypedPattern::Held(h) = p {
                self.declared.push(&h.name);
            }
        });
        p.exprs(&mut |e| self.expr(e));
    }

    fn block(&mut self, b: &'e TypedBlock) {
        self.within(|names| b.stmts.iter().for_each(|s| names.stmt(s)));
    }

    fn stmt(&mut self, s: &'e TypedStmt) {
        use crate::typed_ast::TypedLoopKind;
        match s {
            // The value is read before the name is in scope.
            TypedStmt::Let { name, init, .. } => {
                self.expr(init);
                self.declared.push(name);
            }
            TypedStmt::LetPattern { pattern, init, .. } => {
                self.expr(init);
                self.pattern(pattern);
            }
            TypedStmt::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            TypedStmt::Expr(e) | TypedStmt::Assert { cond: e, .. } | TypedStmt::Return(Some(e)) | TypedStmt::Panic { msg: Some(e), .. } => self.expr(e),
            TypedStmt::Return(None) | TypedStmt::Break(_) | TypedStmt::Continue(_) | TypedStmt::Panic { msg: None, .. } => {}
            TypedStmt::If { cond, then_block, else_block } => {
                self.expr(cond);
                self.block(then_block);
                else_block.iter().for_each(|b| self.block(b));
            }
            TypedStmt::Loop { kind, body, .. } => self.within(|names| {
                match &**kind {
                    TypedLoopKind::Infinite => {}
                    TypedLoopKind::While(c) => names.expr(c),
                    TypedLoopKind::Range { var, start, end, .. } => {
                        names.expr(start);
                        names.expr(end);
                        names.declared.push(var);
                    }
                    TypedLoopKind::Each { index_var, var, iterable, .. } => {
                        names.expr(iterable);
                        names.declared.push(var);
                        names.declared.extend(index_var.as_deref());
                    }
                }
                names.block(body);
            }),
            TypedStmt::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.within(|names| {
                        names.pattern(&arm.pattern);
                        arm.guard.iter().for_each(|g| names.expr(g));
                        names.block(&arm.body);
                    });
                }
            }
            TypedStmt::Defer(inner) | TypedStmt::ErrDefer(inner) => self.within(|names| names.stmt(inner)),
            TypedStmt::Block(inner) => self.block(inner),
        }
    }
}
