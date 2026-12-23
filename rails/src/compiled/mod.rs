//! The compiled engine (REFERENCE.md §12, "Speed: two engines"; M334): `memory`'s checks compiled into the
//! program, as AddressSanitizer's are. The program is built as `native` builds it, on rails' own
//! `std`, with a pass through the compiler's extra pass (M322) that turns rails' `mem` to its
//! shadowed heap (`rails_compiled`) and calls a check before each load, store, copy and zeroing of
//! the program's own code. A byte of the heap is live or not, written or not, freed or not, and an
//! access outside a live block, after a free, or reading a byte never written stops the program at
//! it, with its stack; rails reads the stop into the same report as the exact engine's.
//!
//! It is less exact than the exact engine: a pointer that strays into another live block is not
//! noticed, the stack and globals are not checked, nor atomics. Leaks are counted when the
//! program's `main` returns, each block still live by its size; where each was made is the
//! exact engine's to say, and the replay of such a run asks for it.
//!
//! With `threads` (M339) the pass also turns on rails' race checks (`rails_race`): each access of
//! the heap and of the program's writable data is checked against the last write and two reads of its
//! 8 bytes by other threads, as ThreadSanitizer checks, and each atomic releases into or acquires
//! from its address as its order asks; `std.sync`'s locks, events, threads started and joined do
//! the same in rails' own `sync`. Its own code is not checked for races: it reads a lock's owner
//! to say who holds it.

use strata::builtins::Intrinsic;
use strata::ir::{Instr, IrProgram, IrTy};
use strata::opt::mem_size_bytes;

