//! `threads` (REFERENCE.md §12) on the exact engine: which accesses are ordered, the order locks are
//! taken in, and which thread runs next.
//!
//! **Races.** Each thread has a vector clock, saying how much of every thread's work it has seen;
//! a lock, an event, a semaphore, a thread's end and an atomic location carry the clock of whoever
//! last released them, and taking one joins that clock into the taker's (happens-before, as
//! ThreadSanitizer and Go's race detector). Each byte remembers the accesses made to it, but for
//! those a later one stands for; an access that an earlier one by another thread is not ordered
//! before is a race, if either writes and unless both are atomic. Nothing is tracked until a second thread starts: before that,
//! everything the first did is ordered before anything the second does.
//!
//! **Lock order.** Taking a lock while holding others adds an edge from each held to the taken; an
//! edge that closes a cycle means two threads could each hold a lock the other waits for, a
//! deadlock waiting to happen even when this run did not meet it (Helgrind).
//!
//! **Orders.** A scheduler rails controls picks the thread that runs after each synchronising step
//! (a lock taken or given back, an event, a semaphore, a thread started, an atomic): in turn; by
//! PCT, each thread a random priority and a few random points where the running one drops to the
//! lowest, every choice from a seed (shuttle; Miri's many seeds); or every order, depth first.

use std::collections::{HashMap, HashSet};

/// A vector clock: how much of each thread's work its owner has seen, by thread number.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Clock(Vec<u32>);

impl Clock {
    pub fn get(&self, t: usize) -> u32 {
        self.0.get(t).copied().unwrap_or(0)
    }

    fn set(&mut self, t: usize, v: u32) {
        if self.0.len() <= t {
            self.0.resize(t + 1, 0);
        }
        self.0[t] = v;
    }

    fn join(&mut self, other: &Clock) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a = (*a).max(*b);
        }
    }
}

/// Where an access was made: the code (function) number, the file number and the line.
pub type At = (usize, u32, u32);

/// One access to a byte: by which thread, at which point of its clock, whether it wrote and was
/// atomic, and where.
#[derive(Clone, Copy, Debug)]
pub struct Access {
    pub thread: usize,
    pub clock: u32,
    pub write: bool,
    pub atomic: bool,
    pub at: At,
}

impl Access {
    /// Whatever races with `other` races with this one too, if it comes after it: a write stands for a
    /// read, and a plain access for an atomic one, but neither the other way round (BUG 718).
    fn stands_for(&self, other: &Access) -> bool {
        self.write >= other.write && self.atomic <= other.atomic
    }
}

/// What a clock other than a thread's belongs to.
#[derive(Hash, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Sync {
    /// A slim reader/writer lock, by its address.
    Lock(u64),
    /// What those who held one to read did, which only one who takes it to write sees.
    Readers(u64),
    /// An event or a semaphore, by its handle.
    Handle(u64),
    /// An atomic location, by its address.
    Atomic(u64),
    /// A thread's end, by its number.
    End(usize),
}

/// Two accesses to one byte with nothing ordering them.
#[derive(Debug, Clone, Copy)]
pub struct Race {
    pub addr: u64,
    /// The access being made writes.
    pub write: bool,
    /// The earlier one, by another thread.
    pub other: Access,
}

/// A lock held or taken: its address, and whether only to read.
pub type Hold = (u64, bool);

/// One lock taken while another is held, with the thread and place that first did so.
struct Edge {
    /// Whether the other is held only to read.
    reads: bool,
    taken: Hold,
    by: (usize, At),
}

/// A lock taken while another is held, closing a cycle in the order locks are taken.
#[derive(Debug, Clone)]
pub struct Cycle {
    pub taken: u64,
    pub held: u64,
    /// Where the order the other way round was set up: by which thread and where; and how many
    /// locks lie between when it was not directly.
    pub other: (usize, At),
    pub through: usize,
}

/// How the next thread is chosen.
#[derive(Debug, Clone)]
pub enum Order {
    /// In turn, each until it waits or has run its slice: what `memory` does.
    Turns,
    /// PCT with this seed: a priority for each thread, and points where the running one drops.
    Seed(u64),
    /// Every order, depth first: the choices to make first, then the first of each.
    Every(Vec<usize>),
}

