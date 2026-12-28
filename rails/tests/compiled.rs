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
fn what_testing_alloc_gives_is_checked_as_the_heap_s_own() {
    // BUG 646: it holds freed blocks back and keeps a header before each, and rails took both for memory
    // in use.
    let dir = std::env::temp_dir().join(format!("strata_rails_testing_alloc_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let text = TESTS.replace("use std.vec\n", "use std.testing\nuse std.vec\n").replace("&mem.heap", "&testing.alloc");
    assert!(text.contains("&testing.alloc"));
    fs::write(dir.join("t.str"), text).unwrap();
    for engine in [&["--memory"][..], &["--memory", "--exact"], &["--threads"], &["--native"]] {
        let out = Command::new(RAILS).args(engine).args(["--test", "t.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert!(err.contains("test \"a sound vector\" ... ok"), "{engine:?}: {err}");
        assert!(err.contains("test \"a read after the free\" ... finding: the program reads"), "{engine:?}: {err}");
        assert!(err.contains("test \"a block freed twice\" ... finding: the program frees"), "{engine:?}: {err}");
        // `native` has a guard page after a block, whose size is rounded up to its alignment, and nothing
        // before it.
        if engine[0] != "--native" {
            assert!(err.contains("test \"a write past the end\" ... finding: the program writes"), "{engine:?}: {err}");
            assert!(err.contains("test \"a write before the start\" ... finding: the program writes"), "{engine:?}: {err}");
            assert!(err.contains("test \"a read of a byte never written\" ... finding: the program "), "{engine:?}: {err}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_step_past_the_end_of_what_an_arena_gives_is_found() {
    // BUG 648: the next allocation begins there, or what the size was rounded up by.
    let dir = std::env::temp_dir().join(format!("strata_rails_arena_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut text = "use std.mem\n\nfn poke(p: ^u8, i: i64) { p[i] = 1 }\n".to_string();
    for (name, arena) in [("heap", "mem.Arena.new(&mem.heap)"), ("pages", "mem.Arena.pages(65536)")] {
        for at in [39, 40, 47] {
            text += &format!("\ntest \"{name} {at}\" {{\n    var a = {arena}\n    defer a.destroy()\n    let p = mem.alloc_bytes(&a, 40)\n    let q = mem.alloc_bytes(&a, 40)\n    poke(q, 0)\n    poke(p, {at})\n}}\n");
        }
    }
    fs::write(dir.join("a.str"), text).unwrap();
    for engine in [&["--memory"][..], &["--memory", "--exact"], &["--threads"]] {
        let out = Command::new(RAILS).args(engine).args(["--test", "a.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        for name in ["heap", "pages"] {
            assert!(err.contains(&format!("test \"{name} 39\" ... ok")), "{engine:?}: {err}");
            for at in [40, 47] {
                assert!(err.contains(&format!("test \"{name} {at}\" ... finding: the program writes")), "{engine:?}: {err}");
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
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
    fs::write(dir.join("leak.str"), "use std.mem\nuse std.io\n\nfn main() {\n    let p = mem.alloc_bytes(&mem.heap, 100)\n    p[0] = 1\n    let q = mem.alloc_bytes(&mem.heap, 24)\n    q[0] = 2\n    mem.free_array(&mem.heap, q, 24)\n    io.println(\"done\")\n}\n").unwrap();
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
fn an_arena_asks_for_its_blocks_what_it_was_made_over() {
    // BUG 565: an arena in an arena took blocks of its own from the heap, told as leaks though the outer one
    // gives all of it back; and one over a buffer had more than the buffer holds.
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_arenas_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let test = |body: &str| format!("use std.mem\nuse std.testing\n\ntest \"arenas\" {{\n{body}}}\n");
    let nested = "    var a = mem.Arena.new(&testing.alloc)\n    defer a.destroy()\n    var t = mem.Arena.new(&a)\n    loop i in 1..40 {\n        let b = mem.alloc_bytes(&t, i * 100)\n        b[0] = 1\n        b[i * 100 - 1] = 2\n        if i == 20 { t.reset() }\n    }\n";
    let small = "    var room: [8192]u8 = [0; 8192]\n    var few = mem.FixedArena.new(room[..])\n    var t = mem.Arena.new(&few)\n    assert(t.alloc(4000, 8) != null)\n    assert(t.alloc(8000, 8) == null)\n    t.destroy()\n    assert(few.offset == 0)\n";
    let left = "    var a = mem.Arena.new(&mem.heap)\n    var t = mem.Arena.new(&a)\n    let b = mem.alloc_bytes(&t, 10)\n    b[0] = 1\n";
    let late = "    var a = mem.Arena.new(&mem.heap)\n    var t = mem.Arena.new(&a)\n    let b = mem.alloc_bytes(&t, 10)\n    a.destroy()\n    b[0] = 1\n";
    let past = |made: &str| format!("    var a = {made}\n    defer a.destroy()\n    let b = mem.alloc_bytes(&a, 48)\n    b[48] = 1\n");
    for (name, body, said) in [
        ("nested", nested.to_string(), None),
        ("small", small.to_string(), None),
        ("left", left.to_string(), Some("was never freed")),
        ("late", late.to_string(), Some("finding:")),
        ("past_heap", past("mem.Arena.new(&mem.heap)"), Some("finding:")),
        ("past_pages", past("mem.Arena.pages(4096)"), Some("finding:")),
    ] {
        fs::write(dir.join("t.str"), test(&body)).unwrap();
        let out = Command::new(RAILS).args(["--memory", "--test", "t.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let report = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        match said {
            None => assert!(!report.contains("finding:") && report.contains("test \"arenas\" ... ok"), "{name}: {report}"),
            Some(what) => assert!(report.contains(what), "{name}: {report}"),
        }
    }
    let _ = fs::remove_dir_all(&dir);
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

/// `text` run as a program by rails with `flags`, given `input`: its output, and its errors with the report.
fn program(name: &str, text: &str, flags: &[&str], input: &str) -> (String, String) {
    // A folder of its own each time: tests run side by side, and two may give one name.
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let nth = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("strata_rails_program_{name}_{}_{nth}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.str"), text).unwrap();
    let mut child = Command::new(RAILS)
        .args(flags)
        .arg("p.str")
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    (text(&out.stdout), text(&out.stderr))
}

/// Whether a race is said to be found, in the words of either engine.
fn a_race(err: &str) -> bool {
    err.contains("with nothing ordering the two: a race") || err.contains("finding: the program races with thread")
}

#[test]
fn what_rails_runs_ends_with_it() {
    // BUG 691: the program counts in a file for as long as it runs.
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_ends_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("s.str"), "use std.fs\nuse std.time\nfn main() {\n    loop _i in 0..600 {\n        _ = fs.append_file(\"beat.txt\", \"x\") catch 0\n        time.sleep_ms(100)\n    }\n}\n").unwrap();
    let mut child = Command::new(RAILS).args(["--threads", "s.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    let beats = || fs::metadata(dir.join("beat.txt")).map_or(0, |m| m.len());
    let since = std::time::Instant::now();
    while beats() < 3 && since.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let up = beats();
    child.kill().unwrap();
    child.wait().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let then = beats();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let now = beats();
    let _ = fs::remove_dir_all(&dir);
    assert!(up >= 3, "the program never ran");
    assert_eq!(then, now, "the program goes on without rails");
}

#[test]
fn what_an_arena_gives_back_is_gone_and_its_memory_is_used_as_ever() {
    // BUG 692: the first two are right, and the others use what the arena has taken back, or step past
    // the end of what it gave after that.
    let dir = std::env::temp_dir().join(format!("strata_rails_arena_back_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let programs = [
        ("frames", "use std.mem\nuse std.io\nuse std.fmt\nfn main() -> i64 {\n    var bytes: [16384]u8 = [0; 16384]\n    var fixed = mem.FixedArena.new(bytes[..])\n    var a = mem.Arena.new(&fixed)\n    loop i in 0..1000 {\n        a.reset()\n        let x = mem.try_alloc_bytes(&a, 100)\n        let y = mem.try_alloc_bytes(&a, 37)\n        if x == null || y == null { fmt.println(\"out of memory in frame {}\", i)\n            return 1 }\n        x[0] = 1\n        y[36] = 2\n    }\n    io.println(\"all frames\")\n    return 0\n}\n", "all frames"),
        ("behind", "use std.mem\nuse std.fmt\nfn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    let x = mem.alloc_bytes(&a, 200)\n    x[0] = 9\n    if !a.resize(x, 200, 5, 8) { return 1 }\n    let y = a.alloc(16, 64)\n    if y == null { return 2 }\n    a.free(y, 16, 64)\n    fmt.println(\"{}\", x[0])\n    a.destroy()\n    return 0\n}\n", "9"),
        ("reset", "use std.mem\nuse std.fmt\nfn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    let x = mem.alloc_bytes(&a, 100)\n    x[5] = 7\n    a.reset()\n    let v = x[5]\n    a.destroy()\n    fmt.println(\"{}\", v)\n    return 0\n}\n", "reads"),
        ("last", "use std.mem\nuse std.fmt\nfn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    let x = mem.alloc_bytes(&a, 100)\n    x[5] = 7\n    a.free(x, 100, 8)\n    fmt.println(\"{}\", x[5])\n    a.destroy()\n    return 0\n}\n", "reads"),
        ("past", "use std.mem\nuse std.fmt\nfn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    let big = mem.alloc_bytes(&a, 4000)\n    big[0] = 1\n    a.reset()\n    let x = mem.alloc_bytes(&a, 10)\n    x[12] = 7\n    a.destroy()\n    return 0\n}\n", "writes"),
    ];
    for (name, text, want) in programs {
        fs::write(dir.join(format!("{name}.str")), text).unwrap();
        for engine in [&["--memory"][..], &["--memory", "--exact"], &["--native"], &["--threads"]] {
            let out = Command::new(RAILS).args(engine).arg(format!("{name}.str")).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
            let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if matches!(name, "frames" | "behind") {
                assert!(said == want && out.status.success() && !err.contains("finding"), "{name} {engine:?}: {said} {err}");
            } else if name != "past" || engine != ["--native"] {
                // A guard page stands only where a page ends: `native` knows an end to 16 bytes.
                assert!(err.contains(&format!("finding: the program {want}")), "{name} {engine:?}: {err}");
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 715: a function whose last call is the mistake is in the stack; and BUGS 716 and 717: a program whose
/// last calls go round 300,000 times has room for them, as it has without rails.
#[test]
fn a_last_call_is_in_the_stack_and_a_ring_of_them_has_room() {
    let dir = std::env::temp_dir().join(format!("strata_rails_last_calls_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let twice = "use std.mem\n\nfn close(p: ^u8) {\n    mem.heap.free(p, 64, 8)\n}\nvar CLOSE: fn(^u8) = close\nfn main() {\n    let got = mem.heap.alloc(64, 8)\n    if got == null { return }\n    CLOSE(got)\n    CLOSE(got)\n}\n";
    let ring = "use std.io\nsnode parity {\n    fn even(n: i64) -> i64 {\n        if n == 0 { return 7 }\n        return odd(n - 1)\n    }\n    fn odd(n: i64) -> i64 {\n        if n == 0 { return 5 }\n        return even(n - 1)\n    }\n}\nvar EVEN: fn(i64) -> i64 = even\nfn main() { io.println_i64(EVEN(300001)) }\n";
    for (name, text) in [("twice", twice), ("ring", ring)] {
        fs::write(dir.join(format!("{name}.str")), text).unwrap();
        for engine in [&["--memory"][..], &["--native"], &["--threads"], &["--memory", "--exact"]] {
            let out = Command::new(RAILS).args(engine).arg(format!("{name}.str")).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
            if name == "twice" {
                let places = err.replace("close (twice.str:4)", "twice.str:4").replace("main (twice.str:11)", "twice.str:11");
                assert!(err.contains("a second time") && places.contains("    in twice.str:4\n    in twice.str:11\n"), "{engine:?}: {err}");
            } else {
                assert!(String::from_utf8_lossy(&out.stdout).trim() == "5" && err.contains("exit code 0"), "{engine:?}: {err}");
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 730: bytes moved onto their own memory further on were each said to be written, or not, as the first
/// of them was.
#[test]
fn bytes_moved_onto_themselves_keep_what_is_known_of_each() {
    let text = "use std.mem\n\nfn made() -> ^u8 {\n    let got = mem.heap.alloc(64, 16)\n    let p = match got { null => panic(\"none\"), v => v }\n    // Byte 0 is never written, nor what comes after 39.\n    loop i in 1..40 { p[i] = i as u8 }\n    return p\n}\n\ntest \"written\" {\n    let p = made()\n    defer mem.heap.free(p, 64, 16)\n    mem.move_bytes(^p[1], p, 40)\n    loop i in 2..41 { assert(p[i] == (i - 1) as u8) }\n    mem.move_bytes(^p[1], ^p[2], 30)\n    loop i in 1..31 { assert(p[i] == i as u8) }\n}\n\ntest \"not written\" {\n    let p = made()\n    defer mem.heap.free(p, 64, 16)\n    mem.move_bytes(^p[1], p, 40)\n    assert(p[1] == 0 || p[1] != 0)\n}\n";
    for check in ["--memory", "--threads"] {
        let (_, err) = program("moved", text, &[check, "--test"], "");
        assert!(err.contains("test \"written\" ... ok") && err.contains("test \"not written\" ... finding: the program reads byte 1 of a heap block of 64 bytes before it was written"), "{check}: {err}");
    }
}

/// BUG 690: what a function gives the threads it starts is most often a local of its own.
const ON_THE_STACK: &str = r#"use std.sync
use std.atomic

type G = { a: i64, flag: u32, m: sync.Mutex }

fn plain(g: *G) -> u32 {
    g.a += 1
    return 0
}

fn locked(g: *G) -> u32 {
    g.m.lock()
    g.a += 1
    g.m.unlock()
    return 0
}

fn two(work: fn(*G) -> u32) {
    var g = G { a: 0, flag: 0, m: sync.Mutex {} }
    let p = sync.spawn(work, &g)
    let q = sync.spawn(work, &g)
    p.join()
    q.join()
    assert(g.a > 0)
}

fn fill(a: []i64, from: i64) -> i64 {
    loop i in 0..a.len { a[i] = from + i }
    var odd: i64 = 0
    loop v in a { odd += v & 1 }
    return odd
}

// Says it is at its end by a relaxed store, which orders nothing.
fn own(g: *G) -> u32 {
    var a: [512]i64 = [0; 512]
    let odd = fill(a[..], g.a)
    _ = atomic.fetch_add(&g.flag, odd as u32, atomic.Order.Relaxed)
    return 0
}

test "a local two threads add to" {
    two(plain)
}

test "a local two threads add to with a lock held" {
    two(locked)
}

test "a thread where an ended one had its stack" {
    var g = G { a: 0, flag: 0, m: sync.Mutex {} }
    var ts: [40]sync.Thread = [sync.Thread { handle: null }; 40]
    loop i in 0..40 {
        ts[i] = sync.spawn(own, &g)
        // Ended, and not joined: nothing says that what it did comes first.
        loop _i in 0..200000 {
            if atomic.load(&g.flag, atomic.Order.Relaxed) == ((i + 1) * 256) as u32 { break }
            atomic.spin_hint()
        }
        loop _i in 0..20000 { atomic.spin_hint() }
    }
    loop i in 0..40 { ts[i].join() }
}

test "frames used again by the thread they are of" {
    loop _i in 0..20 { two(locked) }
    var g = G { a: 0, flag: 0, m: sync.Mutex {} }
    assert(own(&g) == 0)
}
"#;

#[test]
fn a_race_on_a_local_is_found() {
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_stack_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("s.str"), ON_THE_STACK).unwrap();
    let out = Command::new(RAILS).args(["--threads", "--test", "s.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("\"a local two threads add to\" ... finding: ") && a_race(&err), "{err}");
    assert!(err.contains("rails threads: 4 tests: 3 clean, 1 with findings"), "{err}");
}

/// BUG 756: two threads that come to one number at the same moment, each before the other is known there.
const AT_ONCE: &str = r#"use std.atomic
use std.sync

type Both = { ready: i64, at: i64 }

fn go(both: *Both) -> u32 {
    let _ = atomic.fetch_add(&both.ready, 1, atomic.Order.Relaxed)
    loop atomic.load(&both.ready, atomic.Order.Relaxed) < 2 {}
    both.at = 7
    return 0
}

up fn main() {
    var both = Both { ready: 0, at: 0 }
    let a = sync.spawn(go, &both)
    let b = sync.spawn(go, &both)
    a.join()
    b.join()
}
"#;

#[test]
fn a_race_of_two_threads_at_the_same_moment_is_found() {
    // Two in five were missed.
    for k in 0..25 {
        let (_, err) = program("same_moment", AT_ONCE, &["--threads"], "");
        assert!(a_race(&err), "{k}: {err}");
    }
}

/// BUG 757: a block read by one thread and freed by another, the one before the other by chance alone.
const FREED: &str = r#"use std.atomic
use std.mem
use std.sync

type Both = { p: *i64, m: sync.Mutex, read: i64, refs: i64 }

fn reads(both: *Both) -> u32 {
    let v = both.p.*
    atomic.store(&both.read, 1 + (v & 0), atomic.Order.Relaxed)
    return 0
}

fn frees(both: *Both) -> u32 {
    loop atomic.load(&both.read, atomic.Order.Relaxed) == 0 {}
    mem.destroy(&mem.heap, both.p)
    return 0
}

// The last of the two frees what the lock in it has kept.
fn counted(both: *Both) -> u32 {
    both.m.lock()
    both.read += 1
    both.m.unlock()
    if atomic.fetch_sub(&both.refs, 1, atomic.Order.AcqRel) == 1 { mem.destroy(&mem.heap, both) }
    return 0
}

test "by chance" {
    let p = mem.create[i64](&mem.heap)
    p.* = 5
    var both = Both { p: p, m: sync.Mutex {}, read: 0, refs: 2 }
    let a = sync.spawn(reads, &both)
    let b = sync.spawn(frees, &both)
    a.join()
    b.join()
}

test "by a count" {
    var n: i64 = 0
    let both = mem.create[Both](&mem.heap)
    both.* = Both { p: &n, m: sync.Mutex {}, read: 0, refs: 2 }
    let a = sync.spawn(counted, both)
    let b = sync.spawn(counted, both)
    a.join()
    b.join()
}
"#;

#[test]
fn a_block_freed_beside_another_thread_s_access_is_a_race() {
    let dir = std::env::temp_dir().join(format!("strata_rails_compiled_freed_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("f.str"), FREED).unwrap();
    for flags in [&["--threads"][..], &["--threads", "--exact", "--seeds", "2"]] {
        let out = Command::new(RAILS).args(flags).args(["--test", "f.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert!(err.contains("\"by chance\" ... finding: ") && err.contains("frees ") && err.contains("nothing ordering the two"), "{flags:?}: {err}");
        assert!(err.contains("rails threads: 2 tests: 1 clean, 1 with findings"), "{flags:?}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 760: two threads that write one block, each through Windows' own copying.
const COPIED: &str = r#"use std.mem
use std.sync
use std.atomic

extern "kernel32.dll" fn RtlMoveMemory(dst: ^u8, src: ^u8, n: u64)

type Both = { p: ^u8, q: ^u8, ready: i64 }

fn copies(b: *Both) -> u32 {
    let _ = atomic.fetch_add(&b.ready, 1, atomic.Order.Relaxed)
    loop atomic.load(&b.ready, atomic.Order.Relaxed) < 2 {}
    RtlMoveMemory(b.p, b.q, 64)
    return 0
}

up fn main() {
    let p = mem.alloc_bytes(&mem.heap, 64)
    let q = mem.alloc_bytes(&mem.heap, 64)
    mem.zero_bytes(q, 64)
    var b = Both { p: p, q: q, ready: 0 }
    let t = sync.spawn(copies, &b)
    let u = sync.spawn(copies, &b)
    t.join()
    u.join()
    mem.free_array(&mem.heap, p, 64)
    mem.free_array(&mem.heap, q, 64)
}
"#;

#[test]
fn a_race_of_copies_windows_makes_is_found() {
    for flags in [&["--threads"][..], &["--threads", "--exact", "--seeds", "1"]] {
        let (_, err) = program("copied", COPIED, flags, "");
        assert!(err.contains("finding: ") && err.contains("nothing ordering the two"), "{flags:?}: {err}");
    }
}

/// BUG 761: what one thread wrote and another reads after an event waited for among several, after what came
/// through a completion port, and after what came through a pipe; and written after the event was set.
const AMONG_SEVERAL: &str = r#"use std.mem
use std.sync

extern "kernel32.dll" fn CreateEventW(a: ?*u8, manual: i32, on: i32, name: ?*u16) -> ?*u8
extern "kernel32.dll" fn SetEvent(h: ?*u8) -> i32
extern "kernel32.dll" fn CloseHandle(h: ?*u8) -> i32
extern "kernel32.dll" fn WaitForMultipleObjects(n: u32, hs: ^?*u8, all: i32, ms: u32) -> u32

type Both = { e: ?*u8, n: i64 }

fn sets(b: *Both) -> u32 {
    b.n = 5
    let _ = SetEvent(b.e)
    return 0
}

up fn main() -> i64 {
    let e = CreateEventW(null, 0, 0, null)
    var b = Both { e: e, n: 0 }
    let t = sync.spawn(sets, &b)
    var hs: [1]?*u8 = [e]
    let _ = WaitForMultipleObjects(1, ^hs[0], 1, 0xFFFFFFFF)
    let n = b.n
    t.join()
    let _ = CloseHandle(e)
    return n
}
"#;
const THROUGH_A_PORT: &str = r#"use std.mem
use std.sync

extern "kernel32.dll" fn CreateIoCompletionPort(f: ?*u8, port: ?*u8, key: u64, n: u32) -> ?*u8
extern "kernel32.dll" fn PostQueuedCompletionStatus(port: ?*u8, n: u32, key: u64, o: ?*u8) -> i32
extern "kernel32.dll" fn GetQueuedCompletionStatus(port: ?*u8, n: *u32, key: *u64, o: *?*u8, ms: u32) -> i32
extern "kernel32.dll" fn CloseHandle(h: ?*u8) -> i32

type Both = { e: ?*u8, n: i64 }

fn sets(b: *Both) -> u32 {
    b.n = 5
    let _ = PostQueuedCompletionStatus(b.e, 1, 2, null)
    return 0
}

up fn main() -> i64 {
    let e = CreateIoCompletionPort((-1 as i64) as ?*u8, null, 0, 0)
    var b = Both { e: e, n: 0 }
    let t = sync.spawn(sets, &b)
    var n: u32 = 0
    var key: u64 = 0
    var o: ?*u8 = null
    let _ = GetQueuedCompletionStatus(e, &n, &key, &o, 0xFFFFFFFF)
    let got = b.n
    t.join()
    let _ = CloseHandle(e)
    return got
}
"#;
const THROUGH_A_PIPE: &str = r#"use std.sync

extern "kernel32.dll" fn CreatePipe(r: *?*u8, w: *?*u8, a: ?*u8, size: u32) -> i32
extern "kernel32.dll" fn ReadFile(h: ?*u8, p: ^u8, n: u32, got: *u32, o: ?*u8) -> i32
extern "kernel32.dll" fn WriteFile(h: ?*u8, p: ^u8, n: u32, got: *u32, o: ?*u8) -> i32
extern "kernel32.dll" fn CloseHandle(h: ?*u8) -> i32

type Both = { w: ?*u8, n: i64 }

fn sets(b: *Both) -> u32 {
    b.n = 5
    var one: [1]u8 = [1]
    var got: u32 = 0
    let _ = WriteFile(b.w, ^one[0], 1, &got, null)
    return 0
}

up fn main() -> i64 {
    var r: ?*u8 = null
    var w: ?*u8 = null
    let _ = CreatePipe(&r, &w, null, 0)
    var b = Both { w: w, n: 0 }
    let t = sync.spawn(sets, &b)
    var one: [1]u8 = [0]
    var got: u32 = 0
    let _ = ReadFile(r, ^one[0], 1, &got, null)
    let n = b.n
    t.join()
    let _ = CloseHandle(r)
    let _ = CloseHandle(w)
    return n
}
"#;
const AFTER_THE_EVENT: &str = r#"use std.mem
use std.sync

extern "kernel32.dll" fn CreateEventW(a: ?*u8, manual: i32, on: i32, name: ?*u16) -> ?*u8
extern "kernel32.dll" fn SetEvent(h: ?*u8) -> i32
extern "kernel32.dll" fn CloseHandle(h: ?*u8) -> i32
extern "kernel32.dll" fn WaitForMultipleObjects(n: u32, hs: ^?*u8, all: i32, ms: u32) -> u32

type Both = { e: ?*u8, n: i64 }

fn sets(b: *Both) -> u32 {
    let _ = SetEvent(b.e)
    b.n = 5
    return 0
}

up fn main() -> i64 {
    let e = CreateEventW(null, 0, 0, null)
    var b = Both { e: e, n: 0 }
    let t = sync.spawn(sets, &b)
    var hs: [1]?*u8 = [e]
    let _ = WaitForMultipleObjects(1, ^hs[0], 1, 0xFFFFFFFF)
    let n = b.n
    t.join()
    let _ = CloseHandle(e)
    return n
}
"#;

#[test]
fn what_is_handed_over_through_windows_is_no_race() {
    for (name, text) in [("several", AMONG_SEVERAL), ("port", THROUGH_A_PORT), ("pipe", THROUGH_A_PIPE)] {
        let (_, err) = program(name, text, &["--threads"], "");
        assert!(err.contains("the program ended with exit code 5") && !err.contains("finding"), "{name}: {err}");
    }
    let (_, err) = program("after", AFTER_THE_EVENT, &["--threads"], "");
    assert!(a_race(&err), "{err}");
}

/// BUG 762: a function of Windows' found while the program runs, and one the program imports, each called
/// through a pointer to fill a heap block.
const LOADED: &str = r#"use std.mem

extern "kernel32.dll" fn GetModuleHandleW(name: ?*u16) -> ?*u8
extern "kernel32.dll" fn GetProcAddress(m: ?*u8, name: ^u8) -> ?*u8

up fn main() -> i64 {
    let k = GetProcAddress(GetModuleHandleW("k\0e\0r\0n\0e\0l\03\02\0.\0d\0l\0l\0\0\0".ptr as ?*u16), "GetSystemTimeAsFileTime\0".ptr)
    if k == null { return 1 }
    let f = k as extern fn(^u8)
    let made = mem.heap.alloc(8, 8)
    if made == null { return 2 }
    f(made)
    let v = (made as *u64).*
    mem.heap.free(made, 8, 8)
    return if v != 0 { 3 } else { 4 }
}
"#;
const IMPORTED: &str = r#"use std.mem

extern "kernel32.dll" fn GetSystemTimeAsFileTime(p: ^u8)

up fn main() -> i64 {
    let f: extern fn(^u8) = GetSystemTimeAsFileTime
    let made = mem.heap.alloc(8, 8)
    if made == null { return 2 }
    f(made)
    let v = (made as *u64).*
    mem.heap.free(made, 8, 8)
    return if v != 0 { 3 } else { 4 }
}
"#;

#[test]
fn what_foreign_code_called_through_a_pointer_writes_is_written() {
    for (name, text) in [("loaded", LOADED), ("imported", IMPORTED)] {
        for flag in ["--memory", "--threads"] {
            let (_, err) = program(name, text, &[flag], "");
            assert!(err.contains("the program ended with exit code 3") && !err.contains("finding"), "{name} {flag}: {err}");
        }
    }
    let (_, err) = program("loaded", LOADED, &["--memory", "--exact", "--native-calls"], "");
    assert!(err.contains("could not check the rest: the program calls a function at an address foreign code gave it") && !err.contains("finding"), "{err}");
}

/// BUG 765: rails found its own names by how they end, and changed a program's.
#[test]
fn a_programs_names_that_end_as_rails_own_are_its_own() {
    let text = r#"use std.mem

// Each name as rails' own, and one that ends so.
var rails_heap: i64 = 6
var my_rails_heap: i64 = 6
var rails_blocks: i64 = 6
var my_rails_blocks: i64 = 6
var rails_compiled: i64 = 6
var my_rails_compiled: i64 = 6
var rails_race: i64 = 6
var my_rails_race: i64 = 6
var reached_count: i64 = 6
var my_reached_count: i64 = 6
var reached: i64 = 6
var my_reached: i64 = 6
var mutant: i64 = 6
var my_mutant: i64 = 6

fn rails_leaks(n: i64) -> i64 { return n + 1 }
fn my_rails_leaks(n: i64) -> i64 { return n + 1 }
fn rails_check_read(n: i64) -> i64 { return n + 1 }
fn my_rails_check_read(n: i64) -> i64 { return n + 1 }
fn rails_check_write(n: i64) -> i64 { return n + 1 }
fn my_rails_check_write(n: i64) -> i64 { return n + 1 }
fn rails_check_race(n: i64) -> i64 { return n + 1 }
fn my_rails_check_race(n: i64) -> i64 { return n + 1 }
fn rails_taken(n: i64) -> i64 { return n + 1 }
fn my_rails_taken(n: i64) -> i64 { return n + 1 }
fn rails_race_release(n: i64) -> i64 { return n + 1 }
fn my_rails_race_release(n: i64) -> i64 { return n + 1 }
fn rails_check_copy(n: i64) -> i64 { return n + 1 }
fn my_rails_check_copy(n: i64) -> i64 { return n + 1 }
fn rails_check_zero(n: i64) -> i64 { return n + 1 }
fn my_rails_check_zero(n: i64) -> i64 { return n + 1 }
fn rails_check_foreign(n: i64) -> i64 { return n + 1 }
fn my_rails_check_foreign(n: i64) -> i64 { return n + 1 }

fn all(n: i64) -> i64 {
    rails_heap += n
    my_rails_heap += n
    rails_blocks += n
    my_rails_blocks += n
    rails_compiled += n
    my_rails_compiled += n
    rails_race += n
    my_rails_race += n
    reached_count += n
    my_reached_count += n
    reached += n
    my_reached += n
    mutant += n
    my_mutant += n
    return rails_heap + my_rails_heap + rails_blocks + my_rails_blocks + rails_compiled + my_rails_compiled + rails_race + my_rails_race + reached_count + my_reached_count + reached + my_reached + mutant + my_mutant + rails_leaks(n) + my_rails_leaks(n) + rails_check_read(n) + my_rails_check_read(n) + rails_check_write(n) + my_rails_check_write(n) + rails_check_race(n) + my_rails_check_race(n) + rails_taken(n) + my_rails_taken(n) + rails_race_release(n) + my_rails_race_release(n) + rails_check_copy(n) + my_rails_check_copy(n) + rails_check_zero(n) + my_rails_check_zero(n) + rails_check_foreign(n) + my_rails_check_foreign(n)
}

up fn main() {
    assert(all(0) == 102)
    let p = mem.alloc_bytes(&mem.heap, 16)
    mem.free_array(&mem.heap, p, 16)
    if p[3] == 9 { return }
}

test "all" {
    assert(all(0) == 102)
}
"#;
    for how in [&["--memory"][..], &["--memory", "--exact"], &["--threads"], &["--threads", "--exact"], &["--native"]] {
        let (_, err) = program("own_names", text, how, "");
        assert!(err.contains("after it was freed"), "{how:?}: {err}");
        let (_, err) = program("own_names", text, &[how, &["--test"]].concat(), "");
        assert!(err.contains("1 test: 1 clean"), "{how:?}: {err}");
    }
    let (_, err) = program("own_names", text, &["--mutate"], "");
    assert!(err.contains("noticed by the tests") && !err.contains(": 0 noticed"), "{err}");
}

/// BUG 778: a buffer already freed, or too short, given to one of Windows' calls went unseen by `--memory`,
/// and BUG 780 a copy that ran far past its block.
#[test]
fn both_engines_check_what_windows_is_given() {
    let head = "use std.mem\nuse std.fs\nextern \"kernel32.dll\" fn GetStdHandle(n: u32) -> ?*u8\nextern \"kernel32.dll\" fn WriteFile(h: ?*u8, from: ^u8, n: u32, wrote: *u32, o: ?*u8) -> i32\nextern \"bcryptprimitives.dll\" fn ProcessPrng(to: ^u8, n: u64) -> i32\nextern \"kernel32.dll\" fn ReadFile(h: ?*u8, to: ^u8, n: u32, got: *u32, o: ?*u8) -> i32\nextern \"kernel32.dll\" fn IsBadReadPtr(p: ^u8, n: u64) -> i32\nextern \"kernel32.dll\" fn MultiByteToWideChar(cp: u32, flags: u32, from: ^u8, n: i32, to: ?^u16, room: i32) -> i32\n";
    for (body, want) in [
        ("mem.zero_bytes(b, 16)\n    _ = WriteFile(GetStdHandle(0xFFFF_FFF5), b, 24, &w, null)\n    mem.free_array(&mem.heap, b, 16)", "finding"),
        ("mem.zero_bytes(b, 16)\n    mem.free_array(&mem.heap, b, 16)\n    _ = WriteFile(GetStdHandle(0xFFFF_FFF5), b, 16, &w, null)", "after it was freed"),
        ("mem.free_array(&mem.heap, b, 16)\n    _ = ProcessPrng(b, 16)", "after it was freed"),
        ("_ = ProcessPrng(b, 17)\n    mem.free_array(&mem.heap, b, 16)", "finding"),
        ("mem.free_array(&mem.heap, b, 16)\n    _ = IsBadReadPtr(b, 1)", "after it was freed"),
        ("mem.zero_bytes(b, 16)\n    mem.free_array(&mem.heap, b, 16)\n    fs.write_file(\"o.bin\", b[0..16]) catch return 3", "after it was freed"),
        ("_ = ReadFile(GetStdHandle(0xFFFF_FFF6), b, 24, &w, null)\n    mem.free_array(&mem.heap, b, 16)", "finding"),
        ("let c = mem.alloc_bytes(&mem.heap, 16)\n    mem.copy_bytes(c, b, 3_000_000)", "finding"),
        // Nothing wrong: none of it, a copy of less than none, and a text up to its 0.
        ("_ = ProcessPrng(b, 16)\n    mem.copy_bytes(b, b, -5)\n    b[15] = 0\n    b[3] = 0\n    _ = MultiByteToWideChar(65001, 0, b, -1, null, 0)\n    mem.free_array(&mem.heap, b, 16)\n    _ = WriteFile(GetStdHandle(0xFFFF_FFF5), b, 0, &w, null)", ""),
    ] {
        let text = format!("{head}up fn main() -> i64 {{\n    let b = mem.alloc_bytes(&mem.heap, 16)\n    var w: u32 = 0\n    {body}\n    return w as i64 * 0\n}}\n");
        for how in [&["--memory"][..], &["--memory", "--exact"]] {
            let (_, err) = program("given", &text, how, "");
            assert!(if want.is_empty() { !err.contains("finding") && err.contains("exit code 0") } else { err.contains("finding: the program ") && err.contains(want) }, "{how:?} {body}: {err}");
        }
    }
}

/// What the calls for keys and signatures read and fill, which `kit.crypto.raw.nist` and `rsa` make.
#[test]
fn what_windows_reads_and_fills_of_a_key_is_checked() {
    let head = "use std.mem\nuse kit.crypto.raw.cng\n";
    for (body, want) in [
        ("_ = cng.BCryptExportKey(k, null, ^NAME[0], b, 80, &n, 0)\n    mem.free_array(&mem.heap, b, 72)", "finding"),
        ("_ = cng.BCryptImportKeyPair(0x2e1 as cng.Handle, null, ^NAME[0], &k, b, 72, 0)\n    mem.free_array(&mem.heap, b, 72)", "before it was written"),
        ("mem.zero_bytes(b, 72)\n    mem.free_array(&mem.heap, b, 72)\n    _ = cng.BCryptVerifySignature(k, null, b, 32, b, 64, 0)", "after it was freed"),
        ("mem.zero_bytes(b, 72)\n    _ = cng.BCryptSignHash(k, null, b, 32, ^b[32], 64, &n, 0)\n    mem.free_array(&mem.heap, b, 72)", "finding"),
        ("mem.zero_bytes(b, 72)\n    if cng.BCryptSignHash(k, null, b, 32, b, 64, &n, 0) != 0 || cng.BCryptExportKey(k, null, ^NAME[0], b, 72, &n, 0) != 0 { return 3 }\n    mem.free_array(&mem.heap, b, 72)", ""),
    ] {
        let text = format!("{head}let NAME: [24]u16 = cng.name(\"ECCPUBLICBLOB\")\nup fn main() -> i64 {{\n    let b = mem.alloc_bytes(&mem.heap, 72)\n    var n: u32 = 0\n    var k: cng.Handle = null\n    if cng.BCryptGenerateKeyPair(0x2e1 as cng.Handle, &k, 256, 0) != 0 || cng.BCryptFinalizeKeyPair(k, 0) != 0 {{ return 2 }}\n    {body}\n    return n as i64 * 0\n}}\n");
        let (_, err) = program("keys", &text, &["--memory"], "");
        assert!(if want.is_empty() { !err.contains("finding") && err.contains("exit code 0") } else { err.contains("finding: the program ") && err.contains(want) }, "{body}: {err}");
    }
}

/// BUG 779: what Windows reads and fills for a program was no access of the thread that called it.
#[test]
fn both_engines_see_a_race_with_what_windows_reads_and_fills() {
    let head = "use std.sync\nuse std.mem\nextern \"bcryptprimitives.dll\" fn ProcessPrng(to: ^u8, n: u64) -> i32\nextern \"kernel32.dll\" fn GetStdHandle(n: u32) -> ?*u8\nextern \"kernel32.dll\" fn WriteFile(h: ?*u8, from: ^u8, n: u32, wrote: *u32, o: ?*u8) -> i32\ntype Both = { room: [64]u8, m: sync.Mutex }\n";
    let write = "var w: u32 = 0\n    _ = WriteFile(GetStdHandle(0xFFFF_FFF5), ^b.room[0], 1, &w, null)";
    let fill = "_ = ProcessPrng(^b.room[0], 16)";
    let locked = |s: &str| format!("b.m.lock()\n    {s}\n    b.m.unlock()");
    for (windows, mine, races) in [
        (fill.to_string(), "b.room[3] = 65".to_string(), true),
        (write.to_string(), "b.room[0] = 65".to_string(), true),
        (write.to_string(), "_ = b.room[0]".to_string(), false),
        (fill.to_string(), "b.room[16] = 65".to_string(), false),
        (locked(fill), locked("b.room[3] = 65"), false),
        (locked(write), locked("b.room[0] = 65"), false),
    ] {
        let text = format!("{head}fn windows(b: *Both) -> u32 {{\n    {windows}\n    return 0\n}}\nfn mine(b: *Both) -> u32 {{\n    {mine}\n    return 0\n}}\nup fn main() -> i64 {{\n    let b = mem.create[Both](&mem.heap)\n    b.* = Both {{ room: [65; 64], m: sync.Mutex {{}} }}\n    let s = sync.spawn(windows, b)\n    let t = sync.spawn(mine, b)\n    s.join()\n    t.join()\n    mem.destroy(&mem.heap, b)\n    return 0\n}}\n");
        for how in [&["--threads"][..], &["--threads", "--exact"]] {
            let (_, err) = program("windows_race", &text, how, "");
            assert_eq!(err.contains("finding") && err.contains("nothing ordering the two"), races, "{how:?} {windows} | {mine}: {err}");
            assert!(races || !err.contains("finding"), "{how:?}: {err}");
        }
    }
}

/// BUG 530: what a release fence passes on by a relaxed store is read in order after an acquire fence.
const FENCE: &str = r#"use std.sync
use std.mem
use std.atomic

type Shared = { data: i64, flag: u32 }

fn worker(p: *u8) -> u32 {
    let s = p as *Shared
    s.data = 42
    atomic.fence(atomic.Order.Release)
    atomic.store(&s.flag, 1 as u32, atomic.Order.Relaxed)
    return 0
}

fn main() -> i64 {
    let s = mem.create[Shared](&mem.heap)
    s.data = 0
    s.flag = 0
    var t = sync.spawn(worker, s as *u8)
    loop atomic.load(&s.flag, atomic.Order.Relaxed) == 0 {
        atomic.spin_hint()
    }
    atomic.fence(atomic.Order.Acquire)
    let got = s.data
    t.join()
    mem.destroy(&mem.heap, s)
    return got
}
"#;

#[test]
fn fences_order_what_relaxed_atomics_publish() {
    for flags in [&["--threads"][..], &["--threads", "--exact"]] {
        let (_, err) = program("fence", FENCE, flags, "");
        assert!(err.contains("the program ended with exit code 42") && !err.contains("finding"), "{flags:?}: {err}");
        // Without the one or the other it is a race.
        for (which, fence) in ["    atomic.fence(atomic.Order.Release)\n", "    atomic.fence(atomic.Order.Acquire)\n"].iter().enumerate() {
            let (_, err) = program(&format!("fence_{which}"), &FENCE.replace(fence, ""), flags, "");
            assert!(a_race(&err), "{flags:?} without {fence}: {err}");
        }
    }
}

/// BUG 531: a thread that starts a hundred others one after another, each joined before the next.
const MANY: &str = r#"use std.sync
use std.mem

type Shared = { sum: i64 }

fn one(p: *Shared) -> u32 {
    p.sum += 1
    return 0
}

fn boss(p: *Shared) -> u32 {
    loop i in 0..100 {
        p.sum += 1
        var t = sync.spawn(one, p)
        t.join()
    }
    return 0
}

fn main() -> i64 {
    let s = mem.create[Shared](&mem.heap)
    s.sum = 0
    var t = sync.spawn(boss, s)
    t.join()
    let got = s.sum
    mem.destroy(&mem.heap, s)
    return got
}
"#;

#[test]
fn a_joined_threads_place_is_given_to_the_next() {
    let (_, err) = program("many", MANY, &["--threads"], "");
    assert!(err.contains("the program ended with exit code 200") && !err.contains("finding") && !err.contains("not checked"), "{err}");
    // One that is not joined still races, however late it comes. (The block is kept, or the thread might
    // be found to use it after it was freed.)
    let late = MANY.replace("        t.join()\n    }\n    return 0", "        if i < 99 { t.join() }\n    }\n    p.sum += 1\n    return 0").replace("    mem.destroy(&mem.heap, s)\n", "");
    assert_ne!(late, MANY);
    let (_, err) = program("many_late", &late, &["--threads"], "");
    assert!(err.contains("a race") || err.contains("without joining"), "{err}");
    // More at once than there are places for is said.
    let crowd = "use std.sync\n\nfn wait(e: *sync.Event) -> u32 {\n    e.wait()\n    return 0\n}\n\n\
                 fn main() -> i64 {\n    var go = sync.Event.new(false)\n    var all: [70]sync.Thread = [sync.Thread { handle: null }; 70]\n    \
                 loop i in 0..70 {\n        all[i] = sync.spawn(wait, &go)\n    }\n    go.set()\n    loop i in 0..70 {\n        all[i].join()\n    }\n    return 3\n}\n";
    let (_, err) = program("crowd", crowd, &["--threads"], "");
    assert!(err.contains("exit code 3") && err.contains("not checked: races once 64 threads were there at once") && !err.contains("finding"), "{err}");
}

/// BUG 532: reads a line of its input, and writes to both its outputs.
const STREAMS: &str = r#"use std.io
use std.mem

fn main() -> i64 {
    var a = mem.Arena.new(&mem.heap)
    defer a.destroy()
    let line = io.read_line(&a)
    if line == null {
        io.println("no input")
    } else {
        io.println("some input")
    }
    io.eprintln("said on errors")
    return 0
}
"#;

#[test]
fn a_programs_input_and_outputs_are_its_own() {
    for flags in [&["--memory"][..], &["--memory", "--exact"], &["--threads"], &["--threads", "--exact"], &["--native"]] {
        let (out, err) = program("streams", STREAMS, flags, "hello\n");
        assert_eq!(out, "some input\n", "{flags:?}: {err}");
        assert!(err.starts_with("said on errors\nrails "), "{flags:?}: {err}");
        // A report for tools is all there is.
        let (out, _) = program("streams_json", STREAMS, &[flags, &["--json"]].concat(), "hello\n");
        assert!(out.starts_with('{') && out.lines().count() == 1, "{flags:?}: {out}");
    }
    // What rails' own `std` says to it is not the program's.
    let leaky = STREAMS.replace("    let line", "    let _ = mem.create[i64](&mem.heap)\n    let line").replace("io.eprintln(\"said on errors\")", "let _ = io.stderr.write_str(\"said on errors\")");
    let (_, err) = program("streams_leak", &leaky, &["--memory"], "");
    assert!(err.starts_with("said on errors") && !err.contains("rails leak") && err.contains("finding: a heap block of 8 bytes was never freed"), "{err}");
}

/// BUG 533: a program whose first order in turn reads the input has it in every other order too.
const ASKS: &str = r#"use std.io
use std.mem
use std.sync

fn nothing(p: *i64) -> u32 {
    return 0
}

fn main() -> i64 {
    var a = mem.Arena.new(&mem.heap)
    defer a.destroy()
    var x: i64 = 0
    var t = sync.spawn(nothing, &x)
    t.join()
    if io.read_line(&a) == null {
        let bad = mem.create[i64](&mem.heap)
        mem.destroy(&mem.heap, bad)
        return bad.*
    }
    return 7
}
"#;

#[test]
fn every_order_of_threads_reads_the_same_input() {
    let (_, err) = program("asks", ASKS, &["--threads", "--exact"], "hello\n");
    assert!(err.contains("the program ended with exit code 7") && err.contains("all clean"), "{err}");
}

/// BUG 534: more blocks than wait in quarantine, each written, each cleared as it comes.
const ZEROED: &str = r#"use std.mem

fn main() -> i64 {
    var bad: i64 = 0
    loop i in 0..70000 {
        let p = mem.alloc_bytes(&mem.heap, 64)
        mem.zero_bytes(p, 64)
        loop k in 0..64 {
            if p[k] != 0 { bad += 1 }
            p[k] = 7
        }
        mem.free_array(&mem.heap, p, 64)
    }
    return if bad == 0 { 5 as i64 } else { 6 as i64 }
}
"#;

/// BUG 535: two threads that each make and free more blocks than wait in quarantine.
const REUSED: &str = r#"use std.mem
use std.sync

fn churn(p: *i64) -> u32 {
    loop i in 0..70000 {
        let b = mem.create[i64](&mem.heap)
        b.* = i
        p.* += b.*
        mem.destroy(&mem.heap, b)
    }
    return 0
}

fn main() -> i64 {
    var x: i64 = 0
    var y: i64 = 0
    var a = sync.spawn(churn, &x)
    var b = sync.spawn(churn, &y)
    a.join()
    b.join()
    return if x == y { 5 as i64 } else { 6 as i64 }
}
"#;

#[test]
fn a_room_used_again_is_a_new_block() {
    let (_, err) = program("zeroed", ZEROED, &["--memory"], "");
    assert!(err.contains("the program ended with exit code 5"), "{err}");
    let (_, err) = program("reused", REUSED, &["--threads"], "");
    assert!(err.contains("the program ended with exit code 5") && !err.contains("finding"), "{err}");
}

#[test]
fn two_threads_that_stop_the_program_at_once_are_told_one_at_a_time() {
    // BUG 536: both free a block twice, as near to at once as can be; one message comes, whole.
    let text = "use std.mem\nuse std.sync\nuse std.atomic\n\nvar go: u32 = 0\n\n\
                fn twice(p: *i64) -> u32 {\n    let b = mem.alloc_bytes(&mem.heap, 24)\n    mem.free_array[u8](&mem.heap, b, 24)\n    \
                loop atomic.load(&go, atomic.Order.Acquire) == 0 {\n    }\n    mem.free_array[u8](&mem.heap, b, 24)\n    return 0\n}\n\n\
                fn main() -> i64 {\n    var x: i64 = 0\n    var a = sync.spawn(twice, &x)\n    var b = sync.spawn(twice, &x)\n    var c = sync.spawn(twice, &x)\n    \
                atomic.store(&go, 1 as u32, atomic.Order.Release)\n    a.join()\n    b.join()\n    c.join()\n    return 0\n}\n";
    for flags in [&["--memory"][..], &["--native"]] {
        for _ in 0..5 {
            let (_, err) = program("at_once", text, flags, "");
            assert!(err.contains("finding: the program frees a heap block of 24 bytes a second time\n"), "{flags:?}: {err}");
        }
    }
}

/// BUG 537: a value that a `RwLock` keeps, and one set up through a `Once`.
const GUARDED: [(&str, &str, &str); 2] = [("rw", r#"use std.sync

type Book = { lock: sync.RwLock = sync.RwLock {}, once: sync.Once = sync.Once {}, a: i64 = 0, set: i64 = 0 }

var book: Book = Book {}

fn write(p: *i64) -> u32 {
    loop i in 0..50 {
        book.lock.lock()
        book.a += 1
        book.lock.unlock()
    }
    return 0
}

fn read(p: *i64) -> u32 {
    loop i in 0..50 {
        book.lock.lock_read()
        p.* = book.a
        book.lock.unlock_read()
    }
    return 0
}

fn main() -> i64 {
    var x: i64 = 0
    var y: i64 = 0
    var a = sync.spawn(write, &x)
    var b = sync.spawn(read, &y)
    a.join()
    b.join()
    return 5
}
"#, "exit code 5"), ("once", r#"use std.sync

type Book = { once: sync.Once = sync.Once {}, set: i64 = 0 }

var book: Book = Book {}

fn get(p: *i64) -> u32 {
    if book.once.begin() {
        book.set = 9
        book.once.finish()
    }
    p.* = book.set
    return 0
}

fn main() -> i64 {
    var x: i64 = 0
    var y: i64 = 0
    var a = sync.spawn(get, &x)
    var b = sync.spawn(get, &y)
    a.join()
    b.join()
    return x + y
}
"#, "exit code 18")];

#[test]
fn a_reader_writer_lock_and_a_one_time_setup_order_what_they_keep() {
    for flags in [&["--threads"][..], &["--threads", "--exact"]] {
        for (name, text, ends) in GUARDED {
            let (_, err) = program(name, text, flags, "");
            assert!(err.contains(ends) && !err.contains("finding"), "{name} {flags:?}: {err}");
        }
        // Held only to read, a lock keeps no two writers apart.
        let writes = GUARDED[0].1.replace("        book.lock.lock()", "        book.lock.lock_read()").replace("        book.lock.unlock()", "        book.lock.unlock_read()");
        let (_, err) = program("rw_wrong", &writes, flags, "");
        assert!(a_race(&err), "{flags:?}: {err}");
    }
}

/// BUG 538: two pairs of locks, the second where the first was, taken in the other order.
const ORDERS: &str = r#"use std.sync

fn both(first: *sync.Mutex, second: *sync.Mutex) {
    first.lock()
    second.lock()
    second.unlock()
    first.unlock()
}

fn one() {
    var pair: [2]sync.Mutex = [sync.Mutex {}; 2]
    both(&pair[0], &pair[1])
}

fn two() {
    var pair: [2]sync.Mutex = [sync.Mutex {}; 2]
    both(&pair[1], &pair[0])
}

fn main() -> i64 {
    var f = one
    f()
    f = two
    f()
    return 5
}
"#;

#[test]
fn a_lock_where_another_was_is_not_that_lock() {
    for flags in [&["--native"][..], &["--threads"], &["--threads", "--exact"]] {
        let (_, err) = program("order", ORDERS, flags, "");
        assert!(err.contains("exit code 5") && !err.contains("finding"), "{flags:?}: {err}");
        let one = ORDERS.replace("    both(&pair[0], &pair[1])", "    both(&pair[0], &pair[1])\n    both(&pair[1], &pair[0])");
        let (_, err) = program("order_wrong", &one, flags, "");
        assert!(err.contains("the other way round"), "{flags:?}: {err}");
    }
}

#[test]
fn both_engines_tell_the_bytes_of_eight_apart_and_order_what_an_atomic_gives() {
    // BUG 549: two threads at different bytes of the same eight do not race, at the same bytes they do.
    // BUG 550: what a thread writes after an acquire comes after the release store it read.
    const RING: &str = r#"use std.atomic
use std.mem
use std.sync

type Ring = { at: i64, items: ^i32, bytes: ^u8 }

fn puts(p: *u8) -> u32 {
    let r = p as *Ring
    loop i in 0..64 {
        r.items[i] = i as i32 * 3
        atomic.store(&r.at, i + 1, atomic.Order.Release)
    }
    return 0
}

fn halves(p: *u8) -> u32 {
    let r = p as *Ring
    loop _ in 0..200 { loop i in 0..4 { r.bytes[i * 2] += 1 } }
    return 0
}

fn others(p: *u8) -> u32 {
    let r = p as *Ring
    loop _ in 0..200 { loop i in 0..4 { r.bytes[i * 2 + 1] += 1 } }
    return 0
}

fn wide(p: *u8) -> u32 {
    let r = p as *Ring
    loop _ in 0..200 { (r.bytes as *i64).* = 7 }
    return 0
}

fn late(p: *u8) -> u32 {
    let r = p as *Ring
    loop _ in 0..200 { r.bytes[13] += 1 }
    return 0
}

fn fills(p: *u8) -> u32 {
    let r = p as *Ring
    loop _ in 0..200 { mem.zero_bytes(r.bytes, 16) }
    return 0
}

fn make() -> *Ring {
    let r = mem.alloc_bytes(&mem.heap, sizeof(Ring)) as *Ring
    r.* = Ring { at: 0, items: mem.alloc_array[i32](&mem.heap, 64), bytes: mem.alloc_bytes(&mem.heap, 16) }
    mem.zero_bytes(r.bytes, 16)
    return r
}

fn drop(r: *Ring) {
    mem.free_array[i32](&mem.heap, r.items, 64)
    mem.free_array[u8](&mem.heap, r.bytes, 16)
    mem.free_array[u8](&mem.heap, r as ^u8, sizeof(Ring))
}

fn both(f: fn(*u8) -> u32, g: fn(*u8) -> u32) {
    let r = make()
    let a = sync.spawn(f, r as *u8)
    let b = sync.spawn(g, r as *u8)
    a.join()
    b.join()
    drop(r)
}

test "clean: a ring of i32 published by its count" {
    let r = make()
    let t = sync.spawn(puts, r as *u8)
    loop i in 0..64 {
        loop atomic.load(&r.at, atomic.Order.Acquire) <= i { atomic.spin_hint() }
        assert(r.items[i] == i as i32 * 3)
    }
    t.join()
    drop(r)
}

test "clean: two threads, each with its own bytes of eight" { both(halves, others) }

test "races: two threads with the same bytes of eight" { both(halves, halves) }

test "races: one byte of the eight the other writes whole" { both(others, wide) }

test "races: a byte past the first eight of what is filled" { both(late, fills) }
"#;
    const QUEUE: &str = r#"use std.atomic
use std.mem
use std.sync

type Node = { next: ?*Node, value: i64 }
type Queue = { head: *Node, sum: i64 }

fn puts(p: *u8) -> u32 {
    let q = p as *Queue
    var end = q.head
    loop i in 0..20 {
        let n = mem.create[Node](&mem.heap)
        n.* = Node { next: null, value: i }
        atomic.store(&end.next, n as ?*Node, atomic.Order.Release)
        end = n
    }
    return 0
}

test "clean: a node written again after an acquire of what links it" {
    let first = mem.create[Node](&mem.heap)
    first.* = Node { next: null, value: 0 }
    var q = Queue { head: first, sum: 0 }
    let qp = mem.create[Queue](&mem.heap)
    qp.* = q
    let t = sync.spawn(puts, qp as *u8)
    var at = first
    var got = 0
    loop got < 20 {
        let next = atomic.load(&at.next, atomic.Order.Acquire)
        if next == null {
            atomic.spin_hint()
            continue
        }
        at.next = null
        mem.destroy[Node](&mem.heap, at)
        at = next
        assert(at.value == got)
        got += 1
    }
    t.join()
    mem.destroy[Node](&mem.heap, at)
    mem.destroy[Queue](&mem.heap, qp)
}
"#;
    let dir = std::env::temp_dir().join(format!("strata_rails_bytes_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("ring.str"), RING).unwrap();
    fs::write(dir.join("queue.str"), QUEUE).unwrap();
    for engine in [&[][..], &["--exact"][..], &["--exact", "--seed", "3"][..]] {
        for (file, tests) in [("ring.str", 5), ("queue.str", 1)] {
            let out = Command::new(RAILS).arg("--threads").args(engine).args(["--test", file]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
            assert_eq!(err.matches("... ok").count() + err.matches("... finding").count(), tests, "{engine:?} {err}");
            assert!(!err.contains("\"clean: ") || !err.lines().any(|l| l.contains("test \"clean: ") && !l.ends_with("... ok")), "{engine:?} {err}");
            assert!(!err.lines().any(|l| l.contains("test \"races: ") && l.ends_with("... ok")), "{engine:?} {err}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Atomics on memory that is gone, past its end or never written (BUG 631); and beside plain accesses to the
/// same place, by a thread that nothing orders with theirs, and by one that something does (BUG 632).
const ATOMICS: &str = r#"use std.mem
use std.atomic
use std.vec
type S = { a: u32, b: u32 }
fn made() -> *S {
    let s = mem.create[S](&mem.heap)
    s.* = S { a: 1, b: 2 }
    return s
}
test "a load after the free" {
    let s = made()
    mem.destroy(&mem.heap, s)
    let _ = atomic.load(&s.a, atomic.Order.Relaxed)
}
test "a store after the free" {
    let s = made()
    mem.destroy(&mem.heap, s)
    atomic.store(&s.a, 7, atomic.Order.Relaxed)
}
test "an add past the end" {
    var v = vec.Vec.new[u32](&mem.heap)
    v.reserve(2)
    let r = v.ptr
    r[0] = 0
    r[1] = 0
    let _ = atomic.fetch_add(&r[v.cap], 1, atomic.Order.Relaxed)
    v.free()
}
test "a load of what was never written" {
    var v = vec.Vec.new[u32](&mem.heap)
    v.reserve(2)
    let r = v.ptr
    let x = atomic.load(&r[1], atomic.Order.Relaxed)
    if x == 3 { r[0] = 1 }
    v.free()
}
"#;

#[test]
fn an_atomic_is_an_access_like_any_other() {
    let want = [
        ("a load after the free", "reads byte 0 of a heap block of 8 bytes after it was freed"),
        ("a store after the free", "writes byte 0 of a heap block of 8 bytes after it was freed"),
        ("an add past the end", "reads byte 32 of a heap block of 32 bytes, past its end"),
        ("a load of what was never written", "reads byte 4 of a heap block of 32 bytes before it was written"),
    ];
    for check in ["--memory", "--threads"] {
        let (_, err) = program("atomics", ATOMICS, &[check, "--test"], "");
        for (name, what) in want {
            assert!(err.contains(&format!("test \"{name}\" ... finding: the program {what}")), "{check}, {name}: {err}");
        }
    }
    // Each thread's part, and whether the two race.
    let (add, get, put) = ("let _ = atomic.fetch_add(&s.a, 1, atomic.Order.AcqRel)", "let _ = atomic.load(&s.a, atomic.Order.Acquire)", "atomic.store(&s.a, 5, atomic.Order.Release)");
    let pairs = [
        ("s.b = s.a", put, true),
        ("s.a = 3", get, true),
        ("s.a = 3", add, true),
        ("s.b = s.a", add, true),
        ("let _ = s.a", get, false),
        (add, get, false),
        (add, put, false),
        ("s.b = 3", put, false),
        // The other thread uses it plainly only once it has been handed over.
        ("s.b = 4\n    atomic.store(&s.a, 9, atomic.Order.Release)", "loop atomic.load(&s.a, atomic.Order.Acquire) != 9 { atomic.spin_hint() }\n    s.a = s.b", false),
        ("if atomic.fetch_sub(&s.n, 1, atomic.Order.AcqRel) == 1 { s.n = 7 }", "if atomic.fetch_sub(&s.n, 1, atomic.Order.AcqRel) == 1 { s.n = 7 }", false),
    ];
    for (i, (one, two, races)) in pairs.iter().enumerate() {
        let text = format!(
            "use std.atomic\nuse std.sync\ntype S = {{ a: u32, b: u32, n: u32 }}\nvar all = S {{ a: 0, b: 0, n: 2 }}\n\nfn one(s: *S) -> u32 {{\n    {one}\n    return 0\n}}\n\nfn two(s: *S) -> u32 {{\n    {two}\n    return 0\n}}\n\nfn main() {{\n    let t = sync.spawn(one, &all)\n    let u = sync.spawn(two, &all)\n    t.join()\n    u.join()\n}}\n"
        );
        let (_, err) = program(&format!("pair{i}"), &text, &["--threads"], "");
        assert!(a_race(&err) == *races && err.contains("exit code") != *races, "{one} | {two}: {err}");
    }
}
