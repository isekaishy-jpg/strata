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
