//! The compiled engine (REFERENCE.md §12, "Speed: two engines"; M334): `memory`'s checks compiled into the
//! program, as AddressSanitizer's are. The program is built as `native` builds it, on rails' own
//! `std`, with a pass through the compiler's extra pass (M322) that turns rails' `mem` to its
//! shadowed heap (`rails_compiled`) and calls a check before each load, store, copy and zeroing of
//! the program's own code, but for those at an address known to be a local's or a global's. A byte of the heap is live or not, written or not, freed or not, and an
//! access outside a live block, after a free, or reading a byte never written stops the program at
//! it, with its stack; rails reads the stop into the same report as the exact engine's.
//!
//! It is less exact than the exact engine: a pointer that strays into another live block is not
//! noticed, the stack and globals are not checked. Leaks are counted when the
//! program's `main` returns, each block still live by its size; where each was made is the
//! exact engine's to say, and the replay of such a run asks for it.
//!
//! With `threads` (M339) the pass also turns on rails' race checks (`rails_race`): each access of
//! the heap and of the program's writable data is checked against up to four earlier ones of its
//! 8 bytes by other threads, as ThreadSanitizer checks, two atomic ones apart, and each atomic
//! releases into or acquires from its address as its order asks; `std.sync`'s locks, events, threads started and joined do
//! the same in rails' own `sync`. Its own code is not checked for races: it reads a lock's owner
//! to say who holds it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use strata::builtins::Intrinsic;
use strata::ir::{Instr, IrFn, IrProgram, IrTy, SlotId, VReg, is_stds};
use strata::opt::{instr_def_any, mem_size_bytes, remap_uses};

// A new register of the function whose registers' types are `types`.
fn new_reg(types: &mut Vec<IrTy>) -> usize {
    types.push(IrTy::I64);
    types.len() - 1
}

/// The addresses in a function that are known not to be on the heap: a local's or a global's, or a place
/// in one so many bytes from its start (BUG 716).
struct Known {
    /// Each such address, and the local and how far into it, where it is a local's.
    at: HashMap<VReg, Option<(SlotId, i64)>>,
    /// The locals whose address goes anywhere but to a load, a store or a copy.
    handed_on: HashSet<SlotId>,
}

impl Known {
    fn of(f: &IrFn) -> Known {
        let instrs = || f.blocks.iter().flat_map(|b| &b.instrs);
        let mut written: HashMap<VReg, usize> = HashMap::new();
        for d in instrs().filter_map(instr_def_any) {
            *written.entry(d).or_default() += 1;
        }
        let mut known = Known { at: HashMap::new(), handed_on: HashSet::new() };
        // An address may be made of one a later block has, so until there is no more.
        loop {
            let before = known.at.len();
            for i in instrs() {
                let (dst, at) = match i {
                    Instr::SlotAddr { dst, slot } => (*dst, Some((*slot, 0))),
                    Instr::GlobalAddr { dst, .. } | Instr::StringAddr { dst, .. } => (*dst, None),
                    Instr::AddImm { dst, src, imm } => match known.at.get(src) {
                        Some(Some((slot, off))) if (0..f.slots[*slot].size as i64).contains(&(off + imm)) => (*dst, Some((*slot, off + imm))),
                        _ => continue,
                    },
                    _ => continue,
                };
                if written[&dst] == 1 {
                    known.at.insert(dst, at);
                }
            }
            if known.at.len() == before {
                break;
            }
        }
        for i in instrs() {
            let used: RefCell<Vec<VReg>> = RefCell::default();
            match i {
                Instr::SlotAddr { dst, slot } if !known.at.contains_key(dst) => {
                    known.handed_on.insert(*slot);
                }
                Instr::Load { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } => {}
                Instr::AddImm { dst, .. } if known.at.contains_key(dst) => {}
                Instr::Store { val, .. } => used.borrow_mut().push(*val),
                _ => remap_uses(&mut i.clone(), &|v| {
                    used.borrow_mut().push(v);
                    v
                }),
            }
            known.handed_on.extend(used.into_inner().iter().filter_map(|v| known.at.get(v).copied().flatten()).map(|(slot, _)| slot));
        }
        known
    }

