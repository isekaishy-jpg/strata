//! The compiled engine (REFERENCE.md §12, "Speed: two engines"; M334), checked against the exact engine on
//! the same tests: each finds a mistake where the other does, and passes what the other passes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

const TESTS: &str = "use std.mem\nuse std.vec\n\nfn poke(p: ^u8, i: i64, v: u8) {\n    p[i] = v\n}\n\nfn peek(p: ^u8, i: i64) -> u8 {\n    return p[i]\n}\n\ntest \"a sound vector\" {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    loop i in 0..100 {\n        v.push(i)\n    }\n    var sum: i64 = 0\n    loop i in 0..100 {\n        sum += v.ptr[i]\n    }\n    assert(sum == 4950)\n}\n\ntest \"a write past the end\" {\n    let p = mem.alloc_bytes(&mem.heap, 8)\n    poke(p, 8, 1)\n    mem.free_array[u8](&mem.heap, p, 8)\n}\n\ntest \"a read after the free\" {\n    let p = mem.alloc_bytes(&mem.heap, 8)\n    poke(p, 0, 1)\n    mem.free_array[u8](&mem.heap, p, 8)\n    assert(peek(p, 0) == 1)\n}\n\ntest \"a read of a byte never written\" {\n    let p = mem.alloc_bytes(&mem.heap, 8)\n    let x = peek(p, 3)\n    mem.free_array[u8](&mem.heap, p, 8)\n    assert(x == 0 || x != 0)\n}\n\ntest \"a write before the start\" {\n    let p = mem.alloc_bytes(&mem.heap, 8)\n    poke(p, -1, 1)\n    mem.free_array[u8](&mem.heap, p, 8)\n}\n\ntest \"a block freed twice\" {\n    let p = mem.alloc_bytes(&mem.heap, 8)\n    mem.free_array[u8](&mem.heap, p, 8)\n    mem.free_array[u8](&mem.heap, p, 8)\n}\n\ntest \"its own assert\" {\n    assert(1 + 1 == 3)\n}\n";

