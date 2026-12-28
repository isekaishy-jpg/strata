//! Threads on the exact engine (REFERENCE.md §12: one thread at a time). Each thread has its own
//! stack of calls; one runs until it waits for something another must do, ends, sleeps, spins
//! (`std.atomic.spin_hint`) or has run a slice of instructions, and then the next that can go on
//! runs, in turn, so a run is the same every time. A thread's slim reader/writer locks, condition
//! variables, events and waits for other threads are kept by rails, which checks how each is used:
//! a lock released by a thread that does not hold it, or taken again by the one that does.
//!
//! When no thread can go on, the one whose wait has the nearest time limit has it run out, as if
//! that much time had passed; with no time limit anywhere, every thread waits for another, and that
//! is a deadlock, reported with what each waits for and where. While others do go on, a time limit
//! runs out by how far they have come (`STEPS_A_MS`) and not by the clock, which is far ahead of a
//! program run an instruction at a time.

use std::collections::HashMap;

use strata::ir::VReg;

use super::host::err;
use super::machine::{End, Finding, Machine, Stop};
use super::memory::HANDLE_TAG;
use super::race::{Hold, Order, Sync};

/// Instructions a thread runs before the next thread that can go on runs.
pub const QUANTUM: u64 = 20_000;
/// Instructions that are a millisecond to a thread that waits: more than a processor needs one for.
const STEPS_A_MS: u64 = 100_000;
/// `WaitForSingleObject`'s answers.
const WAIT_OBJECT_0: u64 = 0;
const WAIT_TIMEOUT: u64 = 0x102;
const INFINITE: u64 = 0xFFFF_FFFF;
/// What an `INIT_ONCE` holds once it is done.
const SET_UP: u64 = 2;
/// What stands for the callback of a fiber-local slot that was given back: no function's address.
pub(super) const FREED: u64 = 1;

/// What a waiting thread waits for.
#[derive(Debug, Clone)]
pub enum Wait {
    /// Thread `n` to end.
    Thread(usize),
    /// An event (by its handle) to be set.
    Event(u64),
    /// A semaphore (by its handle) to have a count to take.
    Semaphore(u64),
    /// A timer (by its handle) to go off, which another thread may set only now.
    Timer(u64),
    /// The lock at this address to be free, to take it.
    Lock(u64),
    /// The lock at this address to be held by no writer, to hold it to read.
    ReadLock(u64),
    /// The one-time setup at `once` to be over, or to be this thread's to do: which, goes to `pending`.
    Setup { once: u64, pending: u64 },
    /// To be woken on the condition variable at `cv`, then to take the lock at `srw` again, as it had it:
    /// to `read` or to write.
    Cond { cv: u64, srw: u64, read: bool },
    /// Its sleep to be over: ready once its deadline has passed.
    Sleep,
}

/// A thread stopped in a call it cannot finish yet.
#[derive(Debug, Clone)]
pub struct Blocked {
    pub wait: Wait,
    /// When its time runs out (in `Host::millis`), if it can.
    pub deadline: Option<u64>,
    /// The step at which it does though other threads go on.
    pub last_step: Option<u64>,
    /// Where the call's result goes, and what it is when the wait ends as it hoped and when its
    /// time runs out.
    pub dst: Option<VReg>,
    pub done: u64,
    pub timed_out: u64,
    /// The call was the last thing its function did: once it ends, the function returns its
    /// result, or nothing (`Some(false)`).
    pub tail: Option<bool>,
}

pub enum State {
    Running,
    Blocked(Blocked),
    Done(i64),
}

pub struct Thread {
    pub id: u32,
    pub frames: Vec<super::machine::Frame>,
    pub state: State,
    pub last_error: u32,
    /// Its copies of the program's `threadlocal var`s, by global.
    pub locals: HashMap<usize, u64>,
    /// What it keeps in fiber-local slots, by slot.
    pub fls: Vec<(usize, u64)>,
    /// What it ended with, once its first function has returned.
    pub ended: Option<i64>,
    /// What `SetThreadDescription` named it.
    pub name: String,
    /// Another thread has seen that it ended.
    pub waited_for: bool,
}

impl Thread {
    pub fn new(index: usize, frames: Vec<super::machine::Frame>) -> Thread {
        // Windows numbers threads by fours; rails' start where a small program's would.
        Thread { id: 4 + 4 * index as u32, frames, state: State::Running, last_error: 0, locals: HashMap::new(), fls: Vec::new(), ended: None, name: String::new(), waited_for: false }
    }
}

/// What `GetCurrentThread` gives.
const THIS_THREAD: u64 = -2i64 as u64;

/// An event made with `CreateEventW`.
pub struct Event {
    pub manual: bool,
    pub set: bool,
}