    /// `v` may be an address on the heap.
    fn heap(&self, v: VReg) -> bool {
        !self.at.contains_key(&v)
    }

    /// Another thread may come to the memory at `v`.
    fn shared(&self, v: VReg) -> bool {
        self.at.get(&v).copied().flatten().is_none_or(|(slot, _)| self.handed_on.contains(&slot))
    }
}

/// What a call of Windows' own does to the order of what threads do: which argument is the object, whether
/// the call releases it first, and whether it acquires it after.
#[derive(Clone, Copy)]
enum Handed {
    Object(usize, bool, bool),
    /// Waits for objects, so many as the one argument says, where the other says.
    Each(usize, usize),
    /// What goes in through a pipe, a socket, a port, a window's messages or a function Windows is given to
    /// call comes out of it later. Which of them it was is not asked: they are all one object.
    Through(bool, bool),
    /// Has the function this argument is called, now or later: it takes what was handed in, and hands on.
    Calls(usize),
}

/// The object all of `Handed::Through` is: no address of the program's.
const THROUGH: i64 = 1;

/// Windows' own synchronisation, by name (M339, BUG 761). A condition variable's sleep gives up a lock and
/// takes it back.
fn handed(name: &str) -> Vec<Handed> {
    use Handed::*;
    match name {
        "AcquireSRWLockExclusive" | "AcquireSRWLockShared" | "TryAcquireSRWLockExclusive" | "TryAcquireSRWLockShared" | "EnterCriticalSection" | "TryEnterCriticalSection" => vec![Object(0, false, true)],
        "ReleaseSRWLockExclusive" | "ReleaseSRWLockShared" | "LeaveCriticalSection" | "SetEvent" | "PulseEvent" | "SetWaitableTimer" | "SetWaitableTimerEx" | "ReleaseSemaphore" | "ReleaseMutex" | "WakeByAddressSingle" | "WakeByAddressAll" => vec![Object(0, true, false)],
        "EnterSynchronizationBarrier" => vec![Object(0, true, true)],
        // The function it is given does the work, and may have done it for another thread.
        "InitOnceExecuteOnce" => vec![Calls(1), Through(false, true)],
        "QueueUserAPC" | "QueueUserAPC2" => vec![Calls(0), Through(true, false)],
        "InitOnceBeginInitialize" => vec![Object(0, false, true)],
        "InitOnceComplete" => vec![Object(0, true, false)],
        "WaitForSingleObject" | "WaitForSingleObjectEx" | "WaitOnAddress" => vec![Object(0, false, true)],
        "SleepConditionVariableSRW" | "SleepConditionVariableCS" => vec![Object(1, true, true)],
        "SignalObjectAndWait" => vec![Object(0, true, false), Object(1, false, true)],
        "WaitForMultipleObjects" | "WaitForMultipleObjectsEx" | "MsgWaitForMultipleObjects" | "MsgWaitForMultipleObjectsEx" => vec![Each(0, 1)],
        "WriteFile" | "WriteFileEx" | "send" | "sendto" | "WSASend" | "WSASendTo" | "connect" | "shutdown" | "closesocket" | "CloseHandle" | "PostQueuedCompletionStatus" | "PostMessageA" | "PostMessageW"
        | "PostThreadMessageA" | "PostThreadMessageW" => vec![Through(true, false)],
        // Begun by one thread, its end may be another's to see.
        "ReadFile" | "ReadFileEx" | "WSARecv" | "WSARecvFrom" | "ReadDirectoryChangesW" | "ConnectNamedPipe" | "TransactNamedPipe" | "DeviceIoControl" | "AcceptEx" => vec![Through(true, true)],
        "recv" | "recvfrom" | "accept" | "WSAAccept" | "select" | "WSAPoll" | "GetQueuedCompletionStatus" | "GetQueuedCompletionStatusEx" | "GetOverlappedResult" | "GetOverlappedResultEx"
        | "WSAGetOverlappedResult" | "GetMessageA" | "GetMessageW" | "PeekMessageA" | "PeekMessageW" => vec![Through(false, true)],
        _ => Vec::new(),
    }
}