/// The scheduler's state for one run.
pub struct Scheduler {
    pub order: Order,
    rng: u64,
    priority: Vec<u64>,
    /// The synchronising steps at which the running thread drops to the lowest priority.
    changes: HashSet<u64>,
    next_low: u64,
    /// Synchronising steps taken so far.
    pub steps: u64,
    /// The choices made where there was more than one: which, and out of how many.
    pub made: Vec<(usize, usize)>,
    /// The thread a choice to switch named, for the pick that follows it: one choice, not two.
    next: Option<usize>,
}

/// How many points a seeded run drops its running thread at: PCT finds a bug that needs `d`
/// preemptions with `d - 1` of them, and most need one or two.
const CHANGES: usize = 2;

fn splitmix(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl Scheduler {
    /// A scheduler for `order`, for a program that takes about `span` synchronising steps (from
    /// a run in turn), where the drops of a seeded run fall.
    pub fn new(order: Order, span: u64) -> Scheduler {
        let mut rng = match order {
            Order::Seed(s) => s,
            _ => 0,
        };
        let mut changes = HashSet::new();
        if let Order::Seed(_) = order {
            for _ in 0..CHANGES {
                changes.insert(1 + splitmix(&mut rng) % span.max(1));
            }
        }
        let mut s = Scheduler { order, rng, priority: Vec::new(), changes, next_low: CHANGES as u64, steps: 0, made: Vec::new(), next: None };
        s.thread_started(0);
        s
    }

    /// Thread `t` exists: a seeded run gives it a random priority above every dropped one.
    pub fn thread_started(&mut self, t: usize) {
        let p = 1_000 + splitmix(&mut self.rng) % 1_000_000_000;
        if self.priority.len() <= t {
            self.priority.resize(t + 1, 0);
        }
        self.priority[t] = p;
    }

    /// A synchronising step by thread `cur`: whether another of `others` should run now.
    pub fn step(&mut self, cur: usize, others: &[usize]) -> bool {
        self.steps += 1;
        match &self.order {
            Order::Turns => false,
            Order::Seed(_) => {
                if self.changes.contains(&self.steps) {
                    self.priority[cur] = self.next_low;
                    self.next_low = self.next_low.saturating_sub(1);
                }
                others.iter().any(|&o| self.priority[o] > self.priority[cur])
            }
            Order::Every(_) => {
                if others.is_empty() {
                    return false;
                }
                // Going on is the first choice, each other thread the next ones.
                let c = self.choose(others.len() + 1);
                if c == 0 {
                    return false;
                }
                self.next = Some(others[c - 1]);
                true
            }
        }
    }

    /// Thread `t` gave way of itself (spinning, sleeping, its slice over): in a seeded run it drops
    /// below every other thread, so a thread it waits for runs. Two spinning threads of high
    /// priority would otherwise hand the processor to each other for ever (BUG 257).
    pub fn gave_way(&mut self, t: usize) {
        if let Order::Seed(_) = self.order {
            let lowest = self.priority.iter().copied().min().unwrap_or(0);
            if lowest == 0 {
                for p in &mut self.priority {
                    *p += 1;
                }
                self.priority[t] = 0;
            } else {
                self.priority[t] = lowest - 1;
            }
        }
    }

    /// The next thread to run, of `candidates` (the running one first when it can go on, which
    /// a thread that gave way of itself cannot).
    pub fn pick(&mut self, candidates: &[usize]) -> usize {
        if let Some(n) = self.next.take()
            && candidates.contains(&n)
        {
            return n;
        }
        match &self.order {
            Order::Turns => candidates[0],
            Order::Seed(_) => *candidates.iter().max_by_key(|&&t| self.priority[t]).unwrap(),
            Order::Every(_) => {
                if candidates.len() == 1 {
                    return candidates[0];
                }
                candidates[self.choose(candidates.len())]
            }
        }
    }

    /// The next choice of `options`: the one asked for, else the first; kept, to try the others.
    fn choose(&mut self, options: usize) -> usize {
        let Order::Every(first) = &self.order else { return 0 };
        let c = first.get(self.made.len()).copied().unwrap_or(0).min(options - 1);
        self.made.push((c, options));
        c
    }
}

/// The choices to make for the next order of an exhaustive search, after a run made `made`: the
/// last choice that has another option, taken, and everything before it kept; `None` when every
/// order has been tried.
pub fn next_order(made: &[(usize, usize)]) -> Option<Vec<usize>> {
    let k = made.iter().rposition(|&(c, n)| c + 1 < n)?;
    let mut first: Vec<usize> = made[..k].iter().map(|&(c, _)| c).collect();
    first.push(made[k].0 + 1);
    Some(first)
}

/// What `threads` keeps for one run.
pub struct Threads {
    pub clocks: Vec<Clock>,
    syncs: HashMap<Sync, Clock>,
    /// Each block's bytes' last accesses, by block number and offset: gone with the block.
    cells: HashMap<u32, HashMap<u32, Vec<Access>>>,
    /// Lock order: from a lock held to each taken while holding it.
    edges: HashMap<u64, Vec<Edge>>,
    /// Fences (as C++ has them): what each thread had seen at its last release fence, which its
    /// atomic writes after it pass on; and what its atomic reads have read, which an acquire fence
    /// after them takes in.
    fenced: Vec<Option<Clock>>,
    read_so_far: Vec<Clock>,
    /// A second thread has started: accesses are tracked from now on.
    pub tracking: bool,
    pub scheduler: Scheduler,
}

impl Threads {
    pub fn new(scheduler: Scheduler) -> Threads {
        let mut first = Clock::default();
        first.set(0, 1);
        Threads {
            clocks: vec![first],
            syncs: HashMap::new(),
            cells: HashMap::new(),
            edges: HashMap::new(),
            fenced: Vec::new(),
            read_so_far: Vec::new(),
            tracking: false,
            scheduler,
        }
    }

    fn tick(&mut self, t: usize) {
        let c = &mut self.clocks[t];
        let v = c.get(t) + 1;
        c.set(t, v);
    }

    /// Thread `parent` started thread `child`: the child has seen all the parent did.
    pub fn started(&mut self, parent: usize, child: usize) {
        let mut c = self.clocks[parent].clone();
        c.set(child, 1);
        if self.clocks.len() <= child {
            self.clocks.resize(child + 1, Clock::default());
        }
        self.clocks[child] = c;
        self.tick(parent);
        self.tracking = true;
        self.scheduler.thread_started(child);
    }

    /// Thread `t` gives `s` what it has seen (a lock given back, an event set, a release).
    pub fn release(&mut self, t: usize, s: Sync) {
        let c = self.clocks[t].clone();
        self.syncs.entry(s).or_default().join(&c);
        self.tick(t);
    }

    /// Thread `t` sees what was given to `s` (a lock taken, a wait over, an acquire).
    pub fn acquire(&mut self, t: usize, s: Sync) {
        if let Some(c) = self.syncs.get(&s) {
            let c = c.clone();
            self.clocks[t].join(&c);
        }
    }

    /// An atomic store to the location at `a` puts another value there: what was given with the one before goes
    /// with it. A change in one step (an add, an exchange) keeps it, as C++'s release sequences do.
    pub fn atomic_replaced(&mut self, a: u64) {
        self.syncs.remove(&Sync::Atomic(a));
    }

    /// What an atomic access by thread `t` to the location at `a` takes in, before the access itself, for
    /// what is there was given with it.
    pub fn atomic_takes(&mut self, t: usize, a: u64, acquire: bool) {
        let s = Sync::Atomic(a);
        if let Some(c) = self.syncs.get(&s) {
            let c = c.clone();
            if self.read_so_far.len() <= t {
                self.read_so_far.resize(t + 1, Clock::default());
            }
            self.read_so_far[t].join(&c);
            if acquire {
                self.clocks[t].join(&c);
            }
        }
    }

    /// What it passes on, fences before it included, if it writes: after the access itself, which whoever
    /// takes this in comes after too (BUG 550).
    pub fn atomic_gives(&mut self, t: usize, a: u64, write: bool, release: bool) {
        let s = Sync::Atomic(a);
        if write {
            if let Some(Some(f)) = self.fenced.get(t) {
                let f = f.clone();
                self.syncs.entry(s).or_default().join(&f);
            }
            if release {
                self.release(t, s);
            }
        }
    }

    /// A fence by thread `t`: acquiring, it takes in what its atomic reads have read; releasing,
    /// its atomic writes from now on pass on what it has seen.
    pub fn fence(&mut self, t: usize, acquire: bool, release: bool) {
        if acquire && let Some(c) = self.read_so_far.get(t) {
            let c = c.clone();
            self.clocks[t].join(&c);
        }
        if release {
            if self.fenced.len() <= t {
                self.fenced.resize(t + 1, None);
            }
            self.fenced[t] = Some(self.clocks[t].clone());
            self.tick(t);
        }
    }

    /// Thread `t` accesses the `len` bytes at `addr`, writing or reading, atomically or not: the
    /// first race it makes with another thread's access, if any.
    pub fn access(&mut self, t: usize, addr: u64, len: usize, write: bool, atomic: bool, at: At) -> Option<Race> {
        if !self.tracking {
            return None;
        }
        let clock = &self.clocks[t];
        let me = Access { thread: t, clock: clock.get(t), write, atomic, at };
        let before = |a: &Access| a.thread == t || a.clock <= clock.get(a.thread);
        let mut found = None;
        let block = self.cells.entry((addr >> 32) as u32).or_default();
        for i in 0..len as u64 {
            let cell = block.entry((addr as u32).wrapping_add(i as u32)).or_default();
            if found.is_none() {
                // A write is told of before a read.
                let races = |a: &&Access| (a.write || write) && !(a.atomic && atomic) && !before(a);
                found = cell.iter().filter(races).max_by_key(|a| a.write).map(|&other| Race { addr: addr + i, write, other });
            }
            cell.retain(|a| !(before(a) && me.stands_for(a)));
            if !cell.iter().any(|a| a.thread == t && a.clock == me.clock && a.stands_for(&me)) {
                cell.push(me);
            }
        }
        found
    }

    /// Thread `t` frees the block at `addr`, which is to a race what writing all of it is: the first of its
    /// bytes another thread has accessed with nothing ordering the two, if any.
    pub fn frees(&self, t: usize, addr: u64) -> Option<Race> {
        if !self.tracking {
            return None;
        }
        let clock = &self.clocks[t];
        let of_others = self.cells.get(&((addr >> 32) as u32))?.iter().flat_map(|(&at, cell)| {
            cell.iter().filter(|a| a.thread != t && a.clock > clock.get(a.thread)).map(move |&other| Race { addr: addr & !0xFFFF_FFFF | at as u64, write: true, other })
        });
        of_others.min_by_key(|r| (r.addr, !r.other.write, r.other.thread, r.other.at))
    }

    /// The block at `addr` is gone (freed, or its call returned): its bytes' accesses with it. A
    /// block's number is never used again, so nothing could race with them.
    pub fn forget(&mut self, addr: u64) {
        self.cells.remove(&((addr >> 32) as u32));
    }

    /// Thread `t` takes the lock `taken` while holding `held`, at `at`: a cycle this closes in the
    /// order locks are taken, if any.
    pub fn lock_taken(&mut self, t: usize, taken: Hold, held: &[Hold], at: At) -> Option<Cycle> {
        let mut found = None;
        for &(h, reads) in held {
            if h == taken.0 {
                continue;
            }
            if found.is_none()
                && let Some((other, through)) = self.path(taken, (h, reads))
            {
                found = Some(Cycle { taken: taken.0, held: h, other, through });
            }
            let out = self.edges.entry(h).or_default();
            if !out.iter().any(|e| (e.reads, e.taken) == (reads, taken)) {
                out.push(Edge { reads, taken, by: (t, at) });
            }
        }
        found
    }

    /// Whether `to` is reached from `from` in the lock order: the first edge's thread and place,
    /// and how many locks lie between. Each lock on the way is one that whoever takes it waits for: two
    /// that only read do not keep each other out (BUG 733).
    fn path(&self, from: Hold, to: Hold) -> Option<((usize, At), usize)> {
        let mut seen: HashSet<Hold> = HashSet::new();
        // A lock to look from, the first edge taken to reach it, and how many locks came before.
        type Step = (Hold, Option<(usize, At)>, usize);
        let mut todo: Vec<Step> = vec![(from, None, 0)];
        while let Some((l, first, depth)) = todo.pop() {
            if !seen.insert(l) {
                continue;
            }
            for edge in self.edges.get(&l.0).map(Vec::as_slice).unwrap_or(&[]) {
                if l.1 && edge.reads {
                    continue;
                }
                let (next, first) = (edge.taken, first.or(Some(edge.by)));
                if next.0 == to.0 && !(next.1 && to.1) {
                    return first.map(|f| (f, depth));
                }
                todo.push((next, first, depth + 1));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: At = (0, 0, 1);

    /// BUG 718: an atomic access after a plain one by the same thread took its place.
    #[test]
    fn a_plain_access_is_not_forgotten_for_an_atomic_one_after_it() {
        // What thread 0 does to one byte, plain and then atomic, and what thread 1 does atomically.
        for (first, second, other, races) in [(true, true, false, true), (false, false, true, true), (false, true, true, true), (true, false, false, true), (false, false, false, false), (false, true, false, false)] {
            let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
            th.started(0, 1);
            assert!(th.access(0, 100, 1, first, false, AT).is_none());
            assert!(th.access(0, 100, 1, second, true, AT).is_none());
            assert_eq!(th.access(1, 100, 1, other, true, AT).is_some(), races, "{first} {second} {other}");
        }
        // Where the plain one is ordered before it by what the atomic one gives, neither races.
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        th.started(0, 1);
        th.access(0, 100, 1, true, false, AT);
        th.access(0, 100, 1, true, true, AT);
        th.atomic_gives(0, 100, true, true);
        th.atomic_takes(1, 100, true);
        assert!(th.access(1, 100, 1, false, true, AT).is_none() && th.access(1, 100, 1, true, false, AT).is_none());
    }

    #[test]
    fn accesses_ordered_by_a_lock_do_not_race_and_unordered_ones_do() {
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        th.started(0, 1);
        // Thread 1 writes under the lock, gives it back; thread 0 takes it and reads: ordered.
        th.acquire(1, Sync::Lock(8));
        assert!(th.access(1, 100, 8, true, false, AT).is_none());
        th.release(1, Sync::Lock(8));
        th.acquire(0, Sync::Lock(8));
        assert!(th.access(0, 100, 8, false, false, AT).is_none());
        // Thread 1 writes again with no lock: thread 0's read before it is not ordered.
        let r = th.access(1, 104, 1, true, false, AT).expect("a race");
        assert_eq!((r.addr, r.write, r.other.thread, r.other.write), (104, true, 0, false));
        // Two atomic accesses never race.
        assert!(th.access(0, 200, 8, true, true, AT).is_none());
        assert!(th.access(1, 200, 8, true, true, AT).is_none());
        assert!(th.access(0, 200, 8, false, false, AT).is_some());
    }

    #[test]
    fn a_thread_sees_what_its_starter_did_and_its_joiner_sees_what_it_did() {
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        assert!(th.access(0, 50, 4, true, false, AT).is_none());
        th.started(0, 1);
        assert!(th.access(1, 50, 4, true, false, AT).is_none());
        th.release(1, Sync::End(1));
        th.acquire(0, Sync::End(1));
        assert!(th.access(0, 50, 4, false, false, AT).is_none());
        // Before its end is waited for, the parent's write races with the child's.
        th.started(0, 2);
        assert!(th.access(2, 60, 1, true, false, AT).is_none());
        assert!(th.access(0, 60, 1, true, false, AT).is_some());
    }

    #[test]
    fn a_relaxed_flag_publishes_through_fences() {
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        th.started(0, 1);
        // Thread 1 writes the data, a release fence, then a relaxed store of the flag.
        assert!(th.access(1, 10, 8, true, false, AT).is_none());
        th.fence(1, false, true);
        th.atomic_gives(1, 20, true, false);
        // Thread 0 reads the flag relaxed: not yet ordered; after an acquire fence, it is.
        th.atomic_takes(0, 20, false);
        th.fence(0, true, false);
        assert!(th.access(0, 10, 8, false, false, AT).is_none());
        // Without the fences, a relaxed flag orders nothing.
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        th.started(0, 1);
        th.access(1, 10, 8, true, false, AT);
        th.atomic_gives(1, 20, true, false);
        th.atomic_takes(0, 20, false);
        assert!(th.access(0, 10, 8, false, false, AT).is_some());
    }

    #[test]
    fn locks_taken_in_both_orders_close_a_cycle() {
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        assert!(th.lock_taken(0, (2, false), &[(1, false)], (0, 0, 10)).is_none());
        let c = th.lock_taken(1, (1, false), &[(2, false)], (0, 0, 20)).expect("a cycle");
        assert_eq!((c.taken, c.held, c.other.0, c.other.1.2, c.through), (1, 2, 0, 10, 0));
        // Through a third lock: 1 then 2, 2 then 3, and now 1 while holding 3.
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        th.lock_taken(0, (2, false), &[(1, false)], AT);
        th.lock_taken(0, (3, false), &[(2, false)], AT);
        assert_eq!(th.lock_taken(1, (1, false), &[(3, false)], AT).map(|c| c.through), Some(1));
    }

    /// BUG 733: a lock taken or held to read keeps out one who writes, and no other reader.
    #[test]
    fn a_lock_to_read_is_in_the_order_too() {
        // Thread 0 takes 2 while holding 1, thread 1 takes 1 while holding 2: whether each has 2 to read.
        for (first, second) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
            assert!(th.lock_taken(0, (2, first), &[(1, false)], AT).is_none());
            assert_eq!(th.lock_taken(1, (1, false), &[(2, second)], AT).is_none(), first && second, "{first} {second}");
        }
        // The one between, 2, is only read by both.
        let mut th = Threads::new(Scheduler::new(Order::Turns, 1));
        th.lock_taken(0, (2, true), &[(1, false)], AT);
        th.lock_taken(0, (3, false), &[(2, true)], AT);
        assert!(th.lock_taken(1, (1, false), &[(3, false)], AT).is_none());
    }

    #[test]
    fn every_order_is_tried_once() {
        // Two choices of two and one of three: twelve orders.
        let mut orders = 0;
        let mut first = Some(Vec::new());
        while let Some(f) = first {
            let mut s = Scheduler::new(Order::Every(f), 1);
            s.pick(&[0, 1]);
            s.pick(&[0, 1, 2]);
            s.step(0, &[1]);
            orders += 1;
            first = next_order(&s.made);
        }
        assert_eq!(orders, 12);
    }

    #[test]
    fn a_thread_that_gives_way_lets_every_other_run() {
        // Two spinners above the one that works: each in turn gives way, and the worker runs.
        let mut s = Scheduler::new(Order::Seed(1), 10);
        s.thread_started(1);
        s.thread_started(2);
        s.priority = vec![1, 50, 60];
        s.gave_way(2);
        assert_eq!(s.pick(&[0, 1]), 1);
        s.gave_way(1);
        assert_eq!(s.pick(&[0, 2]), 0);
    }

    #[test]
    fn a_seed_gives_the_same_order_every_time() {
        let run = |seed| {
            let mut s = Scheduler::new(Order::Seed(seed), 50);
            s.thread_started(1);
            s.thread_started(2);
            (0..50).map(|_| s.pick(&[0, 1, 2])).collect::<Vec<_>>()
        };
        assert_eq!(run(3), run(3));
    }
}
