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

const SOURCE: &str = "use std.mem\nuse std.sync\nuse std.vec\n\ntype Two = {\n    a: sync.Mutex = sync.Mutex {},\n    b: sync.Mutex = sync.Mutex {},\n}\n\nfn a_then_b(p: *u8) -> u32 {\n    let s = p as *Two\n    s.a.lock()\n    s.b.lock()\n    s.b.unlock()\n    s.a.unlock()\n    return 0\n}\n\nfn b_then_a(p: *u8) -> u32 {\n    let s = p as *Two\n    s.b.lock()\n    s.a.lock()\n    s.a.unlock()\n    s.b.unlock()\n    return 0\n}\n\ntest \"sound\" {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    loop i in 0..1000 {\n        v.push(i)\n    }\n    assert(v.len == 1000)\n    var arena = mem.Arena.new(&mem.heap)\n    defer arena.destroy()\n    let p = arena.alloc(24, 8)\n    assert(p != null)\n}\n\ntest \"past the end\" {\n    let p = mem.heap_alloc(16)\n    let q = (p as u64 + 16) as *u8\n    q.* = 7\n    mem.heap_free(p)\n}\n\ntest \"after free\" {\n    let p = mem.heap_alloc(32)\n    mem.heap_free(p)\n    p[3] = 1\n}\n\ntest \"twice\" {\n    let p = mem.heap_alloc(8)\n    mem.heap_free(p)\n    mem.heap_free(p)\n}\n\ntest \"arena past the end\" {\n    var arena = mem.Arena.new(&mem.heap)\n    defer arena.destroy()\n    let p = arena.alloc(16, 8)\n    if p != null {\n        let q = (p as u64 + 20) as *u8\n        q.* = 1\n    }\n}\n\ntest \"lock order\" {\n    var s = Two {}\n    s.a.init()\n    s.b.init()\n    let t1 = sync.spawn(a_then_b, &s as *u8)\n    t1.join()\n    let t2 = sync.spawn(b_then_a, &s as *u8)\n    t2.join()\n}\n";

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

const HANDLES: &str = "use std.fs\nuse std.mem\nuse std.mmap\nuse std.proc\n\ntest \"processes started and waited for\" {\n    loop i in 0..3 {\n        let rc = proc.run(\"cmd /c exit 0\") catch -1\n        assert(rc == 0)\n    }\n}\n\ntest \"files written, read and mapped\" {\n    let _ = fs.write_file(\"rails_native_probe.txt\", \"hello\") catch |e| {\n        assert(false)\n        return\n    }\n    var arena = mem.Arena.new(&mem.heap)\n    defer arena.destroy()\n    let back = fs.read_file(\"rails_native_probe.txt\", &arena) catch |e| {\n        assert(false)\n        return\n    }\n    assert(back.len == 5)\n    var v = mmap.open(\"rails_native_probe.txt\") catch |e| {\n        assert(false)\n        return\n    }\n    assert(v.bytes().len == 5)\n    v.close()\n}\n\ntest \"a mapped file closed through two copies\" {\n    let _ = fs.write_file(\"rails_native_probe2.txt\", \"hello\") catch |e| {\n        assert(false)\n        return\n    }\n    var a = mmap.open(\"rails_native_probe2.txt\") catch |e| {\n        assert(false)\n        return\n    }\n    var b = a\n    a.close()\n    b.close()\n}\n\ntest \"a mapped file left open\" {\n    let _ = fs.write_file(\"rails_native_probe3.txt\", \"hello\") catch |e| {\n        assert(false)\n        return\n    }\n    var v = mmap.open(\"rails_native_probe3.txt\") catch |e| {\n        assert(false)\n        return\n    }\n    assert(v.bytes().len == 5)\n}\n";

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