/// What some of Windows' calls read or fill, by name: which argument is where it is, which how many, how
/// many bytes each is, and whether it is filled (BUGS 778, 779). `memory` and `threads` take it for the
/// caller's own reading and writing, as AddressSanitizer and ThreadSanitizer do.
fn buffers(name: &str) -> &'static [(usize, usize, i64, bool)] {
    match name {
        "WriteFile" | "WriteFileEx" | "send" | "sendto" | "WriteConsoleA" => &[(1, 2, 1, false)],
        "ReadFile" | "ReadFileEx" | "recv" | "recvfrom" | "BCryptGenRandom" => &[(1, 2, 1, true)],
        "WriteConsoleW" => &[(1, 2, 2, false)],
        "ReadConsoleW" => &[(1, 2, 2, true)],
        "ProcessPrng" => &[(0, 1, 1, true)],
        "BCryptHashData" => &[(1, 2, 1, false)],
        "BCryptFinishHash" => &[(1, 2, 1, true)],
        "BCryptImportKeyPair" => &[(4, 5, 1, false)],
        "BCryptExportKey" => &[(3, 4, 1, true)],
        "BCryptSignHash" => &[(2, 3, 1, false), (4, 5, 1, true)],
        "BCryptVerifySignature" => &[(2, 3, 1, false), (4, 5, 1, false)],
        "BCryptDeriveKey" => &[(3, 4, 1, true)],
        "BCryptEncrypt" | "BCryptDecrypt" => &[(1, 2, 1, false), (6, 7, 1, true)],
        "MultiByteToWideChar" => &[(2, 3, 1, false), (4, 5, 2, true)],
        "WideCharToMultiByte" => &[(2, 3, 2, false), (4, 5, 1, true)],
        _ => &[],
    }
}

/// The pass for `memory`: rails' `mem` turned to its shadowed heap, and every access checked.
pub fn pass(ir: &mut IrProgram) {
    pass_with(ir, false)
}

/// The pass for `threads`: `memory`'s, and races too.
pub fn pass_threads(ir: &mut IrProgram) {
    pass_with(ir, true)
}

