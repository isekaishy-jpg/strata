//! How much of the thread's stack the compiler has used.
//!
//! The parser and the checker walk the source by calling themselves, once per level of
//! nesting, so source nested deeply enough would run them off the end of the stack. They
//! ask here before going a level deeper and report an error instead. The measure is the
//! stack itself, not a count of levels, because how much one level costs differs between
//! a release and a debug build of the compiler by a factor of twenty.

use std::cell::Cell;

/// The stack a compilation is given. Only the part that is touched is ever backed by
/// memory, so a large figure costs nothing for ordinary source.
pub const COMMAND_STACK_BYTES: usize = 512 * 1024 * 1024;

/// Run `work` with a compilation's worth of stack: here if this thread already has it,
/// otherwise on a thread made for the purpose. A program's first thread has 1 MB on
/// Windows and a test's has 2 MB, which holds a few hundred levels of nesting in a
/// release build of the compiler and about ten in a debug build.
pub fn with_room<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    let (low, high) = thread_limits();
    if low == 0 || high - low >= COMMAND_STACK_BYTES / 2 {
        return work();
    }
    // Held where either thread can take it, so it can still be run here if no thread
    // can be had.
    let work = std::sync::Mutex::new(Some(work));
    let take = || work.lock().unwrap_or_else(|e| e.into_inner()).take();
    std::thread::scope(|scope| {
        let spawned = std::thread::Builder::new()
            .name("strata".to_string())
            .stack_size(COMMAND_STACK_BYTES)
            .spawn_scoped(scope, || take().map(|w| w()));
        match spawned {
            Ok(handle) => match handle.join() {
                Ok(Some(result)) => result,
                Ok(None) => unreachable!("the work is taken once"),
                // The panic has been reported on the thread it happened on; carry it on.
                Err(panic) => std::panic::resume_unwind(panic),
            },
            Err(_) => take().map(|w| w()).expect("the work was not started"),
        }
    })
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
}

/// The lowest and highest address of this thread's stack, or zeros where that is unknown.
fn limits() -> (usize, usize) {
    #[cfg(windows)]
    {
        let (mut low, mut high) = (0usize, 0usize);
        // SAFETY: both pointers are to live locals, which is all the call asks for.
        unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
        (low, high)
    }
    #[cfg(not(windows))]
    {
        (0, 0)
    }
}

thread_local! {
    static LIMITS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

/// This thread's stack limits, looked up once.
fn thread_limits() -> (usize, usize) {
    LIMITS.with(|l| match l.get() {
        Some(v) => v,
        None => {
            let v = limits();
            l.set(Some(v));
            v
        }
    })
}

/// How many links a chain built in a loop (`a + b + c + ...`, `x.f.f.f...`) may have. The
/// parser does not recurse to build one, but the tree it makes is as deep as the chain is
/// long, and everything that later walks or frees that tree does recurse. The allowance
/// is the stack divided by more than freeing one level costs in a debug build.
pub fn max_chain() -> usize {
    let (low, high) = thread_limits();
    if low == 0 || high <= low {
        return usize::MAX;
    }
    (high - low) / 8192
}

/// True once more than a quarter of the stack is in use. The passes that ask stop there,
/// which leaves the passes after them, walking the same source with frames of their own
/// size, three times as much again.
pub fn nesting_too_deep() -> bool {
    let marker = 0u8;
    let here = &marker as *const u8 as usize;
    let (low, high) = thread_limits();
    if low == 0 || high <= low {
        return false;
    }
    high.saturating_sub(here) > (high - low) / 4
}

/// What to tell the user when `nesting_too_deep` says so.
pub const TOO_DEEP: &str =
    "this is nested too deeply for the compiler; split it into smaller expressions or functions";
