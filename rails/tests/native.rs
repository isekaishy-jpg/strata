//! `native` (REFERENCE.md §12; M327): the real program, built with rails' copies of `std.mem` and
//! `std.sync`, stopped at the instruction that overflows a block, uses one after it was freed,
//! frees one twice, or takes locks in an order that can deadlock.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

const SOURCE: &str = "use std.mem\nuse std.sync\nuse std.vec\n\ntype Two = {\n    a: sync.Mutex = sync.Mutex {},\n    b: sync.Mutex = sync.Mutex {},\n}\n\nfn a_then_b(p: *u8) -> u32 {\n    let s = p as *Two\n    s.a.lock()\n    s.b.lock()\n    s.b.unlock()\n    s.a.unlock()\n    return 0\n}\n\nfn b_then_a(p: *u8) -> u32 {\n    let s = p as *Two\n    s.b.lock()\n    s.a.lock()\n    s.a.unlock()\n    s.b.unlock()\n    return 0\n}\n\ntest \"sound\" {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    loop i in 0..1000 {\n        v.push(i)\n    }\n    assert(v.len == 1000)\n    var arena = mem.Arena.new(&mem.heap)\n    defer arena.destroy()\n    let p = arena.alloc(24, 8)\n    assert(p != null)\n}\n\ntest \"past the end\" {\n    let p = mem.alloc_bytes(&mem.heap, 16)\n    let q = (p as u64 + 16) as *u8\n    q.* = 7\n    mem.free_array(&mem.heap, p, 16)\n}\n\ntest \"after free\" {\n    let p = mem.alloc_bytes(&mem.heap, 32)\n    mem.free_array(&mem.heap, p, 32)\n    p[3] = 1\n}\n\ntest \"twice\" {\n    let p = mem.alloc_bytes(&mem.heap, 8)\n    mem.free_array(&mem.heap, p, 8)\n    mem.free_array(&mem.heap, p, 8)\n}\n\ntest \"arena past the end\" {\n    var arena = mem.Arena.new(&mem.heap)\n    defer arena.destroy()\n    let p = arena.alloc(16, 8)\n    if p != null {\n        let q = (p as u64 + 20) as *u8\n        q.* = 1\n    }\n}\n\ntest \"lock order\" {\n    var s = Two {}\n    let t1 = sync.spawn(a_then_b, &s as *u8)\n    t1.join()\n    let t2 = sync.spawn(b_then_a, &s as *u8)\n    t2.join()\n}\n";