fn pass_with(ir: &mut IrProgram, threads: bool) {
    // What fences pass on goes by relaxed atomics: those are followed where the program has a fence.
    let is_fence = |i: &Instr| matches!(i, Instr::Intrinsic { op: Intrinsic::Fence { .. }, .. });
    let fences = threads && ir.functions.iter().any(|f| f.blocks.iter().any(|b| b.instrs.iter().any(is_fence)));
    let find_in = |module: &str, of: &str| ir.functions.iter().find(|f| is_stds(&ir.module_files, &f.name, module, of)).map(|f| (f.id, f.name.clone()));
    let find = |of: &str| find_in("mem", of);
    // Where the program's `main` returns, rails' heap says what was never freed (BUG 356).
    let leaks = find("rails_leaks").map(|(id, _)| id);
    let entry = ir.entry_fn;
    let (Some((read, name)), Some((write, _)), Some((copy, _)), Some((zero, _)), Some((foreign, _))) =
        (find("rails_check_read"), find("rails_check_write"), find("rails_check_copy"), find("rails_check_zero"), find("rails_check_foreign"))
    else {
        return;
    };
    let Some(flag) = ir.globals.iter_mut().find(|g| is_stds(&ir.module_files, &g.name, "mem", "rails_compiled")) else { return };
    if let Some(b) = flag.init_bytes.first_mut() {
        *b = 1;
    }
    // Races: the checks, and `sync`'s module, whose own code is not checked for them. A program
    // that does not load `std.sync` has no such module, and is checked all the same (BUG 358):
    // the pass once left here, before any function had been given even its memory checks.
    let race = match (threads, find("rails_check_race"), find("rails_race_release"), find("rails_race_acquire")) {
        (true, Some((check, _)), Some((release, _)), Some((acquire, _))) => {
            let sync = find_in("sync", "rails_taken").map(|(_, taken)| taken.trim_end_matches("rails_taken").to_string());
            if let Some(b) = ir.globals.iter_mut().find(|g| is_stds(&ir.module_files, &g.name, "mem", "rails_race")).and_then(|g| g.init_bytes.first_mut()) {
                *b = 1;
            }
            Some((check, release, acquire, sync))
        }
        // Without rails' race checks the memory checks still go in.
        _ => None,
    };
    let each = find("rails_race_acquire_each").map(|(id, _)| id);
    let called = find("rails_check_called").map(|(id, _)| id);
    let given = find("rails_check_buffer").map(|(id, _)| id).zip(find("rails_check_handed").map(|(id, _)| id));
    // Each foreign function's buffers; none for one that does not look at what it is given.
    let filled: Vec<Option<&[_]>> = ir.externs.iter().map(|e| (!e.name.starts_with("WakeByAddress")).then(|| buffers(&e.name))).collect();
    let fenced = match (find("rails_race_passes"), find("rails_race_seen"), find("rails_race_fence_in"), find("rails_race_fence_out")) {
        (Some((passes, _)), Some((seen, _)), Some((fence_in, _)), Some((fence_out, _))) if fences => Some((passes, seen, fence_in, fence_out)),
        _ => None,
    };
    // Rails' own heap and checks are not checked: they are what checks. `std.mem`'s copies and
    // zeroing are checked where they are called, as one copy or zeroing, as AddressSanitizer checks
    // `memcpy`: inside, `copy_bytes` moves eight bytes at a time, and a buffer partly written may be
    // copied whole.
    let module = name.trim_end_matches("rails_check_read").to_string();
    let named = |n: &str| ir.functions.iter().find(|f| f.name == format!("{module}{n}")).map(|f| f.id);
    let (copy_fns, zero_fns): (Vec<usize>, Vec<usize>) = (named("copy_bytes").into_iter().chain(named("move_bytes")).collect(), named("zero_bytes").into_iter().collect());
    // Windows' and C's own: (dst, src, n) copies; (dst, n) and (dst, n, byte) zeroing and filling;
    // C's `memset` is (dst, byte, n).
    let externs: Vec<(usize, &'static str)> = ir
        .externs
        .iter()
        .filter_map(|e| match e.name.as_str() {
            "RtlMoveMemory" | "RtlCopyMemory" | "memcpy" | "memmove" => Some((e.id, "copy")),
            "RtlZeroMemory" | "RtlFillMemory" => Some((e.id, "zero")),
            "memset" => Some((e.id, "set")),
            _ => None,
        })
        .collect();
    let syncs: Vec<(usize, Handed)> = ir.externs.iter().flat_map(|e| handed(&e.name).into_iter().map(|h| (e.id, h))).collect();
    let mut called_back: Vec<usize> = Vec::new();
    for f in &ir.functions {
        let all = || f.blocks.iter().flat_map(|b| &b.instrs);
        for i in all() {
            let Instr::CallExtern { extern_id, args, .. } = i else { continue };
            for (_, handed) in syncs.iter().filter(|(id, _)| id == extern_id) {
                if let Handed::Calls(at) = handed
                    && let Some(given) = args.get(*at)
                {
                    called_back.extend(all().filter_map(|i| if let Instr::FnAddr { dst, fn_id } = i { (*dst == given.0).then_some(*fn_id) } else { None }));
                }
            }
        }
    }
    for f in &mut ir.functions {
        if f.name.starts_with(&module) && (f.name.contains("rails_") || copy_fns.contains(&f.id) || zero_fns.contains(&f.id)) {
            continue;
        }
        let races = race.as_ref().filter(|(.., sync)| !sync.as_ref().is_some_and(|s| f.name.starts_with(s.as_str())));
        let known = Known::of(f);
        for b in &mut f.blocks {
            let mut out = Vec::with_capacity(b.instrs.len() * 2);
            for ins in std::mem::take(&mut b.instrs) {
                let types = &mut f.vreg_types;
                let call = |fn_id, args: Vec<usize>| Instr::Call { dst: None, fn_id, args: args.into_iter().map(|r| (r, IrTy::I64)).collect(), ret_ty: None };
                // What foreign code may have written, after it returns: any block it was handed.
                let mut after: Vec<Instr> = Vec::new();
                // A race check of `n` bytes at `addr`: 1 of a write, and 2 more of an atomic access.
                let race_check_how = |out: &mut Vec<Instr>, types: &mut Vec<IrTy>, addr: usize, n: usize, how: i64| {
                    if let Some((check, ..)) = races.filter(|_| known.shared(addr)) {
                        let w = new_reg(types);
                        out.push(Instr::ConstInt { dst: w, val: how });
                        out.push(Instr::Call { dst: None, fn_id: *check, args: vec![(addr, IrTy::I64), (n, IrTy::I64), (w, IrTy::I64)], ret_ty: None });
                    }
                };
                let race_check = |out: &mut Vec<Instr>, types: &mut Vec<IrTy>, addr: usize, n: usize, writes: bool| race_check_how(out, types, addr, n, writes as i64);
                // An atomic's own bytes: how many, and whether it reads and writes them. A swap that
                // may fail is known to write only after it, and is taken for a read.
                let atomic = match &ins {
                    Instr::Intrinsic { op, args, .. } if !args.is_empty() => match op {
                        Intrinsic::AtomicLoad { bytes, .. } | Intrinsic::AtomicCas { bytes, .. } => Some((args[0], *bytes, true, false)),
                        Intrinsic::AtomicStore { bytes, .. } => Some((args[0], *bytes, false, true)),
                        Intrinsic::AtomicXchg { bytes, .. } | Intrinsic::AtomicFetch { bytes, .. } => Some((args[0], *bytes, true, true)),
                        _ => None,
                    },
                    _ => None,
                };
                let atomic = atomic.map(|(addr, bytes, reads, writes)| {
                    let n = new_reg(types);
                    out.push(Instr::ConstInt { dst: n, val: bytes as i64 });
                    if reads {
                        out.push(call(read, vec![addr, n]));
                    }
                    if writes {
                        out.push(call(write, vec![addr, n]));
                    }
                    (addr, n, writes)
                });
                match &ins {
                    Instr::Load { addr, size, .. } => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: mem_size_bytes(*size) });
                        if known.heap(*addr) {
                            out.push(call(read, vec![*addr, n]));
                        }
                        race_check(&mut out, types, *addr, n, false);
                    }
                    Instr::Store { addr, size, .. } => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: mem_size_bytes(*size) });
                        if known.heap(*addr) {
                            out.push(call(write, vec![*addr, n]));
                        }
                        race_check(&mut out, types, *addr, n, true);
                    }
                    Instr::MemCopy { dst, src, size, .. } if *size > 0 => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: *size as i64 });
                        // A side that is not on the heap is given as 0, so that its address stays where it is.
                        if known.heap(*dst) || known.heap(*src) {
                            let mut side = |v: VReg| {
                                if known.heap(v) {
                                    return v;
                                }
                                let none = new_reg(types);
                                out.push(Instr::ConstInt { dst: none, val: 0 });
                                none
                            };
                            let (to, from) = (side(*dst), side(*src));
                            out.push(call(copy, vec![to, from, n]));
                        }
                        race_check(&mut out, types, *src, n, false);
                        race_check(&mut out, types, *dst, n, true);
                    }
                    Instr::MemZero { dst, size } if *size > 0 => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: *size as i64 });
                        if known.heap(*dst) {
                            out.push(call(zero, vec![*dst, n]));
                        }
                        race_check(&mut out, types, *dst, n, true);
                    }
                    Instr::Call { fn_id, args, .. } if copy_fns.contains(fn_id) && args.len() == 3 => {
                        out.push(call(copy, vec![args[0].0, args[1].0, args[2].0]));
                        race_check(&mut out, types, args[1].0, args[2].0, false);
                        race_check(&mut out, types, args[0].0, args[2].0, true);
                    }
                    Instr::Call { fn_id, args, .. } if zero_fns.contains(fn_id) && args.len() == 2 => {
                        out.push(call(zero, vec![args[0].0, args[1].0]));
                        race_check(&mut out, types, args[0].0, args[1].0, true);
                    }
                    Instr::Intrinsic { op: Intrinsic::Fence { order }, .. } if races.is_some() && fenced.is_some() => {
                        let (_, _, fence_in, fence_out) = fenced.unwrap();
                        // Taking in first, what it passes on is all it knows after it.
                        if order.acquires() {
                            out.push(call(fence_in, Vec::new()));
                        }
                        if order.releases() {
                            out.push(call(fence_out, Vec::new()));
                        }
                    }
                    // An atomic synchronises as its order asks: a release before it, an acquire
                    // after it. It is checked for races before both, as if it happened there and
                    // then, so what its address was given is taken in first as well: another
                    // thread's access after it would be taken for one beside it.
                    Instr::Intrinsic { op, args, .. } if races.is_some() && !args.is_empty() => {
                        let (_, release, acquire, _) = races.unwrap();
                        let (releases, acquires) = match op {
                            Intrinsic::AtomicLoad { order, .. } => (false, order.acquires()),
                            Intrinsic::AtomicStore { order, .. } => (order.releases(), false),
                            Intrinsic::AtomicXchg { order, .. } | Intrinsic::AtomicCas { order, .. } | Intrinsic::AtomicFetch { order, .. } => (order.releases(), order.acquires()),
                            _ => (false, false),
                        };
                        if let Some((addr, n, writes)) = atomic {
                            if acquires {
                                out.push(call(*acquire, vec![addr]));
                            }
                            race_check_how(&mut out, types, addr, n, 2 | writes as i64);
                        }
                        if let Some((passes, seen, ..)) = fenced {
                            let rmw = matches!(op, Intrinsic::AtomicXchg { .. } | Intrinsic::AtomicCas { .. } | Intrinsic::AtomicFetch { .. });
                            if !releases && (rmw || matches!(op, Intrinsic::AtomicStore { .. })) {
                                out.push(call(passes, vec![args[0]]));
                            }
                            if !acquires && (rmw || matches!(op, Intrinsic::AtomicLoad { .. })) {
                                after.push(call(seen, vec![args[0]]));
                            }
                        }
                        if releases {
                            out.push(call(*release, vec![args[0]]));
                        }
                        if acquires {
                            after.push(call(*acquire, vec![args[0]]));
                        }
                    }
                    Instr::CallExtern { extern_id, args, .. } => {
                        match externs.iter().find(|(id, _)| id == extern_id).map(|(_, k)| *k) {
                            Some("copy") if args.len() == 3 => {
                                out.push(call(copy, vec![args[0].0, args[1].0, args[2].0]));
                                race_check(&mut out, types, args[1].0, args[2].0, false);
                                race_check(&mut out, types, args[0].0, args[2].0, true);
                            }
                            Some("zero") if args.len() >= 2 => {
                                out.push(call(zero, vec![args[0].0, args[1].0]));
                                race_check(&mut out, types, args[0].0, args[1].0, true);
                            }
                            Some("set") if args.len() == 3 => {
                                out.push(call(zero, vec![args[0].0, args[2].0]));
                                race_check(&mut out, types, args[0].0, args[2].0, true);
                            }
                            _ => {
                                if let (Some((buffer, handed)), Some(filled)) = (given, filled[*extern_id]) {
                                    for (i, (a, _)) in args.iter().enumerate().filter(|(_, (_, ty))| *ty == IrTy::I64) {
                                        match filled.iter().find(|b| b.0 == i).and_then(|b| Some((b, args.get(b.1)?.0))) {
                                            Some((&(_, _, bytes, fills), count)) => {
                                                let how = new_reg(types);
                                                out.push(Instr::ConstInt { dst: how, val: bytes << 1 | fills as i64 });
                                                out.push(call(buffer, vec![*a, count, how]));
                                            }
                                            None => out.push(call(handed, vec![*a])),
                                        }
                                    }
                                }
                                after.extend(args.iter().filter(|(_, ty)| *ty == IrTy::I64).map(|(a, _)| call(foreign, vec![*a])));
                            }
                        }
                        if let Some((_, release, acquire, _)) = races {
                            for (_, handed) in syncs.iter().filter(|(id, _)| id == extern_id) {
                                let (object, releases, acquires) = match *handed {
                                    Handed::Object(at, releases, acquires) => (args.get(at).map(|a| a.0), releases, acquires),
                                    Handed::Through(releases, acquires) => {
                                        let through = new_reg(types);
                                        out.push(Instr::ConstInt { dst: through, val: THROUGH });
                                        (Some(through), releases, acquires)
                                    }
                                    Handed::Calls(_) => continue,
                                    Handed::Each(count, first) => {
                                        if let (Some(each), Some((n, _)), Some((p, _))) = (each, args.get(count), args.get(first)) {
                                            after.push(call(each, vec![*n, *p]));
                                        }
                                        continue;
                                    }
                                };
                                let Some(object) = object else { continue };
                                if releases {
                                    out.push(call(*release, vec![object]));
                                }
                                if acquires {
                                    after.push(call(*acquire, vec![object]));
                                }
                            }
                        }
                    }
                    // It may lead to foreign code: a loaded function, a COM object's (BUG 762).
                    Instr::CallIndirect { callee, args, .. } => {
                        if let Some(called) = called {
                            after.extend(args.iter().filter(|(a, ty)| *ty == IrTy::I64 && known.heap(*a)).map(|(a, _)| call(called, vec![*callee, *a])));
                        }
                    }
                    _ => {}
                }
                out.push(ins);
                out.extend(after);
            }
            b.instrs = out;
        }
        // Windows calls it for the thread that gave it, or in place of another that waits for it to end.
        if let Some((_, release, acquire, _)) = races.filter(|_| called_back.contains(&f.id)) {
            let through = new_reg(&mut f.vreg_types);
            let tell = |fn_id| [Instr::ConstInt { dst: through, val: THROUGH }, Instr::Call { dst: None, fn_id, args: vec![(through, IrTy::I64)], ret_ty: None }];
            f.blocks[0].instrs.splice(0..0, tell(*acquire));
            for b in f.blocks.iter_mut().filter(|b| matches!(b.term, strata::ir::Terminator::Ret(_))) {
                b.instrs.extend(tell(*release));
            }
        }
    }
    if let (Some(leaks), Some(entry)) = (leaks, entry)
        && let Some(f) = ir.functions.iter_mut().find(|f| f.id == entry)
    {
        for b in &mut f.blocks {
            if matches!(b.term, strata::ir::Terminator::Ret(_)) {
                b.instrs.push(Instr::Call { dst: None, fn_id: leaks, args: Vec::new(), ret_ty: None });
            }
        }
    }
}
