//! Work whose parts do not depend on each other, shared among the processors.
//!
//! The processors are the whole process's: `strata test`, the language server and rails build several
//! programs at once, and each build shares its work only among those no other build is using.

use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// How much work makes a thread worth starting, in instructions: starting one takes about as long
/// as optimizing a few hundred.
const WORTH_A_THREAD: usize = 2000;

/// The processors nothing is using. Below 0 where more builds run than there are processors.
fn free() -> &'static AtomicIsize {
    static FREE: OnceLock<AtomicIsize> = OnceLock::new();
    FREE.get_or_init(|| AtomicIsize::new(std::thread::available_parallelism().map_or(1, |n| n.get()) as isize))
}

/// Processors taken, given back when this goes, a panic included.
pub struct Taken(isize);

impl Drop for Taken {
    fn drop(&mut self) {
        free().fetch_add(self.0, Ordering::Relaxed);
    }
}

/// The processor a build runs on, for as long as it runs.
pub fn one_build() -> Taken {
    free().fetch_sub(1, Ordering::Relaxed);
    Taken(1)
}

/// Up to `most` more, as many as are free.
fn take(most: usize) -> Taken {
    let mut got = 0;
    let _ = free().fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        got = n.clamp(0, isize::try_from(most).unwrap_or(isize::MAX));
        (got > 0).then_some(n - got)
    });
    Taken(got)
}

/// `work` done on each of `items`, whose weights are `weight`'s: the answers in the items' order. It
/// is the same whatever the number of threads. A panic in one goes on from here.
pub fn each<T: Send, R: Send>(items: Vec<T>, weight: impl Fn(&T) -> usize, work: impl Fn(T) -> R + Sync) -> Vec<R> {
    let weights: Vec<usize> = items.iter().map(weight).collect();
    let worth = (weights.iter().sum::<usize>() / WORTH_A_THREAD).min(items.len());
    let helpers = take(worth.saturating_sub(1));
    if helpers.0 == 0 {
        return items.into_iter().map(work).collect();
    }
    // The heaviest first, so that none is left to be begun last.
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(weights[i]));
    let items: Vec<Mutex<Option<T>>> = items.into_iter().map(|t| Mutex::new(Some(t))).collect();
    let next = AtomicUsize::new(0);
    let run = || {
        let mut done = Vec::new();
        while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
            let item = items[i].lock().expect("held only to take from").take().expect("each is taken once");
            done.push((i, work(item)));
        }
        done
    };
    let mut answers: Vec<Option<R>> = items.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        // Where a thread cannot be had, the others do its share.
        let threads: Vec<_> = (0..helpers.0)
            .filter_map(|_| std::thread::Builder::new().name("strata".to_string()).stack_size(crate::stack::COMMAND_STACK_BYTES).spawn_scoped(scope, run).ok())
            .collect();
        let mut done = run();
        for t in threads {
            match t.join() {
                Ok(more) => done.extend(more),
                // It has been reported on the thread it happened on.
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        for (i, r) in done {
            answers[i] = Some(r);
        }
    });
    answers.into_iter().map(|r| r.expect("each is done")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_come_in_order() {
        for n in [0, 1, 2, 7, 500] {
            let got = each((0..n).collect(), |_| WORTH_A_THREAD, |i: usize| i * 3);
            assert_eq!(got, (0..n).map(|i| i * 3).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_program_is_the_same_on_one_processor_and_on_all() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/physics_bench.str");
        let built = || {
            let request = crate::driver::BuildRequest::new(&source, crate::driver::Product::Program);
            crate::driver::build(&request).unwrap_or_else(|d| panic!("{d}")).bytes().expect("a program").to_vec()
        };
        let shared = built();
        let _held = take(usize::MAX);
        assert!(built() == shared);
    }

    #[test]
    fn a_panic_in_one_goes_on_and_keeps_no_processor() {
        let stopped = std::panic::catch_unwind(|| each((0..64).collect(), |_| WORTH_A_THREAD, |i: usize| assert!(i != 40, "the {i}th")));
        let message = stopped.expect_err("one of them panics");
        assert_eq!(message.downcast_ref::<String>().map(String::as_str), Some("the 40th"));
        // Another test may hold some for a while.
        let all = std::thread::available_parallelism().map_or(1, |n| n.get()) as isize;
        let given_back = (0..500).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            free().load(Ordering::Relaxed) == all
        });
        assert!(given_back);
    }
}