impl Machine<'_> {
    /// Stop this thread in the call it is making, until `wait` is over.
    pub(super) fn block(&mut self, wait: Wait, ms: u64, dst: Option<VReg>, done: u64, timed_out: u64) -> Stop {
        let deadline = (ms != INFINITE).then(|| self.host.millis(self.steps) + ms);
        let last_step = (ms != INFINITE).then(|| self.steps + ms * STEPS_A_MS);
        Stop::Block(Box::new(Blocked { wait, deadline, last_step, dst, done, timed_out, tail: self.in_tail.take() }))
    }

    /// Whether the waiting thread `t` can go on, and with what result: taking the lock it waited
    /// for, if it was one.
    fn ready(&mut self, t: usize) -> Option<u64> {
        let State::Blocked(b) = &self.threads[t].state else { return None };
        match &b.wait {
            Wait::Thread(other) => {
                let (other, done) = (*other, b.done);
                if !matches!(self.threads[other].state, State::Done(_)) {
                    return None;
                }
                self.threads[other].waited_for = true;
                if let Some(r) = &mut self.race {
                    r.acquire(t, Sync::End(other));
                }
                Some(done)
            }
            Wait::Event(h) => {
                let done = b.done;
                let e = self.events.get_mut(h)?;
                if !e.set {
                    return None;
                }
                if !e.manual {
                    e.set = false;
                }
                let h = *h;
                if let Some(r) = &mut self.race {
                    r.acquire(t, Sync::Handle(h));
                }
                Some(done)
            }
            Wait::Semaphore(h) => {
                let done = b.done;
                let (count, _) = self.semaphores.get_mut(h)?;
                if *count <= 0 {
                    return None;
                }
                *count -= 1;
                let h = *h;
                if let Some(r) = &mut self.race {
                    r.acquire(t, Sync::Handle(h));
                }
                Some(done)
            }
            Wait::Timer(h) => {
                let (h, done) = (*h, b.done);
                if !self.gone_off(h) {
                    return None;
                }
                // This wait has what it went off for, unless it stays so.
                if !matches!(self.handles.get(&h), Some(super::shims::Handle::Timer(true))) {
                    self.timers.remove(&h);
                }
                if let Some(r) = &mut self.race {
                    r.acquire(t, Sync::Handle(h));
                }
                Some(done)
            }
            Wait::Lock(srw) => {
                if self.locks.contains_key(srw) || self.readers.contains_key(srw) {
                    return None;
                }
                let (srw, done) = (*srw, b.done);
                self.locks.insert(srw, t);
                // Found here, it is reported once the thread runs.
                if let Err(Stop::Finding(m)) = self.lock_taken(t, srw, true) {
                    self.pending = Some(m);
                }
                Some(done)
            }
            Wait::ReadLock(srw) => {
                if self.locks.contains_key(srw) {
                    return None;
                }
                let (srw, done) = (*srw, b.done);
                if let Err(Stop::Finding(m)) = self.read_lock_taken(t, srw, true) {
                    self.pending = Some(m);
                }
                Some(done)
            }
            Wait::Setup { once, pending } => {
                let (once, pending, done) = (*once, *pending, b.done);
                if self.setups.contains_key(&once) {
                    return None;
                }
                // Memory looked at when the wait began.
                let over = self.mem.load(once, 8).is_ok_and(|(v, _)| v == SET_UP);
                if !over {
                    self.setups.insert(once, t);
                }
                // One that failed comes before the next one too.
                if let Some(r) = &mut self.race {
                    r.acquire(t, Sync::Lock(once));
                }
                let _ = self.mem.store(pending, 4, !over as u64, 0xFF);
                Some(done)
            }
            Wait::Cond { .. } => None,
            // An endless sleep (`INFINITE`, no deadline) never ends (BUG 258).
            Wait::Sleep => {
                let (deadline, done) = (b.deadline, b.done);
                (deadline.is_some_and(|d| self.host.millis(self.steps) >= d)).then_some(done)
            }
        }
    }

    /// Whether the time the timer `h` was set to has passed.
    fn gone_off(&self, h: u64) -> bool {
        self.timers.get(&h).is_some_and(|due| self.host.millis(self.steps) >= *due)
    }

    /// Whether thread `t` could run now, changing nothing: running, or its wait over.
    pub(super) fn can_go(&self, t: usize) -> bool {
        match &self.threads[t].state {
            State::Running => true,
            State::Done(_) => false,
            State::Blocked(b) => match &b.wait {
                Wait::Thread(o) => matches!(self.threads[*o].state, State::Done(_)),
                Wait::Event(h) => self.events.get(h).is_some_and(|e| e.set),
                Wait::Semaphore(h) => self.semaphores.get(h).is_some_and(|(c, _)| *c > 0),
                Wait::Timer(h) => self.gone_off(*h),
                Wait::Lock(srw) => !self.locks.contains_key(srw) && !self.readers.contains_key(srw),
                Wait::ReadLock(srw) => !self.locks.contains_key(srw),
                Wait::Setup { once, .. } => !self.setups.contains_key(once),
                Wait::Cond { .. } => false,
                Wait::Sleep => b.deadline.is_some_and(|d| self.host.millis(self.steps) >= d),
            },
        }
    }

    /// Thread `t` holds the lock at `srw` to read: it sees what the last writer did. `waits` as in
    /// `lock_taken`.
    fn read_lock_taken(&mut self, t: usize, srw: u64, waits: bool) -> Result<(), Stop> {
        self.readers.entry(srw).or_default().push(t);
        let Some(r) = &mut self.race else { return Ok(()) };
        r.acquire(t, Sync::Lock(srw));
        if waits { self.lock_ordered(t, (srw, true)) } else { Ok(()) }
    }

    /// The running thread no longer holds the lock at `srw` to read: whether it did.
    fn read_lock_released(&mut self, srw: u64) -> bool {
        let Some(held) = self.readers.get_mut(&srw) else { return false };
        let Some(at) = held.iter().position(|&t| t == self.cur) else { return false };
        held.remove(at);
        if held.is_empty() {
            self.readers.remove(&srw);
        }
        if let Some(r) = &mut self.race {
            r.release(self.cur, Sync::Readers(srw));
        }
        true
    }

    /// Thread `t` has taken the lock at `srw`: it sees what the last holder did, and its order is
    /// checked if it `waits` for the lock where another has it. One that only tries never waits, and so
    /// closes no cycle (BUG 734).
    fn lock_taken(&mut self, t: usize, srw: u64, waits: bool) -> Result<(), Stop> {
        let Some(r) = &mut self.race else { return Ok(()) };
        r.acquire(t, Sync::Lock(srw));
        r.acquire(t, Sync::Readers(srw));
        if waits { self.lock_ordered(t, (srw, false)) } else { Ok(()) }
    }

    /// The locks thread `t` holds besides `taken`, which it has just taken, are checked for a cycle in
    /// the order locks are taken.
    fn lock_ordered(&mut self, t: usize, taken: Hold) -> Result<(), Stop> {
        let mut held: Vec<Hold> = self.locks.iter().filter(|&(l, &h)| h == t && *l != taken.0).map(|(l, _)| (*l, false)).collect();
        held.extend(self.readers.iter().filter(|(l, by)| by.contains(&t) && **l != taken.0).map(|(l, _)| (*l, true)));
        // The same report from the same run, however the tables happen to lie.
        held.sort_unstable();
        let at = if t == self.cur { self.at_now_pub() } else { self.program_at(&self.threads[t].frames) };
        let Some(c) = self.race.as_mut().and_then(|r| r.lock_taken(t, taken, &held, at)) else { return Ok(()) };
        let (other_thread, other_at) = c.other;
        let (taken, held) = (self.describe_addr(c.taken), self.describe_addr(c.held));
        let then = if c.through == 0 {
            format!("but thread {} took them the other way round, {held} while holding {taken}, in {}", self.threads[other_thread].id, self.place_at(other_at))
        } else {
            format!(
                "but locks are also taken in an order that leads from it back to {held} through {} more, starting with thread {} in {}",
                c.through,
                self.threads[other_thread].id,
                self.place_at(other_at)
            )
        };
        Err(Stop::Finding(format!(
            "takes the lock at {taken} while holding the lock at {held}, {then}: threads taking them in both orders at once wait for each other forever"
        )))
    }

    /// Wake the threads waiting on the condition variable at `cv`: the first, or all of them.
    pub(super) fn wake(&mut self, cv: u64, all: bool) {
        let Some(waiting) = self.conds.get_mut(&cv) else { return };
        let woken: Vec<usize> = if all { std::mem::take(waiting) } else if waiting.is_empty() { Vec::new() } else { vec![waiting.remove(0)] };
        for t in woken {
            if let State::Blocked(b) = &mut self.threads[t].state
                && let Wait::Cond { srw, read, .. } = b.wait
            {
                // Woken, it takes the lock again before its wait returns, with 1.
                b.wait = if read { Wait::ReadLock(srw) } else { Wait::Lock(srw) };
                b.done = 1;
                (b.deadline, b.last_step) = (None, None);
            }
        }
    }

    /// Run thread `t` from now on, keeping the running one's calls with it.
    fn switch_to(&mut self, t: usize) {
        if t == self.cur {
            return;
        }
        let frames = std::mem::take(&mut self.frames);
        self.threads[self.cur].frames = frames;
        self.frames = std::mem::take(&mut self.threads[t].frames);
        self.cur = t;
    }

    /// Have the time limits run out of the waits that others have gone on past.
    fn run_out(&mut self) {
        for t in 0..self.threads.len() {
            let State::Blocked(b) = &self.threads[t].state else { continue };
            if b.last_step.is_none_or(|s| self.steps < s) || matches!(b.wait, Wait::Sleep) || self.can_go(t) {
                continue;
            }
            let deadline = b.deadline;
            // The clock is not behind what the thread was promised.
            let now = self.host.millis(self.steps);
            if let Some(d) = deadline.filter(|d| *d > now) {
                self.host.wait(d - now);
            }
            // A timer may have gone off by then.
            if self.can_go(t) {
                continue;
            }
            if !self.time_out(t) {
                let State::Blocked(b) = &mut self.threads[t].state else { unreachable!() };
                (b.wait, b.done) = (Wait::Sleep, b.timed_out);
            }
        }
    }

    /// The time limit of thread `t`'s wait is over. Of a wait on a condition variable, which still takes
    /// its lock again before it returns 0, true: it waits for that.
    fn time_out(&mut self, t: usize) -> bool {
        let State::Blocked(b) = &mut self.threads[t].state else { unreachable!() };
        let Wait::Cond { cv, srw, read } = b.wait else { return false };
        (b.deadline, b.last_step) = (None, None);
        b.wait = if read { Wait::ReadLock(srw) } else { Wait::Lock(srw) };
        b.done = b.timed_out;
        self.threads[t].last_error = err::TIMEOUT;
        if let Some(list) = self.conds.get_mut(&cv) {
            list.retain(|w| *w != t);
        }
        true
    }

    /// Choose the next thread to run and give it what its wait ended with; the end of the run when
    /// none can.
    pub(super) fn schedule(&mut self) -> Result<(), Stop> {
        self.run_out();
        let n = self.threads.len();
        let chosen = self.race.as_ref().is_some_and(|r| !matches!(r.scheduler.order, Order::Turns));
        if chosen {
            // The running thread first, unless it gave way of itself; then the others in order.
            let preempted = std::mem::take(&mut self.preempted);
            let cur = self.cur;
            if !preempted && matches!(self.threads[cur].state, State::Running) {
                self.race.as_mut().unwrap().scheduler.gave_way(cur);
            }
            let mut candidates: Vec<usize> = Vec::new();
            if preempted && self.can_go(cur) {
                candidates.push(cur);
            }
            candidates.extend((0..n).filter(|&t| t != cur && self.can_go(t)));
            if candidates.is_empty() && self.can_go(cur) {
                candidates.push(cur);
            }
            if !candidates.is_empty() {
                let t = self.race.as_mut().unwrap().scheduler.pick(&candidates);
                if matches!(self.threads[t].state, State::Running) {
                    self.switch_to(t);
                    return Ok(());
                }
                let result = self.ready(t).expect("a thread that can go is ready");
                return self.resume(t, result);
            }
        }
        // In turn from the one after this; this one last.
        for k in 1..=n {
            let t = (self.cur + k) % n;
            match self.threads[t].state {
                State::Running => {
                    self.switch_to(t);
                    return Ok(());
                }
                State::Blocked(_) => {
                    if let Some(result) = self.ready(t) {
                        return self.resume(t, result);
                    }
                }
                State::Done(_) => {}
            }
        }
        // None can go on: the nearest time limit runs out.
        let next = (0..n)
            .filter_map(|t| match &self.threads[t].state {
                State::Blocked(b) => {
                    let due = if let Wait::Timer(h) = &b.wait { self.timers.get(h).copied() } else { None };
                    b.deadline.into_iter().chain(due).min().map(|d| (d, t))
                }
                _ => None,
            })
            .min();
        if let Some((deadline, t)) = next {
            // As much time as the wait asked passes: on an isolated clock, and on the host for real.
            let now = self.host.millis(self.steps);
            if deadline > now {
                self.host.wait(deadline - now);
            }
            if matches!(&self.threads[t].state, State::Blocked(Blocked { wait: Wait::Timer(h), .. }) if self.gone_off(*h)) || self.time_out(t) {
                return self.schedule();
            }
            let State::Blocked(b) = &self.threads[t].state else { unreachable!() };
            let timed_out = b.timed_out;
            return self.resume(t, timed_out);
        }
        Err(Stop::End(Box::new(End::Finding(self.deadlock()))))
    }

    /// Thread `t`, whose wait is over with `result`, running again.
    fn resume(&mut self, t: usize, result: u64) -> Result<(), Stop> {
        let State::Blocked(b) = std::mem::replace(&mut self.threads[t].state, State::Running) else { unreachable!() };
        self.switch_to(t);
        if let Some(m) = self.pending.take() {
            return Err(Stop::Finding(m));
        }
        if let Some(d) = b.dst {
            self.put_reg(d, result);
        }
        if let Some(returns) = b.tail {
            self.finish_call(returns.then_some((result, 0xFF)))?;
        }
        Ok(())
    }

    /// Every thread waits for another: what each waits for, and where.
    fn deadlock(&mut self) -> Finding {
        let mut parts = Vec::new();
        let cur = self.cur;
        for t in 0..self.threads.len() {
            let State::Blocked(b) = &self.threads[t].state else { continue };
            let what = match &b.wait {
                Wait::Thread(o) => format!("waits for thread {} to end", self.threads[*o].id),
                Wait::Event(_) => "waits for an event no thread will set".to_string(),
                Wait::Semaphore(_) => "waits for a semaphore no thread will release".to_string(),
                Wait::Timer(_) => "waits for a timer no thread will set".to_string(),
                Wait::Lock(srw) | Wait::ReadLock(srw) => match (self.locks.get(srw), self.readers.get(srw).and_then(|r| r.first())) {
                    (Some(&o), _) => format!("waits for a lock thread {} holds", self.threads[o].id),
                    (None, Some(&o)) => format!("waits for a lock thread {} holds to read", self.threads[o].id),
                    (None, None) => "waits for a lock".to_string(),
                },
                Wait::Setup { once, .. } => match self.setups.get(once) {
                    Some(&o) => format!("waits for a setup thread {} is to finish", self.threads[o].id),
                    None => "waits for a setup".to_string(),
                },
                Wait::Cond { .. } => "waits on a condition variable no thread will wake".to_string(),
                Wait::Sleep => "sleeps for ever".to_string(),
            };
            self.switch_to(t);
            let at = self.place();
            parts.push(format!("thread {} {what}, in {at}", self.threads[t].id));
        }
        self.switch_to(cur);
        Finding { message: format!("deadlocks: every thread waits for another, and none can go on: {}", parts.join("; ")), stack: Vec::new() }
    }

    /// Whether another thread may still run: then this one gives way at the end of its slice.
    pub(super) fn others_alive(&self) -> bool {
        self.threads.iter().enumerate().any(|(t, th)| t != self.cur && !matches!(th.state, State::Done(_)))
    }

    // ------------------------------------------------------------------ the shims

    /// The thread and synchronisation calls (`kernel32.dll`): their result, `Some(None)` for one
    /// with none, or `None` when this is not one of them.
    pub(super) fn thread_shim(&mut self, name: &str, args: &[(u64, u8)], dst: Option<VReg>) -> Result<Option<Option<u64>>, Stop> {
        let arg = |i: usize| args.get(i).map_or(0, |a| a.0);
        let r = match name {
            "CreateThread" => {
                let (start, param, flags, id_at) = (arg(2), arg(3), arg(4) as u32, arg(5));
                if flags & 0x4 != 0 {
                    return Ok(None);
                }
                let t = self.start_thread(start, param)?;
                if id_at != 0 {
                    self.mem.store(id_at, 4, self.threads[t].id as u64, 0xFF)?;
                }
                if let Some(r) = &mut self.race {
                    r.started(self.cur, t);
                }
                let h = self.new_handle(super::shims::Handle::Thread(t));
                self.choice_point();
                Some(h)
            }
            // Not a handle but a number that stands for whichever thread uses it.
            "GetCurrentThread" => Some(THIS_THREAD),
            "SetThreadDescription" | "GetThreadDescription" => {
                let t = match self.handles.get(&arg(0)) {
                    Some(super::shims::Handle::Thread(t)) => *t,
                    _ if arg(0) == THIS_THREAD => self.cur,
                    // HRESULT_FROM_WIN32(ERROR_INVALID_HANDLE)
                    _ => return Ok(Some(Some(0x8007_0006))),
                };
                if name.starts_with('S') {
                    self.threads[t].name = self.wide(arg(1))?;
                } else {
                    let named = self.threads[t].name.clone();
                    let at = self.give_new(super::memory::Source::Local, &named)?;
                    self.put_u64(arg(1), at)?;
                }
                Some(0)
            }
            "GetCurrentThreadId" => Some(self.threads[self.cur].id as u64),
            "GetExitCodeThread" => match self.handles.get(&arg(0)) {
                Some(super::shims::Handle::Thread(t)) => {
                    // STILL_ACTIVE while it runs.
                    let t = *t;
                    let code = match self.threads[t].state {
                        State::Done(code) => {
                            self.threads[t].waited_for = true;
                            if let Some(r) = &mut self.race {
                                r.acquire(self.cur, Sync::End(t));
                            }
                            code as u64
                        }
                        _ => 259,
                    };
                    self.mem.store(arg(1), 4, code, 0xFF)?;
                    Some(1)
                }
                _ => self.fail(err::INVALID_HANDLE, 0),
            },
            "GetThreadId" => match self.handles.get(&arg(0)) {
                Some(super::shims::Handle::Thread(t)) => Some(self.threads[*t].id as u64),
                _ => self.fail(err::INVALID_HANDLE, 0),
            },
            "WaitForSingleObject" => {
                let (h, ms) = (arg(0), arg(1) & 0xFFFF_FFFF);
                let wait = match self.handles.get(&h) {
                    Some(super::shims::Handle::Thread(t)) => Wait::Thread(*t),
                    Some(super::shims::Handle::Event) => Wait::Event(h),
                    Some(super::shims::Handle::Semaphore) => Wait::Semaphore(h),
                    Some(super::shims::Handle::Timer(_)) => Wait::Timer(h),
                    _ => return Err(Stop::Finding(format!("waits on handle {h:#x}, which is neither a thread nor an event"))),
                };
                let blocked = Blocked { wait: wait.clone(), deadline: None, last_step: None, dst, done: WAIT_OBJECT_0, timed_out: WAIT_TIMEOUT, tail: None };
                self.threads[self.cur].state = State::Blocked(blocked);
                let now = self.ready(self.cur);
                self.threads[self.cur].state = State::Running;
                match now {
                    Some(r) => Some(r),
                    None if ms == 0 => Some(WAIT_TIMEOUT),
                    None => return Err(self.block(wait, ms, dst, WAIT_OBJECT_0, WAIT_TIMEOUT)),
                }
            }
            "Sleep" => {
                // With other threads, it waits as they run, ready once its time has passed
                // (BUG 256): it never wakes early, so time a program measures across it is there.
                let ms = arg(0) & 0xFFFF_FFFF;
                // One for ever has no end, whoever else there is.
                if ms == INFINITE || self.others_alive() && ms > 0 {
                    return Err(self.block(Wait::Sleep, ms, None, 0, 0));
                }
                if ms == 0 && self.others_alive() {
                    self.in_tail = None;
                    return Err(Stop::Yield);
                }
                self.host.wait(ms);
                None
            }
            "FlsAlloc" => {
                self.fls.push(arg(0));
                Some(self.fls.len() as u64 - 1)
            }
            // What was given to `FlsAlloc` is then called for each value kept there, which rails does not do.
            "FlsFree" if self.threads.iter().any(|t| t.fls.iter().any(|f| f.0 == arg(0) as u32 as usize && f.1 != 0)) => return Ok(None),
            // The number is not given out again, and given back once.
            "FlsFree" => match self.fls.get_mut(arg(0) as u32 as usize) {
                Some(call) if *call != FREED => {
                    *call = FREED;
                    Some(1)
                }
                _ => self.fail(err::INVALID_PARAMETER, 0),
            },
            "FlsGetValue" => {
                let slot = arg(0) as u32 as usize;
                // It says so even where it gives what was kept, which may be 0.
                self.threads[self.cur].last_error = if slot < self.fls.len() { 0 } else { err::INVALID_PARAMETER };
                Some(self.threads[self.cur].fls.iter().find(|f| f.0 == slot).map_or(0, |f| f.1))
            }
            "FlsSetValue" => {
                let (slot, value) = (arg(0) as u32 as usize, arg(1));
                if slot >= self.fls.len() {
                    self.threads[self.cur].last_error = err::INVALID_PARAMETER;
                    return Ok(Some(Some(0)));
                }
                let mine = &mut self.threads[self.cur].fls;
                mine.retain(|f| f.0 != slot);
                mine.push((slot, value));
                Some(1)
            }
            // Two of one name are one and the same, in another program too.
            "CreateWaitableTimerExW" if arg(1) != 0 => return Ok(None),
            "CreateEventW" | "CreateEventA" | "CreateSemaphoreA" | "CreateSemaphoreW" if arg(3) != 0 => return Ok(None),
            "CreateWaitableTimerExW" => Some(self.new_handle(super::shims::Handle::Timer(arg(2) & 1 != 0))),
            "SetWaitableTimer" => {
                let (h, due_at, period, call) = (arg(0), arg(1), arg(2) as u32, arg(3));
                let due = self.mem.load(due_at, 8)?.0 as i64;
                if period != 0 || call != 0 || due > 0 {
                    return Ok(None);
                }
                let Some(super::shims::Handle::Timer(_)) = self.handles.get(&h) else {
                    return Err(Stop::Finding(format!("sets handle {h:#x} with SetWaitableTimer, which is not a timer")));
                };
                let at = self.host.millis(self.steps) + due.unsigned_abs().div_ceil(10_000);
                self.timers.insert(h, at);
                if let Some(r) = &mut self.race {
                    r.release(self.cur, Sync::Handle(h));
                }
                self.choice_point();
                Some(1)
            }
            "CreateEventW" | "CreateEventA" => {
                let h = self.new_handle(super::shims::Handle::Event);
                self.events.insert(h, Event { manual: arg(1) != 0, set: arg(2) != 0 });
                Some(h)
            }
            "SwitchToThread" => {
                if self.others_alive() {
                    if let Some(d) = dst {
                        self.put_reg(d, 1);
                    }
                    self.in_tail = None;
                    return Err(Stop::Yield);
                }
                Some(0)
            }
            "CreateSemaphoreA" | "CreateSemaphoreW" => {
                let (initial, max) = (arg(1) as u32 as i32 as i64, arg(2) as u32 as i32 as i64);
                if max <= 0 || initial < 0 || initial > max {
                    self.threads[self.cur].last_error = err::INVALID_PARAMETER;
                    return Ok(Some(Some(0)));
                }
                let h = self.new_handle(super::shims::Handle::Semaphore);
                self.semaphores.insert(h, (initial, max));
                Some(h)
            }
            "ReleaseSemaphore" => {
                let (h, n, prev_at) = (arg(0), arg(1) as u32 as i32 as i64, arg(2));
                let Some((count, max)) = self.semaphores.get_mut(&h) else {
                    return Err(Stop::Finding(format!("releases handle {h:#x} with ReleaseSemaphore, which is not a semaphore")));
                };
                if n <= 0 || *count + n > *max {
                    // More than its most: Windows refuses it, and the count stays.
                    self.threads[self.cur].last_error = if n <= 0 { err::INVALID_PARAMETER } else { err::TOO_MANY_POSTS };
                    Some(0)
                } else {
                    let prev = *count;
                    *count += n;
                    if prev_at != 0 {
                        self.mem.store(prev_at, 4, prev as u64, 0xFF)?;
                    }
                    if let Some(r) = &mut self.race {
                        r.release(self.cur, Sync::Handle(h));
                    }
                    self.choice_point();
                    Some(1)
                }
            }
            "SetEvent" | "ResetEvent" => match self.events.get_mut(&arg(0)) {
                Some(e) => {
                    e.set = name == "SetEvent";
                    if e.set
                        && let Some(r) = &mut self.race
                    {
                        r.release(self.cur, Sync::Handle(arg(0)));
                    }
                    self.choice_point();
                    Some(1)
                }
                None => self.fail(err::INVALID_HANDLE, 0),
            },
            "InitializeSRWLock" => {
                let srw = arg(0);
                if let Some(&owner) = self.locks.get(&srw).or_else(|| self.readers.get(&srw).and_then(|r| r.first())) {
                    return Err(Stop::Finding(format!("initializes a lock thread {} holds", self.threads[owner].id)));
                }
                self.mem.store(srw, 8, 0, 0xFF)?;
                None
            }
            "AcquireSRWLockExclusive" | "TryAcquireSRWLockExclusive" => {
                let srw = arg(0);
                self.mem.load(srw, 8)?;
                if let Some(held) = self.readers.get(&srw) {
                    if name == "TryAcquireSRWLockExclusive" {
                        return Ok(Some(Some(0)));
                    }
                    if held.contains(&self.cur) {
                        return Err(Stop::Finding("takes a lock to write that it already holds to read, which it would wait for forever".to_string()));
                    }
                    return Err(self.block(Wait::Lock(srw), INFINITE, None, 0, 0));
                }
                match self.locks.get(&srw) {
                    None => {
                        self.locks.insert(srw, self.cur);
                        self.lock_taken(self.cur, srw, name != "TryAcquireSRWLockExclusive")?;
                        self.choice_point();
                        (name == "TryAcquireSRWLockExclusive").then_some(1)
                    }
                    Some(&owner) if owner == self.cur => {
                        if name == "TryAcquireSRWLockExclusive" {
                            Some(0)
                        } else {
                            return Err(Stop::Finding("takes a lock it already holds, which it would wait for forever".to_string()));
                        }
                    }
                    Some(_) if name == "TryAcquireSRWLockExclusive" => Some(0),
                    Some(_) => return Err(self.block(Wait::Lock(srw), INFINITE, None, 0, 0)),
                }
            }
            "AcquireSRWLockShared" | "TryAcquireSRWLockShared" => {
                let srw = arg(0);
                let tries = name == "TryAcquireSRWLockShared";
                self.mem.load(srw, 8)?;
                match self.locks.get(&srw) {
                    Some(_) if tries => Some(0),
                    Some(&owner) if owner == self.cur => {
                        return Err(Stop::Finding("takes a lock to read that it already holds to write, which it would wait for forever".to_string()));
                    }
                    Some(_) => return Err(self.block(Wait::ReadLock(srw), INFINITE, None, 0, 0)),
                    None if !tries && self.readers.get(&srw).is_some_and(|r| r.contains(&self.cur)) => {
                        return Err(Stop::Finding("takes a lock to read that it already holds to read: with a thread waiting to write in between, both wait forever".to_string()));
                    }
                    None => {
                        self.read_lock_taken(self.cur, srw, !tries)?;
                        self.choice_point();
                        tries.then_some(1)
                    }
                }
            }
            "ReleaseSRWLockShared" => {
                let srw = arg(0);
                if !self.read_lock_released(srw) {
                    return Err(Stop::Finding("releases a lock it does not hold to read".to_string()));
                }
                self.choice_point();
                None
            }
            "InitOnceBeginInitialize" => {
                let (once, flags, pending) = (arg(0), arg(1) as u32, arg(2));
                // Setting up on several threads at once, and data kept with it, are not made here.
                if flags & !1 != 0 || arg(3) != 0 {
                    return Ok(None);
                }
                if self.mem.load(once, 8)?.0 == SET_UP {
                    if let Some(r) = &mut self.race {
                        r.acquire(self.cur, Sync::Lock(once));
                    }
                    self.mem.store(pending, 4, 0, 0xFF)?;
                    return Ok(Some(Some(1)));
                }
                if flags & 1 != 0 {
                    self.threads[self.cur].last_error = err::GEN_FAILURE;
                    return Ok(Some(Some(0)));
                }
                self.mem.load(pending, 4)?;
                match self.setups.get(&once) {
                    Some(&t) if t == self.cur => {
                        return Err(Stop::Finding("begins a one-time setup it has begun and not finished, which it would wait for forever".to_string()));
                    }
                    Some(_) => return Err(self.block(Wait::Setup { once, pending }, INFINITE, dst, 1, 1)),
                    None => {
                        self.setups.insert(once, self.cur);
                        if let Some(r) = &mut self.race {
                            r.acquire(self.cur, Sync::Lock(once));
                        }
                        self.mem.store(pending, 4, 1, 0xFF)?;
                        self.choice_point();
                        Some(1)
                    }
                }
            }
            "InitOnceComplete" => {
                let (once, flags) = (arg(0), arg(1) as u32);
                if flags & !4 != 0 || arg(2) != 0 {
                    return Ok(None);
                }
                if self.setups.get(&once) != Some(&self.cur) {
                    return Err(Stop::Finding("finishes a one-time setup it did not begin".to_string()));
                }
                self.setups.remove(&once);
                if flags & 4 == 0 {
                    self.mem.store(once, 8, SET_UP, 0xFF)?;
                }
                if let Some(r) = &mut self.race {
                    r.release(self.cur, Sync::Lock(once));
                }
                self.choice_point();
                Some(1)
            }
            "ReleaseSRWLockExclusive" => {
                let srw = arg(0);
                match self.locks.get(&srw) {
                    Some(&owner) if owner == self.cur => {
                        self.locks.remove(&srw);
                        if let Some(r) = &mut self.race {
                            r.release(self.cur, Sync::Lock(srw));
                        }
                        self.choice_point();
                    }
                    Some(&owner) => return Err(Stop::Finding(format!("releases a lock thread {} holds, not this one", self.threads[owner].id))),
                    None => return Err(Stop::Finding("releases a lock no thread holds".to_string())),
                }
                None
            }
            "SleepConditionVariableSRW" => {
                let (cv, srw, ms) = (arg(0), arg(1), arg(2) & 0xFFFF_FFFF);
                // CONDITION_VARIABLE_LOCKMODE_SHARED: the lock is held to read.
                let read = arg(3) & 1 != 0;
                let held = if read { self.readers.get(&srw).is_some_and(|r| r.contains(&self.cur)) } else { self.locks.get(&srw) == Some(&self.cur) };
                if !held {
                    let how = if read { " to read" } else { "" };
                    return Err(Stop::Finding(format!("waits on a condition variable without holding the lock it names{how}")));
                }
                self.mem.load(cv, 8)?;
                if read {
                    self.read_lock_released(srw);
                } else {
                    self.locks.remove(&srw);
                    if let Some(r) = &mut self.race {
                        r.release(self.cur, Sync::Lock(srw));
                    }
                }
                self.conds.entry(cv).or_default().push(self.cur);
                return Err(self.block(Wait::Cond { cv, srw, read }, ms, dst, 1, 0));
            }
            "WakeConditionVariable" | "WakeAllConditionVariable" => {
                self.wake(arg(0), name == "WakeAllConditionVariable");
                None
            }
            _ => return Ok(None),
        };
        Ok(Some(r))
    }

    /// A new thread, running the function at `start` with `param`.
    fn start_thread(&mut self, start: u64, param: u64) -> Result<usize, Stop> {
        let Some(code) = self.code_of(start) else {
            return Err(Stop::Finding(format!("starts a thread at address {start:#x}, which is no function of the program")));
        };
        let t = self.threads.len();
        let frame = self.new_frame(code, &[(param, 0xFF)], None);
        self.threads.push(Thread::new(t, vec![frame]));
        Ok(t)
    }

    pub(super) fn new_handle(&mut self, h: super::shims::Handle) -> u64 {
        self.next_handle += 4;
        let id = HANDLE_TAG | self.next_handle;
        self.handles.insert(id, h);
        id
    }

    /// A finding's message on another thread than the program's first says which.
    pub(super) fn on_thread(&self, message: String) -> String {
        if self.cur == 0 { message } else { format!("{message} (on thread {})", self.threads[self.cur].id) }
    }
}