#[test]
fn the_real_program_stops_where_memory_or_locks_are_misused() {
    let dir = std::env::temp_dir().join(format!("strata_rails_native_t_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("n.str"), SOURCE).unwrap();
    let out = Command::new(RAILS)
        .args(["--native", "--test", "n.str"])
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(err.contains("rails native: test \"sound\" ... ok"), "{err}");
    // Line 44 is `q.* = 7`, the write. It was given as 43, the statement before (BUG 355): the
    // instruction that faults is the statement's first, and its line was looked up one byte back,
    // as a call's return address is.
    assert!(err.contains("rails native: test \"past the end\" ... finding: the program writes byte 16 of a heap block of 16 bytes, past its end\n    in n.str:44"), "{err}");
    assert!(err.contains("rails native: test \"after free\" ... finding: the program writes byte 3 of a heap block of 32 bytes after it was freed\n    in n.str:51"), "{err}");
    assert!(err.contains("rails native: test \"twice\" ... finding: the program frees a heap block of 8 bytes a second time"), "{err}");
    assert!(err.contains("rails native: test \"arena past the end\" ... finding: the program writes byte 36 of a heap block of 32 bytes, past its end"), "{err}");
    assert!(err.contains("rails native: test \"lock order\" ... finding: the program takes a lock while holding another, but the two were taken the other way round before"), "{err}");
    assert!(err.contains("rails native: 6 tests: 1 clean, 5 with findings"), "{err}");
}

const HANDLES: &str = "use std.fs\nuse std.mem\nuse std.mmap\nuse std.proc\n\ntest \"processes started and waited for\" {\n    loop i in 0..3 {\n        let rc = proc.run(\"cmd /c exit 0\") catch -1\n        assert(rc == 0)\n    }\n}\n\ntest \"files written, read and mapped\" {\n    let _ = fs.write_file(\"rails_native_probe.txt\", \"hello\") catch |e| {\n        assert(false)\n        return\n    }\n    var arena = mem.Arena.new(&mem.heap)\n    defer arena.destroy()\n    let back = fs.read_file(\"rails_native_probe.txt\", &arena) catch |e| {\n        assert(false)\n        return\n    }\n    assert(back.len == 5)\n    var v = mmap.open(\"rails_native_probe.txt\") catch |e| {\n        assert(false)\n        return\n    }\n    assert(v.slice().len == 5)\n    v.close()\n}\n\ntest \"a mapped file closed through two copies\" {\n    let _ = fs.write_file(\"rails_native_probe2.txt\", \"hello\") catch |e| {\n        assert(false)\n        return\n    }\n    var a = mmap.open(\"rails_native_probe2.txt\") catch |e| {\n        assert(false)\n        return\n    }\n    var b = a\n    a.close()\n    b.close()\n}\n\ntest \"a mapped file left open\" {\n    let _ = fs.write_file(\"rails_native_probe3.txt\", \"hello\") catch |e| {\n        assert(false)\n        return\n    }\n    var v = mmap.open(\"rails_native_probe3.txt\") catch |e| {\n        assert(false)\n        return\n    }\n    assert(v.slice().len == 5)\n}\n";

#[test]
fn handles_closed_twice_or_left_open_are_found() {
    let dir = std::env::temp_dir().join(format!("strata_rails_native_h_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("h.str"), HANDLES).unwrap();
    let out = Command::new(RAILS)
        .args(["--native", "--test", "h.str"])
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    // BUG 265: a process started is not a handle left open, though Windows keeps some of its own.
    assert!(err.contains("rails native: test \"processes started and waited for\" ... ok"), "{err}");
    assert!(err.contains("rails native: test \"files written, read and mapped\" ... ok"), "{err}");
    assert!(err.contains("rails native: test \"a mapped file closed through two copies\" ... finding: the program closes a handle that is not open: closed before, or never opened\n    in h.str:44"), "{err}");
    assert!(err.contains("rails native: test \"a mapped file left open\" ... finding: the program leaves 2 handles open: the test opened them and never closed them"), "{err}");
}

/// BUG 607: a process left behind holds the program's output open, and rails read that to its end.
#[test]
fn what_a_program_leaves_behind_is_not_waited_for() {
    let dir = std::env::temp_dir().join(format!("strata_rails_native_l_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let start = "proc.spawn(\"ping -n 15 127.0.0.1\") catch { return }\n";
    let test = format!("use std.proc\n\nfn twice(x: i64) -> i64 {{\n    return x + x\n}}\n\ntest \"starts one\" {{\n    assert(twice(3) == 6)\n    let _ = {start}}}\n");
    fs::write(dir.join("t.str"), test).unwrap();
    fs::write(dir.join("p.str"), format!("use std.proc\n\nfn main() {{\n    let _ = {start}}}\n")).unwrap();
    let from = std::time::Instant::now();
    // Side by side. What they say is not read: the process left behind has that open too.
    let ways: [&[&str]; 3] = [&["--native", "p.str"], &["--native", "--test", "t.str"], &["--mutate", "t.str"]];
    let runs = ways.map(|args| {
        let mut rails = Command::new(RAILS);
        rails.args(args).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD);
        rails.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap()
    });
    let codes = runs.map(|mut run| run.wait().unwrap().code());
    let took = from.elapsed();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(codes, [Some(0); 3]);
    assert!(took.as_secs() < 12, "they took {took:?}");
}

/// BUG 617 and 618: a wrong `resize` was looked at by the exact engine alone, and a wrong alignment by
/// none; the real program frees an address Windows never gave.
#[test]
fn a_block_is_resized_and_freed_as_it_was_made() {
    let uses = [
        ("a size it has not", "let _ = mem.heap.resize(p, 24, 8, 8)", "resizes a heap block of 16 bytes as one of 24 bytes"),
        ("after its free", "mem.heap.free(p, 16, 8)  let _ = mem.heap.resize(p, 16, 8, 8)", "resizes a heap block of 16 bytes after it was freed"),
        ("aligned to more", "mem.heap.free(p, 16, 64)", "frees a heap block aligned to 16 bytes as one aligned to 64"),
        ("resized as aligned to more", "let _ = mem.heap.resize(p, 16, 8, 64)", "resizes a heap block aligned to 16 bytes as one aligned to 64"),
        ("aligned to less", "let q = mem.heap.alloc(16, 64)  if q != null { mem.heap.free(q, 16, 8) }", "frees a heap block aligned to 64 bytes as one aligned to 8"),
        ("by the other heap", "let q = mem.heap.alloc(16, 64)  if q != null { mem.heap.free(q, 16, 16) }", "frees a heap block aligned to 64 bytes as one aligned to 16"),
    ];
    let mut source = String::from("use std.mem\n\ntest \"sound\" {\n    loop a in [1 as u64, 8, 16, 32, 4096][..] {\n        let p = mem.heap.alloc(100, a)\n        if p != null {\n            let n: u64 = if mem.heap.resize(p, 100, 50, a) { 50 } else { 100 }\n            mem.heap.free(p, n, a)\n        }\n        let none = mem.heap.alloc(0, a)\n        if none != null { mem.heap.free(none, 0, a) }\n    }\n}\n");
    for (name, body, _) in uses {
        source += &format!("\ntest \"{name}\" {{\n    let p = mem.heap.alloc(16, 8)\n    if p != null {{ {body} }}\n}}\n");
    }
    let dir = std::env::temp_dir().join(format!("strata_rails_native_a_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.str"), source).unwrap();
    for (flags, check) in [(&["--native"][..], "native"), (&["--memory"], "memory"), (&["--memory", "--exact"], "memory")] {
        let out = Command::new(RAILS)
            .args(flags)
            .args(["--test", "a.str"])
            .current_dir(&dir)
            .env("STRATA_HOME", home())
            .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert!(err.contains(&format!("rails {check}: test \"sound\" ... ok")), "{flags:?}: {err}");
        for (name, _, says) in uses {
            // The exact engine runs `std`'s own heap, and stops at what a wrong alignment makes it do.
            let says = if flags.len() == 2 && says.contains("aligned") { "" } else { says };
            let says = if flags.len() == 2 && says.contains("after") { "reallocates a heap block of 16 bytes after it was freed" } else { says };
            if !name.starts_with("resized as") || flags.len() == 1 {
                assert!(err.contains(&format!("test \"{name}\" ... finding: the program {says}")), "{flags:?}: {name}: {err}");
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 620: only a `Mutex` was looked at: an `RwLock` let go by one who did not hold it so was taken as right
/// or ended the program, and one taken again waited until rails' limit, as did a setup begun again.
#[test]
fn a_lock_to_read_or_write_and_a_setup_are_held_by_who_took_them() {
    let uses = [
        ("read let go unheld", "l.unlock_read()", "releases a lock it does not hold to read"),
        ("written let go as read", "l.lock()  l.unlock_read()", "releases a lock it does not hold to read"),
        ("read let go as written", "l.lock_read()  l.unlock()", "releases a lock no thread holds"),
        ("written let go elsewhere", "l.lock()  sync.spawn(gives, &l).join()", "releases a lock"),
        ("read let go elsewhere", "l.lock_read()  sync.spawn(gives_read, &l).join()", "releases a lock it does not hold to read"),
        ("written twice", "l.lock()  l.lock()", "takes a lock it already holds, which it would wait for forever"),
        ("read twice", "l.lock_read()  l.lock_read()", "takes a lock to read that it already holds to read"),
        ("read and written", "l.lock_read()  l.lock()", "takes a lock to write that it already holds to read"),
        ("written and read", "assert(l.try_lock())  l.lock_read()", "takes a lock to read that it already holds to write"),
        ("setup not begun", "var o = sync.Once {}  o.finish()", "finishes a one-time setup it did not begin"),
        ("setup begun again", "var o = sync.Once {}  let _ = o.begin()  let _ = o.begin()", "begins a one-time setup it has begun and not finished"),
    ];
    let mut source = String::from(
        r#"use std.sync

fn gives(l: *sync.RwLock) -> u32 { l.unlock()  return 0 }
fn gives_read(l: *sync.RwLock) -> u32 { l.unlock_read()  return 0 }

test "sound" {
    var many: [40]sync.RwLock = [sync.RwLock {}; 40]
    loop i in 0..40 { many[i].lock_read() }
    loop i in 0..40 { many[i].unlock_read() }
    var l = sync.RwLock {}
    assert(l.try_lock_read() && l.try_lock_read() && !l.try_lock())
    l.unlock_read()
    l.unlock_read()
    assert(l.try_lock() && !l.try_lock() && !l.try_lock_read())
    l.unlock()
    l.lock()
    l.unlock()
    var o = sync.Once {}
    assert(o.begin())
    o.fail()
    assert(o.begin())
    o.finish()
    assert(!o.begin() && o.is_done())
}
"#,
    );
    for (name, body, _) in uses {
        source += &format!("\ntest \"{name}\" {{\n    var l = sync.RwLock {{}}\n    {body}\n}}\n");
    }
    // Written to, a lock counts in the order they are taken in.
    source += "\ntype Two = { a: sync.Mutex = sync.Mutex {}, b: sync.RwLock = sync.RwLock {} }\n\nfn first(t: *Two) -> u32 { t.a.lock()  t.b.lock()  t.b.unlock()  t.a.unlock()  return 0 }\nfn second(t: *Two) -> u32 { t.b.lock()  t.a.lock()  t.a.unlock()  t.b.unlock()  return 0 }\n\ntest \"both ways round\" {\n    var t = Two {}\n    sync.spawn(first, &t).join()\n    sync.spawn(second, &t).join()\n}\n";
    let dir = std::env::temp_dir().join(format!("strata_rails_native_rw_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("l.str"), source).unwrap();
    for (flags, check) in [(&["--native"][..], "native"), (&["--memory"], "memory"), (&["--threads"], "threads"), (&["--threads", "--exact", "--seed", "0"], "threads")] {
        let out = Command::new(RAILS)
            .args(flags)
            .args(["--test", "l.str"])
            .current_dir(&dir)
            .env("STRATA_HOME", home())
            .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert!(err.contains(&format!("rails {check}: test \"sound\" ... ok")), "{flags:?}: {err}");
        for (name, says) in uses.map(|(name, _, says)| (name, says)).into_iter().chain([("both ways round", "takes ")]) {
            assert!(err.contains(&format!("test \"{name}\" ... finding: the program {says}")), "{flags:?}: {name}: {err}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 727: the line of a mistake was left out of its stack where it is in a module of the program's
/// named as one of rails' own is.
#[test]
fn a_module_named_as_one_of_rails_own_is_in_the_stack() {
    let dir = std::env::temp_dir().join(format!("strata_rails_native_twin_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("pipe.str"), "use std.mem\n\nup fn spoil(n: i64) {\n    let p = mem.alloc_bytes(&mem.heap, 16)\n    p[n] = 1\n    mem.free_array(&mem.heap, p, 16)\n}\n").unwrap();
    fs::write(dir.join("main.str"), "use pipe\n\nfn main() {\n    pipe.spoil(40)\n}\n").unwrap();
    for check in ["--native", "--memory"] {
        let out = Command::new(RAILS).args([check, "main.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert!(err.contains("past its end\n    in pipe.str:5\n    in main.str:4\n"), "{check}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 733: a lock taken to read was left out of the order locks are taken in, though one who writes
/// waits for it, and has it waited for. BUG 734: the exact engine took one only tried for one waited for.
#[test]
fn the_order_of_locks_counts_readers_and_not_tries() {
    // What the first thread does holding `a`, what the second does before it takes `a`, and whether the
    // two may wait for each other.
    let cases = [
        ("written both ways", "t.b.lock()\n    t.b.unlock()", "t.b.lock()\n    t.a.lock()\n    t.a.unlock()\n    t.b.unlock()", true),
        ("read then written", "t.b.lock_read()\n    t.b.unlock_read()", "t.b.lock()\n    t.a.lock()\n    t.a.unlock()\n    t.b.unlock()", true),
        ("written then read", "t.b.lock()\n    t.b.unlock()", "t.b.lock_read()\n    t.a.lock()\n    t.a.unlock()\n    t.b.unlock_read()", true),
        ("read both ways", "t.b.lock_read()\n    t.b.unlock_read()", "t.b.lock_read()\n    t.a.lock()\n    t.a.unlock()\n    t.b.unlock_read()", false),
        ("tried", "t.b.lock()\n    t.b.unlock()", "t.b.lock()\n    if t.a.try_lock() { t.a.unlock() }\n    t.b.unlock()", false),
        ("tried to read", "if t.b.try_lock_read() { t.b.unlock_read() }", "t.b.lock()\n    t.a.lock()\n    t.a.unlock()\n    t.b.unlock()", false),
        ("held after a try", "t.b.lock()\n    t.b.unlock()", "assert(t.b.try_lock())\n    t.a.lock()\n    t.a.unlock()\n    t.b.unlock()", true),
    ];
    let mut source = "use std.sync\n\ntype Two = { a: sync.Mutex = sync.Mutex {}, b: sync.RwLock = sync.RwLock {} }\n".to_string();
    for (i, (name, first, second, _)) in cases.iter().enumerate() {
        source += &format!(
            "\nfn first{i}(t: *Two) -> u32 {{\n    t.a.lock()\n    {first}\n    t.a.unlock()\n    return 0\n}}\n\nfn second{i}(t: *Two) -> u32 {{\n    {second}\n    return 0\n}}\n\ntest \"{name}\" {{\n    var t = Two {{}}\n    sync.spawn(first{i}, &t).join()\n    sync.spawn(second{i}, &t).join()\n}}\n"
        );
    }
    let dir = std::env::temp_dir().join(format!("strata_rails_native_order_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("o.str"), source).unwrap();
    for (flags, check) in [(&["--native"][..], "native"), (&["--threads"], "threads"), (&["--threads", "--exact", "--seed", "0"], "threads")] {
        let out = Command::new(RAILS).args(flags).args(["--test", "o.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        for (name, _, _, waits) in cases {
            let says = if waits { "finding: the program takes " } else { "ok" };
            assert!(err.contains(&format!("rails {check}: test \"{name}\" ... {says}")), "{flags:?}: {name}: {err}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 731: a stray past the end of a block of more than 256 MiB was a crash with no word of the block.
/// BUG 732: a size no heap can give wrapped round in rails' own, which stopped there or went on.
#[test]
fn a_block_past_all_measure_is_known_or_refused() {
    let dir = std::env::temp_dir().join(format!("strata_rails_native_large_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut source = "use std.mem\n\ntest \"past a large one\" {\n    let n: i64 = 300 << 20\n    let p = mem.alloc_bytes(&mem.heap, n)\n    p[n] = 1\n}\n".to_string();
    let sizes = ["1 << 62", "(1 << 63) + 1", "0 -% (4097 as u64)", "0 -% (1 as u64)"];
    for size in sizes {
        source += &format!("\ntest \"{size}\" expects panic(\"out of memory\") {{\n    let n: u64 = {size}\n    let p = mem.heap.alloc(n, 8)\n    if p == null {{ panic(\"out of memory\") }}\n    p[0] = 1\n}}\n");
    }
    fs::write(dir.join("m.str"), source).unwrap();
    for check in ["native", "memory"] {
        let out = Command::new(RAILS).args([&format!("--{check}"), "--test", "m.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert!(err.contains("the program writes byte 314572800 of a heap block of 314572800 bytes, past its end\n    in m.str:6\n"), "{check}: {err}");
        for size in sizes {
            assert!(err.contains(&format!("rails {check}: test \"{size}\" ... ok")), "{check}: {size}: {err}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 750: what cannot be written is named, by every check that builds a program.
#[test]
fn a_temporary_folder_that_is_none_is_named() {
    let dir = std::env::temp_dir().join(format!("strata_rails_no_temp_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let none = dir.join("a_file");
    fs::write(&none, "x").unwrap();
    fs::write(dir.join("m.str"), "fn two() -> i64 {\n    return 1 + 1\n}\n\ntest \"two\" { assert(two() == 2) }\n").unwrap();
    for check in ["--native", "--memory", "--threads", "--mutate", "--audit"] {
        let mut cmd = Command::new(RAILS);
        cmd.arg(check).args((!["--mutate", "--audit"].contains(&check)).then_some("--test")).arg("m.str");
        let out = cmd.current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).env("TEMP", &none).env("TMP", &none).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.code() == Some(1) && err.contains("failed to write ") && err.contains("a_file\\strata_rails_"), "{check}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 758: `std/mem.str` itself, whose tests are run beside rails' own `std.mem`.
#[test]
fn the_tests_of_std_mem_pass_under_rails() {
    let dir = std::env::temp_dir().join(format!("strata_rails_native_mem_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::copy(home().join("std/mem.str"), dir.join("mem.str")).unwrap();
    for flags in [&["--native"][..], &["--memory"], &["--threads"], &["--memory", "--exact"]] {
        let out = Command::new(RAILS).args(flags).args(["--test", "mem.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(" tests: ") && err.contains(" clean, 0 with findings, 0 failed on their own, 0 not checked to the end"), "{flags:?}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 759: a wait on a condition takes its lock again, after any other the thread still holds.
#[test]
fn a_lock_a_wait_takes_again_is_taken_in_order() {
    let dir = std::env::temp_dir().join(format!("strata_rails_native_again_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let text = "use std.sync\n\ntype Both = { m: sync.Mutex, l: sync.Mutex, cv: sync.Cond, ready: bool }\n\n\
        fn wakes(b: *Both) -> u32 {\n    b.m.lock()\n    b.ready = true\n    b.cv.signal()\n    b.m.unlock()\n    return 0\n}\n\n\
        up fn main() {\n    var b = Both { m: sync.Mutex {}, l: sync.Mutex {}, cv: sync.Cond {}, ready: false }\n    b.FIRST.lock()\n    b.SECOND.lock()\n    \
        let t = sync.spawn(wakes, &b)\n    loop !b.ready { WAIT }\n    b.SECOND.unlock()\n    b.FIRST.unlock()\n    t.join()\n}\n";
    for wait in ["b.cv.wait(&b.m)", "let _ = b.cv.wait_within(&b.m, 5000)"] {
        for (first, second) in [("m", "l"), ("l", "m")] {
            fs::write(dir.join("w.str"), text.replace("FIRST", first).replace("SECOND", second).replace("WAIT", wait)).unwrap();
            for flags in [&["--native"][..], &["--threads"], &["--threads", "--exact", "--seeds", "1"]] {
                let out = Command::new(RAILS).args(flags).arg("w.str").current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
                let err = String::from_utf8_lossy(&out.stderr);
                let told = err.contains("while holding ") && err.contains("the other way round");
                assert_eq!(told, first == "m", "{flags:?} {wait}, {first} first: {err}");
                assert!(told || err.contains("the program ended with exit code 0"), "{flags:?} {wait}, {first} first: {err}");
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
}
