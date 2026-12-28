//! `threads` (REFERENCE.md §12; M325): races found by happens-before, cycles in the order locks are
//! taken, atomics in the order they ask for, and thread orders by seed or every one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// Run `SOURCE`'s tests under `strata-rails` with `args`: exit code, output, errors.
fn rails(name: &str, args: &[&str]) -> (i32, String, String) {
    rails_of(name, SOURCE, args)
}

fn rails_of(name: &str, source: &str, args: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("strata_rails_threads_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("t.str"), source).unwrap();
    let out = Command::new(RAILS)
        .args(args)
        .arg("t.str")
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

const SOURCE: &str = "use std.sync\nuse std.atomic\n\n\
    type Shared = {\n    count: i64 = 0,\n    m: sync.Mutex = sync.Mutex {},\n    a: sync.Mutex = sync.Mutex {},\n    b: sync.Mutex = sync.Mutex {},\n    data: i64 = 0,\n    flag: u32 = 0,\n}\n\n\
    fn bump(p: *u8) -> u32 {\n    let s = p as *Shared\n    loop i in 0..3 {\n        s.count += 1\n    }\n    return 0\n}\n\n\
    fn bump_locked(p: *u8) -> u32 {\n    let s = p as *Shared\n    loop i in 0..3 {\n        s.m.lock()\n        s.count += 1\n        s.m.unlock()\n    }\n    return 0\n}\n\n\
    fn a_then_b(p: *u8) -> u32 {\n    let s = p as *Shared\n    s.a.lock()\n    s.b.lock()\n    s.b.unlock()\n    s.a.unlock()\n    return 0\n}\n\n\
    fn b_then_a(p: *u8) -> u32 {\n    let s = p as *Shared\n    s.b.lock()\n    s.a.lock()\n    s.a.unlock()\n    s.b.unlock()\n    return 0\n}\n\n\
    fn publish_relaxed(p: *u8) -> u32 {\n    let s = p as *Shared\n    s.data = 42\n    atomic.store(&s.flag, 1 as u32, atomic.Order.Relaxed)\n    return 0\n}\n\n\
    fn publish_release(p: *u8) -> u32 {\n    let s = p as *Shared\n    s.data = 42\n    atomic.store(&s.flag, 1 as u32, atomic.Order.Release)\n    return 0\n}\n\n\
    test \"unlocked\" {\n    var s = Shared {}\n    let t1 = sync.spawn(bump, &s as *u8)\n    let t2 = sync.spawn(bump, &s as *u8)\n    t1.join()\n    t2.join()\n}\n\n\
    test \"locked\" {\n    var s = Shared {}\n    let t1 = sync.spawn(bump_locked, &s as *u8)\n    let t2 = sync.spawn(bump_locked, &s as *u8)\n    t1.join()\n    t2.join()\n    assert(s.count == 6)\n}\n\n\
    test \"both orders\" {\n    var s = Shared {}\n    let t1 = sync.spawn(a_then_b, &s as *u8)\n    t1.join()\n    let t2 = sync.spawn(b_then_a, &s as *u8)\n    t2.join()\n}\n\n\
    test \"relaxed\" {\n    var s = Shared {}\n    let t = sync.spawn(publish_relaxed, &s as *u8)\n    loop atomic.load(&s.flag, atomic.Order.Relaxed) == 0 {\n        atomic.spin_hint()\n    }\n    assert(s.data == 42)\n    t.join()\n}\n\n\
    test \"acquire\" {\n    var s = Shared {}\n    let t = sync.spawn(publish_release, &s as *u8)\n    loop atomic.load(&s.flag, atomic.Order.Acquire) == 0 {\n        atomic.spin_hint()\n    }\n    assert(s.data == 42)\n    t.join()\n}\n";

#[test]
fn races_lock_order_cycles_and_atomics_are_found_and_sound_code_is_clean() {
    let (code, _, err) = rails("all", &["--threads", "--exact", "--test"]);
    assert_eq!(code, 0, "{err}");
    // Two threads add to one count with nothing ordering them.
    assert!(err.contains("rails threads: test \"unlocked\" ... finding: the program races with thread 8: it reads byte 0 of the stack slot of `s`, which thread 8 wrote in bump (t.str:16), with nothing ordering the two (no lock, wait or atomic between them) (on thread 12)"), "{err}");
    assert!(err.contains("    replay: strata rails --threads --seed 0 --test unlocked t.str"), "{err}");
    // Under a lock, in turn and in every seed's order.
    assert!(err.contains("rails threads: test \"locked\" ... ok\n    thread orders: in turn and seeds 1 to 8, all clean"), "{err}");
    // Locks taken in both orders, by threads that never ran at once: no deadlock in this run, but
    // there would be if they did.
    assert!(err.contains("rails threads: test \"both orders\" ... finding: the program takes the lock at byte 16 of the stack slot of `s` while holding the lock at byte 24 of the stack slot of `s`, but thread 8 took them the other way round, byte 24 of the stack slot of `s` while holding byte 16 of the stack slot of `s`, in a_then_b (t.str:34): threads taking them in both orders at once wait for each other forever"), "{err}");
    // A relaxed flag orders nothing, though x86 would have: the read of the data races with its
    // write. A release and an acquire publish it.
    assert!(err.contains("rails threads: test \"relaxed\" ... finding: the program races with thread 8: it reads byte 32 of the stack slot of `s`, which thread 8 wrote in publish_relaxed (t.str:51)"), "{err}");
    assert!(err.contains("rails threads: test \"acquire\" ... ok"), "{err}");
    assert!(err.contains("rails threads: 5 tests: 2 clean, 3 with findings, 0 failed on their own, 0 not checked to the end"), "{err}");
}

#[test]
fn an_order_is_replayed_by_its_seed_and_every_order_can_be_tried() {
    let (code, _, err) = rails("seed", &["--threads", "--exact", "--seed", "5", "--test", "locked"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails threads: test \"locked\" ... ok\n    thread orders: seed 5"), "{err}");
    let (code, _, err) = rails("every", &["--threads", "--exact", "--exhaustive", "--test", "acquire"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("thread orders: every order, 8 of them, all clean"), "{err}");
    let (_, out, _) = rails("json", &["--threads", "--exact", "--json", "--test", "unlocked"]);
    assert!(out.contains("\"replay\":\"strata rails --threads --seed 0 --test unlocked t.str\",\"orders\":\"seed 0, in turn, the first tried\""), "{out}");
}

#[test]
fn std_sync_is_clean_in_every_order_tried() {
    let out = Command::new(RAILS)
        .args(["--threads", "--exact", "--seeds", "3", "--test", "sync.str"])
        .current_dir(home().join("std"))
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("rails threads: 11 tests: 11 clean, 0 with findings"), "{err}");
}

#[test]
fn a_program_that_one_order_stops_is_told_with_that_order() {
    // BUG 633: only the run in turn was told of a program, "all clean", where another order made it panic.
    let dir = std::env::temp_dir().join(format!("strata_rails_threads_stops_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let text = "use std.atomic\nuse std.sync\ntype S = { a: i64, saw: i64 }\nfn one(s: *S) -> u32 {\n    atomic.store(&s.a, 5, atomic.Order.SeqCst)\n    return 0\n}\nfn two(s: *S) -> u32 {\n    s.saw = atomic.load(&s.a, atomic.Order.SeqCst)\n    return 0\n}\nfn main() {\n    var s = S { a: 0, saw: 9 }\n    let h = sync.spawn(one, &s)\n    let i = sync.spawn(two, &s)\n    h.join()\n    i.join()\n    if s.saw == 0 { panic(\"two came first\") }\n}\n";
    fs::write(dir.join("p.str"), text).unwrap();
    let run = |flags: &[&str]| {
        let out = Command::new(RAILS).args(["--threads", "--exact"]).args(flags).arg("p.str").current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
    };
    let in_turn = run(&["--seed", "0"]);
    assert!(in_turn.contains("the program ended with exit code 0"), "{in_turn}");
    for (flags, order) in [(&["--exhaustive"][..], "thread orders: every order: found in order "), (&["--seeds", "40"][..], " clean")] {
        let err = run(flags);
        assert!(err.contains("two came first") && err.contains("the program stopped itself, with exit code 1") && err.contains(order) && !err.contains("all clean"), "{err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// What `std.sync` does with no lock hands on what was written as its locks do, and hides no race beside it.
const HANDED_ON: &str = r#"use std.atomic
use std.sync
type Box = { n: i64 = 0, sem: sync.Semaphore = sync.Semaphore {}, once: sync.Once = sync.Once {}, wg: sync.WaitGroup = sync.WaitGroup {}, got: i64 = 0 }
fn take(b: *Box) -> u32 { b.sem.acquire() assert(b.n == 5) b.n = 6 b.wg.done() return 0 }
test "a semaphore hands on what was written" {
    var b = Box {}
    b.wg.add(1)
    let t = sync.spawn(take, &b)
    b.n = 5
    b.sem.release(1)
    b.wg.wait()
    assert(b.n == 6)
    t.join()
}
fn peek(b: *Box) -> u32 { b.n = 5 b.sem.release(1) return 0 }
test "try_acquire hands on what was written" {
    var b = Box {}
    let t = sync.spawn(peek, &b)
    loop !b.sem.try_acquire() { atomic.spin_hint() }
    b.n += 1
    t.join()
    assert(b.n == 6)
}
fn setup(b: *Box) -> u32 { if b.once.begin() { b.n = 7 b.once.finish() } assert(b.n == 7) return 0 }
test "a once hands on what was written" {
    var b = Box {}
    let t = sync.spawn(setup, &b)
    let u = sync.spawn(setup, &b)
    t.join()
    u.join()
}
fn racy(b: *Box) -> u32 { b.n = 5 b.wg.done() b.got = 1 return 0 }
test "a race beside a wait group" {
    var b = Box {}
    b.wg.add(1)
    let t = sync.spawn(racy, &b)
    b.wg.wait()
    assert(b.n == 5)
    b.got = 2
    t.join()
}
type Three = { b: sync.Barrier, n: [3]i64 = [0; 3], who: i64 = 0 }
fn meet(t: *Three) -> u32 {
    let me = atomic.fetch_add(&t.who, 1, atomic.Order.SeqCst)
    t.n[me] = me + 1
    let _ = t.b.wait()
    assert(t.n[0] + t.n[1] + t.n[2] == 6)
    return 0
}
test "a barrier hands on what was written" {
    var t = Three { b: sync.Barrier.new(3) }
    let a = sync.spawn(meet, &t)
    let b = sync.spawn(meet, &t)
    let _ = meet(&t)
    a.join()
    b.join()
}
"#;

#[test]
fn what_std_sync_does_without_a_lock_hands_on_what_was_written() {
    let (_, _, err) = rails_of("handed_on", HANDED_ON, &["--threads", "--exact", "--test"]);
    for name in ["a semaphore", "try_acquire", "a once", "a barrier"] {
        assert!(err.contains(&format!("test \"{name} hands on what was written\" ... ok")), "{name}: {err}");
    }
    assert!(err.contains("test \"a race beside a wait group\" ... finding: the program races with thread 8"), "{err}");
    assert!(err.contains("5 tests: 4 clean, 1 with findings, 0 failed on their own"), "{err}");
}

/// What Windows orders by a timer that is set while another thread waits for it, by a thread the program starts
/// itself, and by a one-time setup that fails and is then another thread's.
const ORDERED: &str = r#"use std.sync
extern "kernel32.dll" {
    fn CreateWaitableTimerExW(a: u64, name: ?*u16, flags: u32, access: u32) -> u64
    fn SetWaitableTimer(h: u64, due: *i64, period: i32, call: u64, arg: u64, resume: i32) -> i32
    fn WaitForSingleObject(h: u64, ms: u32) -> u32
    fn CreateThread(a: u64, size: u64, f: extern fn(*u8) -> u32, arg: *u8, flags: u32, id: ?*u32) -> u64
    fn InitOnceBeginInitialize(o: *u64, flags: u32, pending: *i32, ctx: ?*u64) -> i32
    fn InitOnceComplete(o: *u64, flags: u32, ctx: ?*u8) -> i32
    fn Sleep(ms: u32)
}
var timer: u64 = 0
fn waits(got: *u32) -> u32 {
    got.* = WaitForSingleObject(timer, 60000)
    return 0
}
fn waits_long(got: *u32) -> u32 {
    got.* = WaitForSingleObject(timer, 0xFFFFFFFF)
    return 0
}
test "for ever" {
    timer = CreateWaitableTimerExW(0, null, 0, 0x1F0003)
    var got: u32 = 77
    let t = sync.spawn(waits_long, &got)
    Sleep(50)
    var due: i64 = -100000
    assert(SetWaitableTimer(timer, &due, 0, 0, 0, 0) != 0)
    t.join()
    assert(got == 0)
}
test "set sooner" {
    timer = CreateWaitableTimerExW(0, null, 0, 0x1F0003)
    var due: i64 = -100000000
    assert(SetWaitableTimer(timer, &due, 0, 0, 0, 0) != 0)
    var got: u32 = 77
    let t = sync.spawn(waits, &got)
    Sleep(50)
    due = -100000
    assert(SetWaitableTimer(timer, &due, 0, 0, 0, 0) != 0)
    t.join()
    assert(got == 0)
}
var said = 0
fn reads(got: *u32) -> u32 {
    got.* = WaitForSingleObject(timer, 0xFFFFFFFF)
    assert(said == 5)
    return 0
}
test "hands over" {
    timer = CreateWaitableTimerExW(0, null, 0, 0x1F0003)
    var got: u32 = 77
    let t = sync.spawn(reads, &got)
    said = 5
    var due: i64 = -100000
    assert(SetWaitableTimer(timer, &due, 0, 0, 0, 0) != 0)
    t.join()
}
test "one of two" {
    timer = CreateWaitableTimerExW(0, null, 0, 0x1F0003)
    var due: i64 = -600000000
    assert(SetWaitableTimer(timer, &due, 0, 0, 0, 0) != 0)
    assert(WaitForSingleObject(timer, 1) == 258)
    due = -100000
    assert(SetWaitableTimer(timer, &due, 0, 0, 0, 0) != 0)
    assert(WaitForSingleObject(timer, 60000) == 0)
    assert(WaitForSingleObject(timer, 0) == 258)
    assert(WaitForSingleObject(timer, 20) == 258)
}
test "stays" {
    timer = CreateWaitableTimerExW(0, null, 1, 0x1F0003)
    var due: i64 = -100000
    var a: u32 = 77
    var b: u32 = 77
    let t = sync.spawn(waits_long, &a)
    let u = sync.spawn(waits_long, &b)
    assert(SetWaitableTimer(timer, &due, 0, 0, 0, 0) != 0)
    t.join()
    u.join()
    assert(WaitForSingleObject(timer, 0) == 0)
}
var back = 0
var n = 0
extern fn own(p: *u8) -> u32 {
    assert(said == 5)
    back = 6
    return 0
}
test "own thread" {
    said = 5
    var b: u8 = 0
    let t = CreateThread(0, 0, own, &b, 0, null)
    assert(WaitForSingleObject(t, 0xFFFFFFFF) == 0)
    assert(back == 6)
}
var once: u64 = 0
fn sets_up(got: *u32) -> u32 {
    var pending: i32 = 0
    assert(InitOnceBeginInitialize(&once, 0, &pending, null) != 0)
    if pending != 0 {
        Sleep(5)
        n += 1
        assert(InitOnceComplete(&once, if n == 1 { 4 } else { 0 }, null) != 0)
    }
    got.* = pending as u32
    return 0
}
test "a setup that fails is another's to do" {
    n = 0
    once = 0
    var a: [3]u32 = [9; 3]
    let ts = [sync.spawn(sets_up, &a[0]), sync.spawn(sets_up, &a[1]), sync.spawn(sets_up, &a[2])]
    loop t in ts[..] { t.join() }
    assert(a[0] + a[1] + a[2] == 2 && n == 2)
}
"#;

/// The same of a call queued to a thread, a barrier, a setup by a function, and Windows' own threads, which only
/// the compiled engine runs.
const ORDERED_BY_CALLS: &str = r#"use std.sync
extern "kernel32.dll" {
    fn WaitForSingleObject(h: u64, ms: u32) -> u32
    fn SleepEx(ms: u32, alert: i32) -> u32
    fn GetCurrentThreadId() -> u32
    fn OpenThread(access: u32, inherit: i32, id: u32) -> u64
    fn QueueUserAPC(f: extern fn(u64), h: u64, arg: u64) -> u32
    fn CreateEventW(a: u64, manual: i32, set: i32, name: ?*u16) -> u64
    fn SetEvent(h: u64) -> i32
    fn InitializeSynchronizationBarrier(b: *u8, n: i32, spin: i32) -> i32
    fn EnterSynchronizationBarrier(b: *u8, flags: u32) -> i32
    fn InitOnceExecuteOnce(o: *u64, f: extern fn(*u64, ?*u8, ?*u64) -> i32, arg: ?*u8, ctx: ?*u64) -> i32
    fn CreateThreadpoolWork(f: extern fn(u64, *u8, u64), arg: *u8, env: u64) -> u64
    fn SubmitThreadpoolWork(w: u64)
    fn WaitForThreadpoolWorkCallbacks(w: u64, cancel: i32)
    fn CloseThreadpoolWork(w: u64)
}
var said = 0
var back = 0
var h: u64 = 0
var id: u32 = 0
extern fn told(x: u64) { back = said + 1 }
fn listens(got: *u32) -> u32 {
    id = GetCurrentThreadId()
    _ = SetEvent(h)
    got.* = SleepEx(5000, 1)
    return 0
}
test "a call queued" {
    said = 0
    h = CreateEventW(0, 0, 0, null)
    var got: u32 = 0
    let t = sync.spawn(listens, &got)
    _ = WaitForSingleObject(h, 0xFFFFFFFF)
    said = 5
    assert(QueueUserAPC(told, OpenThread(0x1FFFFF, 0, id), 0) != 0)
    t.join()
    assert(back == 6 && got == 192)
}
var bar: [8]u64 = [0; 8]
var a1 = 0
var a2 = 0
fn meets(got: *u32) -> u32 {
    a1 = 1
    _ = EnterSynchronizationBarrier(&bar as *u8, 0)
    got.* = a2 as u32
    return 0
}
test "a barrier" {
    a1 = 0
    a2 = 0
    _ = InitializeSynchronizationBarrier(&bar as *u8, 2, -1)
    var got: u32 = 0
    let t = sync.spawn(meets, &got)
    a2 = 2
    _ = EnterSynchronizationBarrier(&bar as *u8, 0)
    assert(a1 == 1)
    t.join()
    assert(got == 2)
}
var once: u64 = 0
var made = 0
extern fn makes(o: *u64, p: ?*u8, c: ?*u64) -> i32 {
    made += 1
    return 1
}
fn asks(got: *u32) -> u32 {
    _ = InitOnceExecuteOnce(&once, makes, null, null)
    got.* = made as u32
    return 0
}
test "once" {
    var a: u32 = 0
    var b: u32 = 0
    let t = sync.spawn(asks, &a)
    let u = sync.spawn(asks, &b)
    t.join()
    u.join()
    assert(a == 1 && b == 1)
}
extern fn work(i: u64, p: *u8, w: u64) {
    assert(said == 9)
    back = 10
}
test "pool" {
    said = 9
    var b: u8 = 0
    let w = CreateThreadpoolWork(work, &b, 0)
    SubmitThreadpoolWork(w)
    WaitForThreadpoolWorkCallbacks(w, 0)
    CloseThreadpoolWork(w)
    assert(back == 10)
}
"#;

/// Each says it only after the call that would have handed it over.
const SAID_TOO_LATE: &str = r#"use std.sync
extern "kernel32.dll" {
    fn CreateEventW(a: u64, manual: i32, set: i32, name: ?*u16) -> u64
    fn SetEvent(h: u64) -> i32
    fn CreateWaitableTimerExW(a: u64, name: ?*u16, flags: u32, access: u32) -> u64
    fn SetWaitableTimer(h: u64, due: *i64, period: i32, call: u64, arg: u64, resume: i32) -> i32
    fn WaitForSingleObject(h: u64, ms: u32) -> u32
    fn QueueUserAPC(f: extern fn(u64), h: u64, arg: u64) -> u32
    fn OpenThread(access: u32, inherit: i32, id: u32) -> u64
    fn GetCurrentThreadId() -> u32
    fn SleepEx(ms: u32, alert: i32) -> u32
    fn InitOnceExecuteOnce(o: *u64, f: extern fn(*u64, ?*u8, ?*u64) -> i32, arg: ?*u8, ctx: ?*u64) -> i32
    fn InitializeSynchronizationBarrier(b: *u8, n: i32, spin: i32) -> i32
    fn EnterSynchronizationBarrier(b: *u8, flags: u32) -> i32
}
var h: u64 = 0
var g: u64 = 0
var said = 0
fn reads(got: *u32) -> u32 {
    _ = WaitForSingleObject(h, 0xFFFFFFFF)
    got.* = said as u32
    return 0
}
test "said after the timer is set" {
    h = CreateWaitableTimerExW(0, null, 0, 0x1F0003)
    var got: u32 = 0
    let t = sync.spawn(reads, &got)
    var due: i64 = -10
    _ = SetWaitableTimer(h, &due, 0, 0, 0, 0)
    said = 5
    t.join()
}
var id: u32 = 0
extern fn told(x: u64) { said += 1 }
fn listens(got: *u32) -> u32 {
    id = GetCurrentThreadId()
    _ = SetEvent(h)
    got.* = SleepEx(5000, 1)
    return 0
}
test "said after the call is queued" {
    h = CreateEventW(0, 0, 0, null)
    var got: u32 = 0
    let t = sync.spawn(listens, &got)
    _ = WaitForSingleObject(h, 0xFFFFFFFF)
    _ = QueueUserAPC(told, OpenThread(0x1FFFFF, 0, id), 0)
    said = 5
    t.join()
}
var bar: [8]u64 = [0; 8]
fn meets(got: *u32) -> u32 {
    _ = EnterSynchronizationBarrier(&bar as *u8, 0)
    said = 3
    return 0
}
test "said after the barrier" {
    _ = InitializeSynchronizationBarrier(&bar as *u8, 2, -1)
    var got: u32 = 0
    let t = sync.spawn(meets, &got)
    _ = EnterSynchronizationBarrier(&bar as *u8, 0)
    said = 4
    t.join()
}
var once: u64 = 0
extern fn makes(o: *u64, p: ?*u8, c: ?*u64) -> i32 { return 1 }
fn asks(got: *u32) -> u32 {
    _ = InitOnceExecuteOnce(&once, makes, null, null)
    said += 1
    return 0
}
test "said after it is set up" {
    var a: u32 = 0
    let t = sync.spawn(asks, &a)
    let u = sync.spawn(asks, &a)
    t.join()
    u.join()
}
"#;

#[test]
fn what_windows_puts_in_order_is_no_race_and_what_comes_after_is() {
    // BUG 845, and 846 of the compiled engine.
    let run = |name: &str, text: &str, args: &[&str]| rails_of(name, text, args).2;
    for args in [&["--memory", "--exact", "--test"][..], &["--threads", "--test"], &["--threads", "--exact", "--seeds", "3", "--test"]] {
        let err = run("both", ORDERED, args);
        assert!(err.contains(" 7 tests: 7 clean"), "{args:?}: {err}");
    }
    let err = run("calls", ORDERED_BY_CALLS, &["--threads", "--test"]);
    assert!(err.contains(" 4 tests: 4 clean"), "{err}");
    let err = run("late", SAID_TOO_LATE, &["--threads", "--test"]);
    assert!(err.contains(" 4 tests: 0 clean, 4 with findings"), "{err}");
}

/// One thread says it and gives it by an atomic, another may change that atomic, a third takes it.
const BY_AN_ATOMIC: &str = r#"use std.sync
use std.atomic
extern "kernel32.dll" fn Sleep(ms: u32)
var f: i64 = 0
var said: i64 = 0
fn gives(x: *i64) -> u32 {
    said = 7
    PUT
    return 0
}
fn between(x: *i64) -> u32 {
    THEN
    return 0
}
fn takes(x: *i64) -> u32 {
    TAKE
    x.* = said
    return 0
}
test "handed on" {
    var x: i64 = 0
    let t = sync.spawn(gives, &x)
    let u = sync.spawn(between, &x)
    let v = sync.spawn(takes, &x)
    t.join()
    u.join()
    v.join()
    assert(x == 7)
}
"#;

#[test]
fn an_atomic_hands_on_what_its_order_and_the_fences_beside_it_say() {
    let add = |order: &str| format!("_ = atomic.fetch_add(&f, 1, atomic.Order.{order})");
    let taken = |order: &str| format!("loop atomic.fetch_or(&f, 0, atomic.Order.{order}) == 0 {{ atomic.spin_hint() }}");
    let fence = |order: &str| format!("atomic.fence(atomic.Order.{order})");
    let second = |by: &str| format!("loop atomic.load(&f, atomic.Order.Relaxed) != 1 {{ atomic.spin_hint() }}\n    {by}");
    let two = "loop atomic.load(&f, atomic.Order.Acquire) != 2 { atomic.spin_hint() }".to_string();
    let store = |v: i64, order: &str| format!("atomic.store(&f, {v}, atomic.Order.{order})");
    let nothing = String::new;
    // What is done, whether the compiled engine sees a race, and whether the exact one does.
    let cases = [
        (add("Release"), nothing(), taken("Acquire"), false, false),
        (add("Acquire"), nothing(), taken("Acquire"), true, true),
        // The first write of the atomic itself is a plain one, and comes before what the third reads there.
        (format!("f = 0\n    {}", store(1, "Release")), nothing(), format!("Sleep(200)\n    {}", taken("Acquire")), false, false),
        (add("Release"), nothing(), taken("Release"), true, true),
        (format!("{}\n    {}", fence("Release"), add("Relaxed")), nothing(), format!("{}\n    {}", taken("Relaxed"), fence("Acquire")), false, false),
        (format!("{}\n    {}", fence("Acquire"), add("Relaxed")), nothing(), format!("{}\n    {}", taken("Relaxed"), fence("Acquire")), true, true),
        (format!("{}\n    {}", fence("Release"), add("Relaxed")), nothing(), format!("{}\n    {}", taken("Relaxed"), fence("Release")), true, true),
        (store(1, "Release"), second(&add("Relaxed")), two.clone(), false, false),
        // BUG 848: a store in between puts another value there, and what was given with the first goes. The
        // compiled engine cannot tell which of two stores came last.
        (store(1, "Release"), second(&store(2, "Relaxed")), two.clone(), false, true),
        (store(1, "Release"), second(&store(2, "Release")), two, false, true),
    ];
    for (n, (put, then, take, compiled, exact)) in cases.iter().enumerate() {
        let text = BY_AN_ATOMIC.replace("PUT", put).replace("THEN", then).replace("TAKE", take);
        for (races, args) in [(compiled, &["--threads", "--test"][..]), (exact, &["--threads", "--exact", "--seeds", "2", "--test"])] {
            let (_, _, err) = rails_of(&format!("atomic_{n}"), &text, args);
            assert!(err.contains(if *races { "... finding: the program " } else { "... ok" }), "{args:?}, {put} / {then} / {take}: {err}");
        }
    }
}