fn rails(engine: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_{}_{}", engine.len(), std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("c.str"), TESTS).unwrap();
    let out = Command::new(RAILS).args(["--memory"]).args(engine).args(["--test", "c.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

/// Each test's result word: `ok`, `finding` or `failed`.
fn results(report: &str) -> Vec<(String, String)> {
    report
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("rails memory: test \"")?;
            let (name, after) = rest.split_once("\" ... ")?;
            Some((name.to_string(), after.split([':', ' ']).next().unwrap_or("").to_string()))
        })
        .collect()
}

#[test]
fn the_compiled_engine_finds_what_the_exact_one_finds() {
    let compiled = rails(&[]);
    let exact = rails(&["--exact"]);
    assert_eq!(results(&compiled), results(&exact), "--- compiled:\n{compiled}\n--- exact:\n{exact}");
    let want = [
        "rails memory: test \"a sound vector\" ... ok",
        "rails memory: test \"a write past the end\" ... finding: the program writes byte 8 of a heap block of 8 bytes, past its end",
        "rails memory: test \"a read after the free\" ... finding: the program reads byte 0 of a heap block of 8 bytes after it was freed",
        "rails memory: test \"a read of a byte never written\" ... finding: the program reads byte 3 of a heap block of 8 bytes before it was written",
        "rails memory: test \"a write before the start\" ... finding: the program writes byte -1 of a heap block of 8 bytes, before its start",
        "rails memory: test \"a block freed twice\" ... finding: the program frees a heap block of 8 bytes a second time",
        // BUG 263: a test that fails is named by what it said, not by a frame of its stack.
        "rails memory: test \"its own assert\" ... failed: c.str:58: assert(1 + 1 == 3) failed",
    ];
    for w in want {
        assert!(compiled.contains(w), "missing: {w}\n--- got:\n{compiled}");
    }
}

#[test]
fn freed_memory_is_used_again_so_a_long_test_stays_within_its_limit() {
    // BUG 264: 300 000 blocks of 4 KiB made and freed one at a time, 1.2 GB in all, each held
    // alone: under a limit of 1 GB the heap must give freed memory back for reuse.
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_churn_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("churn.str"),
        "use std.mem\n\ntest \"blocks made and given back\" {\n    var sum: i64 = 0\n    loop i in 0..300000 {\n        let p = mem.alloc_bytes(&mem.heap, 4096)\n        p[0] = 1\n        sum += p[0] as i64\n        mem.free_array[u8](&mem.heap, p, 4096)\n    }\n    assert(sum == 300000)\n}\n",
    )
    .unwrap();
    let out = Command::new(RAILS).args(["--memory", "--max-memory", "1", "--test", "churn.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("rails memory: 1 test: 1 clean"), "{err}");
}

const RACES: &str = "use std.atomic\nuse std.mem\nuse std.sync\n\ntype Shared = {\n    m: sync.Mutex = sync.Mutex {},\n    n: i64 = 0,\n    flag: u32 = 0,\n    data: i64 = 0,\n}\n\nvar counter: i64 = 0\n\nfn bump_unlocked(p: *u8) -> u32 {\n    let s = p as *Shared\n    loop i in 0..1000 {\n        s.n += 1\n    }\n    return 0\n}\n\nfn bump_locked(p: *u8) -> u32 {\n    let s = p as *Shared\n    loop i in 0..1000 {\n        s.m.lock()\n        s.n += 1\n        s.m.unlock()\n    }\n    return 0\n}\n\nfn bump_global(p: *u8) -> u32 {\n    loop i in 0..1000 {\n        counter += 1\n    }\n    return 0\n}\n\nfn publish(p: *u8) -> u32 {\n    let s = p as *Shared\n    s.data = 42\n    atomic.store(&s.flag, 1 as u32, atomic.Order.Release)\n    return 0\n}\n\nfn publish_relaxed(p: *u8) -> u32 {\n    let s = p as *Shared\n    s.data = 42\n    atomic.store(&s.flag, 1 as u32, atomic.Order.Relaxed)\n    return 0\n}\n\nfn heap_shared() -> *Shared {\n    let s = mem.alloc_bytes(&mem.heap, sizeof(Shared)) as *Shared\n    s.* = Shared {}\n    return s\n}\n\ntest \"two threads add without a lock\" {\n    let s = heap_shared()\n    let a = sync.spawn(bump_unlocked, s as *u8)\n    let b = sync.spawn(bump_unlocked, s as *u8)\n    a.join()\n    b.join()\n    mem.free_array[u8](&mem.heap, s as ^u8, sizeof(Shared))\n}\n\ntest \"two threads add under a lock\" {\n    let s = heap_shared()\n    let a = sync.spawn(bump_locked, s as *u8)\n    let b = sync.spawn(bump_locked, s as *u8)\n    a.join()\n    b.join()\n    assert(s.n == 2000)\n    mem.free_array[u8](&mem.heap, s as ^u8, sizeof(Shared))\n}\n\ntest \"two threads add to a global without a lock\" {\n    var unused: u8 = 0\n    let a = sync.spawn(bump_global, &unused)\n    let b = sync.spawn(bump_global, &unused)\n    a.join()\n    b.join()\n}\n\ntest \"data published by a release store and read after an acquire\" {\n    let s = heap_shared()\n    let t = sync.spawn(publish, s as *u8)\n    loop atomic.load(&s.flag, atomic.Order.Acquire) == 0 {\n        atomic.spin_hint()\n    }\n    assert(s.data == 42)\n    t.join()\n    mem.free_array[u8](&mem.heap, s as ^u8, sizeof(Shared))\n}\n\ntest \"data published by a relaxed store is not published\" {\n    let s = heap_shared()\n    let t = sync.spawn(publish_relaxed, s as *u8)\n    loop atomic.load(&s.flag, atomic.Order.Acquire) == 0 {\n        atomic.spin_hint()\n    }\n    assert(s.data == 42)\n    t.join()\n    mem.free_array[u8](&mem.heap, s as ^u8, sizeof(Shared))\n}\n\ntest \"what a thread wrote is read after it is joined\" {\n    let s = heap_shared()\n    let t = sync.spawn(publish, s as *u8)\n    t.join()\n    assert(s.data == 42)\n    mem.free_array[u8](&mem.heap, s as ^u8, sizeof(Shared))\n}\n";

fn threads(engine: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_races_{}_{}", engine.len(), std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("r.str"), RACES).unwrap();
    let out = Command::new(RAILS).args(["--threads"]).args(engine).args(["--test", "r.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

#[test]
fn the_compiled_engine_finds_the_races_the_exact_one_finds() {
    // M339: races on the heap and on a module-level variable, and data a relaxed store does not
    // publish, are found by both engines; a lock, a release store read by an acquire load, and a
    // join each order what they should, and both pass them.
    let compiled = threads(&[]);
    let exact = threads(&["--exact"]);
    let word = |report: &str| -> Vec<(String, String)> {
        report
            .lines()
            .filter_map(|l| {
                let rest = l.strip_prefix("rails threads: test \"")?;
                let (name, after) = rest.split_once("\" ... ")?;
                Some((name.to_string(), after.split([':', ' ']).next().unwrap_or("").to_string()))
            })
            .collect()
    };
    assert_eq!(word(&compiled), word(&exact), "--- compiled:\n{compiled}\n--- exact:\n{exact}");
    assert!(compiled.contains("rails threads: 6 tests: 3 clean, 3 with findings"), "{compiled}");
    assert!(compiled.contains("finding: the program reads memory that thread 1 wrote, with nothing ordering the two: a race"), "{compiled}");
}

#[test]
fn many_atomics_each_order_what_they_publish() {
    // BUG 267: a ring of 10 000 slots, each published by a release store of its own atomic and
    // read after an acquire load of it, is sound however many there are.
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_slots_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("s.str"), "use std.atomic\nuse std.mem\nuse std.sync\n\n// A ring of slots, each published by its own sequence number: a release store after the slot's\n// data is written, an acquire load before it is read. Correctly ordered, whatever the slot count.\ntype Ring = { n: i64, seq: ^u32, data: ^i64 }\n\nfn producer(p: *u8) -> u32 {\n    let r = p as *Ring\n    loop i in 0..r.n {\n        r.data[i] = i * 3\n        atomic.store(&r.seq[i], 1 as u32, atomic.Order.Release)\n    }\n    return 0\n}\n\nfn run(n: i64) {\n    var r = Ring { n: n, seq: mem.alloc_array[u32](&mem.heap, n), data: mem.alloc_array[i64](&mem.heap, n) }\n    loop i in 0..n {\n        r.seq[i] = 0\n    }\n    let t = sync.spawn(producer, (&r) as *u8)\n    loop i in 0..n {\n        loop atomic.load(&r.seq[i], atomic.Order.Acquire) == 0 {\n            atomic.spin_hint()\n        }\n        assert(r.data[i] == i * 3)\n    }\n    t.join()\n    mem.free_array[u32](&mem.heap, r.seq, n)\n    mem.free_array[i64](&mem.heap, r.data, n)\n}\n\ntest \"a ring of 1000 slots, each published by its own atomic\" {\n    run(1000)\n}\n\ntest \"a ring of 10000 slots, each published by its own atomic\" {\n    run(10000)\n}\n").unwrap();
    let out = Command::new(RAILS).args(["--threads", "--test", "s.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("rails threads: 2 tests: 2 clean"), "{err}");
}

#[test]
fn threads_keeps_the_memory_checks_of_a_file_that_does_not_load_sync() {
    // BUG 358: `threads` is `memory` with threads, and runs in its place. The pass looked for a
    // function of rails' `sync` and, in a program that does not load `std.sync`, left before any
    // function had its checks: a read after a free was "clean". `TESTS` loads `mem` and `vec` only.
    assert!(!TESTS.contains("std.sync"));
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_nosync_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("c.str"), TESTS).unwrap();
    let out = Command::new(RAILS).args(["--threads", "--test", "c.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    let report = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    let want = [
        "rails threads: test \"a sound vector\" ... ok",
        "rails threads: test \"a write past the end\" ... finding: the program writes byte 8 of a heap block of 8 bytes, past its end",
        "rails threads: test \"a read after the free\" ... finding: the program reads byte 0 of a heap block of 8 bytes after it was freed",
        "rails threads: test \"a read of a byte never written\" ... finding: the program reads byte 3 of a heap block of 8 bytes before it was written",
        "rails threads: test \"a write before the start\" ... finding: the program writes byte -1 of a heap block of 8 bytes, before its start",
    ];
    for w in want {
        assert!(report.contains(w), "missing: {w}\n--- got:\n{report}");
    }
}

#[test]
fn the_compiled_engine_says_what_was_never_freed_and_deny_findings_ends_with_3() {
    // BUG 356: `memory` left leaks to the exact engine, so a program that made a block and
    // ended was reported clean. BUG 357: nothing made the exit code say that something was
    // found.
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_leak_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("leak.str"), "use std.mem\nuse std.io\n\nfn main() {\n    let p = mem.heap_alloc(100)\n    p[0] = 1\n    let q = mem.heap_alloc(24)\n    q[0] = 2\n    mem.heap_free(q)\n    io.println(\"done\")\n}\n").unwrap();
    fs::write(
        dir.join("t.str"),
        "use std.mem\nuse std.vec\n\ntest \"leaks a vec\" {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(1)\n    assert(v.len == 1)\n}\n\ntest \"frees it\" {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    v.push(1)\n}\n\nfn main() {}\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(RAILS).args(args).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"))
    };
    let (code, report) = run(&["--memory", "leak.str"]);
    assert_eq!(code, Some(0), "{report}");
    // Counted, at no cost to a run; the replay, on the exact engine, says where it was made.
    assert!(report.contains("rails memory: finding: a heap block of 100 bytes was never freed; the replay says where it was made"), "{report}");
    assert!(report.contains("replay: strata rails --memory --exact leak.str"), "{report}");
    assert!(!report.contains("24 bytes"), "{report}");
    // The same from the exact engine, whose replay names it.
    let (_, exact) = run(&["--memory", "--exact", "leak.str"]);
    assert!(exact.contains("a heap block of 100 bytes was never freed") && exact.contains("replay: strata rails --memory --exact leak.str"), "{exact}");
    let (code, report) = run(&["--memory", "--test", "t.str"]);
    assert_eq!(code, Some(0), "{report}");
    assert!(report.contains("test \"leaks a vec\" ... passed, with findings") && report.contains("was never freed; the replay says where it was made"), "{report}");
    assert!(report.contains("replay: strata rails --memory --exact --test \"leaks a vec\" t.str"), "{report}");
    assert!(report.contains("test \"frees it\" ... ok"), "{report}");
    // With `--deny-findings`, 3 where something was found and 0 where nothing was.
    assert_eq!(run(&["--memory", "leak.str", "--deny-findings"]).0, Some(3));
    assert_eq!(run(&["--memory", "--test", "t.str", "--deny-findings"]).0, Some(3));
    fs::write(dir.join("clean.str"), "use std.io\n\nfn main() {\n    io.println(\"clean\")\n}\n").unwrap();
    let (code, report) = run(&["--memory", "clean.str", "--deny-findings"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "{report}");
}

#[test]
fn a_thread_never_joined_is_what_is_found_and_not_a_block_of_rails_own() {
    // BUG 401: `main` returned before the thread began, and the block rails starts a thread with
    // was told as the program's leak.
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_unjoined_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = |join: &str| format!("use std.sync\n\nvar count: i64 = 0\n\nfn work(p: *i64) -> u32 {{\n    p.* += 1\n    return 0\n}}\n\nup fn main() -> i64 {{\n    let t = sync.spawn(work, &count)\n    {join}\n    return 0\n}}\n");
    fs::write(dir.join("left.str"), source("let _ = t")).unwrap();
    fs::write(dir.join("joined.str"), source("t.join()")).unwrap();
    for engine in [&["--threads"][..], &["--threads", "--exact"]] {
        let run = |file: &str| {
            let out = Command::new(RAILS).args(engine).arg(file).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
            String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
        };
        let left = run("left.str");
        assert!(left.contains("finding: the program returns from `main` without joining 1 thread it started"), "{left}");
        assert!(!left.contains("never freed"), "{left}");
        let joined = run("joined.str");
        assert!(!joined.contains("finding") && joined.contains("exit code 0"), "{joined}");
    }
    let _ = fs::remove_dir_all(&dir);
}