// A new register of the function whose registers' types are `types`.
fn new_reg(types: &mut Vec<IrTy>) -> usize {
    types.push(IrTy::I64);
    types.len() - 1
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
    let find = |suffix: &str| ir.functions.iter().find(|f| f.name.ends_with(suffix)).map(|f| (f.id, f.name.clone()));
    // Where the program's `main` returns, rails' heap says what was never freed (BUG 356).
    let leaks = find("_rails_leaks").map(|(id, _)| id);
    let entry = ir.entry_fn;
    let (Some((read, name)), Some((write, _)), Some((copy, _)), Some((zero, _)), Some((foreign, _))) =
        (find("_rails_check_read"), find("_rails_check_write"), find("_rails_check_copy"), find("_rails_check_zero"), find("_rails_check_foreign"))
    else {
        return;
    };
    let Some(flag) = ir.globals.iter_mut().find(|g| g.name.ends_with("_rails_compiled")) else { return };
    if let Some(b) = flag.init_bytes.first_mut() {
        *b = 1;
    }
    // Races: the checks, and `sync`'s module, whose own code is not checked for them. A program
    // that does not load `std.sync` has no such module, and is checked all the same (BUG 358):
    // the pass once left here, before any function had been given even its memory checks.
    let race = match (threads, find("_rails_check_race"), find("_rails_race_release"), find("_rails_race_acquire")) {
        (true, Some((check, _)), Some((release, _)), Some((acquire, _))) => {
            let sync = find("_rails_taken").map(|(_, taken)| taken.trim_end_matches("rails_taken").to_string());
            if let Some(b) = ir.globals.iter_mut().find(|g| g.name.ends_with("_rails_race")).and_then(|g| g.init_bytes.first_mut()) {
                *b = 1;
            }
            Some((check, release, acquire, sync))
        }
        // Without rails' race checks the memory checks still go in.
        _ => None,
    };
    let fenced = match (find("_rails_race_passes"), find("_rails_race_seen"), find("_rails_race_fence_in"), find("_rails_race_fence_out")) {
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
    // Windows' own synchronisation, as the exact engine's shims know it (M339): for each call, which
    // argument is the object, whether the call releases it first, whether it acquires it after,
    // and, for a condition variable's sleep, which argument is the lock it gives up and takes back.
    let syncs: Vec<(usize, usize, bool, bool)> = ir
        .externs
        .iter()
        .filter_map(|e| match e.name.as_str() {
            "AcquireSRWLockExclusive" | "AcquireSRWLockShared" | "TryAcquireSRWLockExclusive" | "TryAcquireSRWLockShared" | "EnterCriticalSection" | "TryEnterCriticalSection" => Some((e.id, 0, false, true)),
            "ReleaseSRWLockExclusive" | "ReleaseSRWLockShared" | "LeaveCriticalSection" | "SetEvent" | "ReleaseSemaphore" | "ReleaseMutex" | "WakeByAddressSingle" | "WakeByAddressAll" => Some((e.id, 0, true, false)),
            "InitOnceBeginInitialize" => Some((e.id, 0, false, true)),
            "InitOnceComplete" => Some((e.id, 0, true, false)),
            "WaitForSingleObject" | "WaitForSingleObjectEx" | "WaitOnAddress" => Some((e.id, 0, false, true)),
            "SleepConditionVariableSRW" | "SleepConditionVariableCS" => Some((e.id, 1, true, true)),
            _ => None,
        })
        .collect();
    for f in &mut ir.functions {
        if f.name.starts_with(&module) && (f.name.contains("rails_") || copy_fns.contains(&f.id) || zero_fns.contains(&f.id)) {
            continue;
        }
        let races = race.as_ref().filter(|(.., sync)| !sync.as_ref().is_some_and(|s| f.name.starts_with(s.as_str())));
        for b in &mut f.blocks {
            let mut out = Vec::with_capacity(b.instrs.len() * 2);
            for ins in std::mem::take(&mut b.instrs) {
                let types = &mut f.vreg_types;
                let call = |fn_id, args: Vec<usize>| Instr::Call { dst: None, fn_id, args: args.into_iter().map(|r| (r, IrTy::I64)).collect(), ret_ty: None };
                // What foreign code may have written, after it returns: any block it was handed.
                let mut after: Vec<Instr> = Vec::new();
                // A race check of `n` bytes at `addr`, writing or not.
                let race_check = |out: &mut Vec<Instr>, types: &mut Vec<IrTy>, addr: usize, n: usize, writes: bool| {
                    if let Some((check, ..)) = races {
                        let w = new_reg(types);
                        out.push(Instr::ConstInt { dst: w, val: writes as i64 });
                        out.push(Instr::Call { dst: None, fn_id: *check, args: vec![(addr, IrTy::I64), (n, IrTy::I64), (w, IrTy::I64)], ret_ty: None });
                    }
                };
                match &ins {
                    Instr::Load { addr, size, .. } => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: mem_size_bytes(*size) });
                        out.push(call(read, vec![*addr, n]));
                        race_check(&mut out, types, *addr, n, false);
                    }
                    Instr::Store { addr, size, .. } => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: mem_size_bytes(*size) });
                        out.push(call(write, vec![*addr, n]));
                        race_check(&mut out, types, *addr, n, true);
                    }
                    Instr::MemCopy { dst, src, size, .. } if *size > 0 => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: *size as i64 });
                        out.push(call(copy, vec![*dst, *src, n]));
                        race_check(&mut out, types, *src, n, false);
                        race_check(&mut out, types, *dst, n, true);
                    }
                    Instr::MemZero { dst, size } if *size > 0 => {
                        let n = new_reg(types);
                        out.push(Instr::ConstInt { dst: n, val: *size as i64 });
                        out.push(call(zero, vec![*dst, n]));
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
                    // after it.
                    Instr::Intrinsic { op, args, .. } if races.is_some() && !args.is_empty() => {
                        let (_, release, acquire, _) = races.unwrap();
                        let (releases, acquires) = match op {
                            Intrinsic::AtomicLoad { order, .. } => (false, order.acquires()),
                            Intrinsic::AtomicStore { order, .. } => (order.releases(), false),
                            Intrinsic::AtomicXchg { order, .. } | Intrinsic::AtomicCas { order, .. } | Intrinsic::AtomicFetch { order, .. } => (order.releases(), order.acquires()),
                            _ => (false, false),
                        };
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
                    Instr::CallExtern { extern_id, args, .. } => match externs.iter().find(|(id, _)| id == extern_id).map(|(_, k)| *k) {
                        Some("copy") if args.len() == 3 => out.push(call(copy, vec![args[0].0, args[1].0, args[2].0])),
                        Some("zero") if args.len() >= 2 => out.push(call(zero, vec![args[0].0, args[1].0])),
                        Some("set") if args.len() == 3 => out.push(call(zero, vec![args[0].0, args[2].0])),
                        _ => {
                            for (a, ty) in args {
                                if *ty == IrTy::I64 {
                                    after.push(call(foreign, vec![*a]));
                                }
                            }
                            if let (Some((_, release, acquire, _)), Some(&(_, at, releases, acquires))) = (races, syncs.iter().find(|(id, ..)| id == extern_id))
                                && let Some((object, _)) = args.get(at)
                            {
                                if releases {
                                    out.push(call(*release, vec![*object]));
                                }
                                if acquires {
                                    after.push(call(*acquire, vec![*object]));
                                }
                            }
                        }
                    },
                    _ => {}
                }
                out.push(ins);
                out.extend(after);
            }
            b.instrs = out;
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
