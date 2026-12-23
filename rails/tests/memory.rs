//! `memory` (REFERENCE.md §12) run as rails runs it: a program on the exact engine, and what it finds.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// Run `source` under `strata-rails --memory` with `extra` options: its exit code, standard
/// output and standard error.
fn rails(name: &str, source: &str, extra: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("strata_rails_mem_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.str"), source).unwrap();
    let out = Command::new(RAILS)
        .args(["--memory", "--exact", "p.str"])
        .args(extra)
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

const HEAP: &str = "extern \"kernel32.dll\" fn GetProcessHeap() -> ?*u8\n\
                    extern \"kernel32.dll\" fn HeapAlloc(heap: ?*u8, flags: u32, bytes: u64) -> ?^u8\n\
                    extern \"kernel32.dll\" fn HeapFree(heap: ?*u8, flags: u32, ptr: ?^u8) -> i32\n\n\
                    fn raw(n: u64) -> ^u8 {\n    let p = HeapAlloc(GetProcessHeap(), 0, n)\n    if p == null { panic(\"no memory\") }\n    return p\n}\n\n";

/// A program of `HEAP`'s helpers and `body` as `main`'s.
fn with_heap(uses: &str, body: &str) -> String {
    format!("{uses}{HEAP}up fn main() -> i64 {{\n{body}\n    return 0\n}}\n")
}

#[test]
fn a_sound_program_runs_as_it_would_natively() {
    let src = "use std.io\nuse std.mem\nuse std.vec\n\n\
               type Shape =\n    | Circle(f64)\n    | Square(f64)\n\n\
               fn area(s: Shape) -> f64 {\n    return match s {\n        Shape.Circle(r) => 3.0 * r * r\n        Shape.Square(a) => a * a\n    }\n}\n\n\
               up fn main() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    loop i in 0..100 {\n        v.push(i * i)\n    }\n\
               \x20   var total: i64 = 0\n    loop x in v.slice() {\n        total += x\n    }\n    io.println_i64(total)\n\
               \x20   let shapes = [Shape.Circle(1.0), Shape.Square(2.0)]\n    var sum = 0.0\n    loop s in shapes[0..shapes.len] {\n        sum += area(s)\n    }\n\
               \x20   io.println_i64(sum as i64)\n    if total > 10 {\n        io.println(\"big\")\n    }\n    return 7\n}\n";
    let (code, out, err) = rails("sound", src, &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "328350\n7\nbig\n");
    assert!(err.starts_with("rails memory: the program ended with exit code 7, after "), "{err}");
    assert!(!err.contains("finding"), "{err}");
}

#[test]
fn the_processor_is_one_a_program_can_run_on() {
    // The compiler's whole set and nothing more, so `std` takes the paths it takes when built.
    let (code, out, err) = rails(
        "processor",
        "use std.cpu\nuse std.fmt\nfn main() -> i64 {\n    let f = cpu.features()\n    let a: [4]f64 = [1.0, 2.0, 3.0, 4.0]\n    let b = a + a\n    fmt.println(\"{} {} {} {} {} {}\", cpu.can_run(), f.avx2 && f.fma && f.f16c && f.bmi1 && f.bmi2, f.lzcnt && f.movbe && f.sse42 && f.popcnt, f.avx512f || f.aes, f.vendor[0..12] as str, b.w)\n    return 0\n}\n",
        &[],
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("true true true false Strata Rails 8\n"), "{out}{err}");
}

#[test]
fn heap_misuse_is_found_with_where_the_block_was_made_and_freed() {
    let cases = [
        ("past_end", "    let p = raw(8)\n    p[8] = 1", "finding: the program writes 1 byte at offset 8 of a heap block, which has 8; it was made in raw (p.str:6)\n    in main (p.str:13)"),
        (
            "unwritten",
            "    let p = raw(8) as *i64\n    let n = p.*\n    if n == 3 { return 1 }",
            "finding: the program uses a value read from memory that was never written: byte 0 of a heap block, made in raw (p.str:6), read in main (p.str:13)\n    in main (p.str:14)",
        ),
        (
            "after_free",
            "    let p = raw(8)\n    p[0] = 1\n    let _ = HeapFree(GetProcessHeap(), 0, p)\n    let n = p[0]\n    if n == 3 { return 1 }",
            "finding: the program reads a heap block of 8 bytes after it was freed; it was made in raw (p.str:6) and freed in main (p.str:14)\n    in main (p.str:15)",
        ),
        (
            "twice",
            "    let p = raw(8)\n    let _ = HeapFree(GetProcessHeap(), 0, p)\n    let _ = HeapFree(GetProcessHeap(), 0, p)",
            "finding: the program frees a heap block of 8 bytes a second time; it was made in raw (p.str:6) and first freed in main (p.str:13)\n    in main (p.str:14)",
        ),
        ("not_start", "    let p = raw(8)\n    let _ = HeapFree(GetProcessHeap(), 0, ^p[4])", "finding: the program frees an address 4 bytes into a heap block, not the start of a block HeapAlloc made"),
    ];
    for (name, body, want) in cases {
        let (code, _, err) = rails(name, &with_heap("", body), &[]);
        assert_eq!(code, 0, "{name}: {err}");
        assert!(err.contains(&format!("rails memory: {want}")), "{name}: {err}");
    }
}

#[test]
fn a_block_not_freed_is_a_leak_at_exit() {
    let (code, _, err) = rails("leak", &with_heap("", "    let _ = raw(24)\n    let p = raw(8)\n    let _ = HeapFree(GetProcessHeap(), 0, p)"), &[]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: the program ended with exit code 0"), "{err}");
    assert!(err.contains("rails memory: finding: a heap block of 24 bytes was never freed; it was made in raw (p.str:6)"), "{err}");
    assert_eq!(err.matches("never freed").count(), 1, "{err}");
}

#[test]
fn what_std_testing_makes_for_a_test_is_no_leak_of_the_test() {
    // BUG 396: the folder's name, the settings read and a fixture's contents were never given back.
    let source = "test use std.testing\ntest use std.mem\n\ntest \"folder\" {\n    assert(testing.temp_dir().len > 0)\n}\n\ntest \"fixture\" {\n    assert(testing.fixture(\"p.str\").len > 0)\n}\n\ntest \"its own\" {\n    let _ = mem.heap_alloc(77)\n    assert(testing.temp_dir().len > 0)\n}\n";
    let (code, _, err) = rails("testing", source, &["--test"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("test \"folder\" ... ok") && err.contains("test \"fixture\" ... ok"), "{err}");
    assert!(err.contains("a heap block of 77 bytes was never freed"), "{err}");
    assert_eq!(err.matches("never freed").count(), 1, "{err}");
}

#[test]
fn a_bool_and_a_choice_are_checked_as_their_types_say() {
    let bool_src = "up fn main() -> i64 {\n    var byte: u8 = 2\n    let b = (&byte as *u8) as *bool\n    if b.* { return 1 }\n    return 0\n}\n";
    let (_, _, err) = rails("bool", bool_src, &[]);
    assert!(err.contains("rails memory: finding: the program reads a `bool` whose byte is 2, neither 0 (false) nor 1 (true)\n    in main (p.str:4)"), "{err}");
    let choice_src = "type Kind =\n    | A\n    | B\n\nup fn main() -> i64 {\n    var raw: u8 = 9\n    let k = (&raw as *u8) as *Kind\n    return match k.* {\n        Kind.A => 1\n        Kind.B => 2\n    }\n}\n";
    let (_, _, err) = rails("choice", choice_src, &[]);
    assert!(err.contains("rails memory: finding: the program reads a `Kind` whose tag is 9, which names none of its variants\n    in main (p.str:8)"), "{err}");
    // A tag of any size, for each of them never written.
    for value in ["1", "300", "0x1_0000", "0x1_0000_0000"] {
        let src = with_heap("", "    let k = raw(16) as *Kind\n    let copy = k.*\n    return if copy == Kind.A { 1 } else { 2 }")
            .replacen("extern", &format!("type Kind = | A = 0 | B = {value}\n\nextern"), 1);
        let (_, _, err) = rails("tag", &src, &[]);
        assert!(err.contains("rails memory: finding: the program reads a `Kind` whose tag was never written\n    in main (p.str:"), "{value}: {err}");
    }
    // A packed record's fields are read where they are: no alignment is asked of them.
    let packed_src = "type P = packed {\n    a: u8,\n    b: u32,\n    on: bool,\n}\n\nup fn main() -> i64 {\n    var p = P { a: 1, b: 2, on: true }\n    let q = &p\n    if q.on && q.b == 2 { return 5 }\n    return 0\n}\n";
    let (_, _, err) = rails("packed", packed_src, &[]);
    assert!(err.contains("the program ended with exit code 5") && !err.contains("finding"), "{err}");
}

#[test]
fn a_pointer_to_a_returned_call_and_one_from_nowhere_are_found() {
    let src = "fn leak_slot() -> u64 {\n    var x: i64 = 5\n    return (&x) as u64\n}\n\nup fn main() -> i64 {\n    let p = leak_slot() as *i64\n    return p.*\n}\n";
    let (_, _, err) = rails("returned", src, &[]);
    assert!(err.contains("rails memory: finding: the program reads a stack slot of a call that has returned\n    in main (p.str:8)"), "{err}");
    let src = "up fn main() -> i64 {\n    let p = 4096 as *i64\n    return p.*\n}\n";
    let (_, _, err) = rails("nowhere", src, &[]);
    assert!(err.contains("rails memory: finding: the program reads through address 0x1000, which is in no block the program has"), "{err}");
    // With --strict, the integer made a pointer is refused where it is made.
    let (_, _, err) = rails("strict", src, &["--strict"]);
    assert!(err.contains("rails memory: finding: the program makes a `*i64` from an integer with `as`, which --strict refuses\n    in main (p.str:2)"), "{err}");
}

#[test]
fn an_atomic_access_must_be_aligned() {
    // A pointer made from another may point anywhere; only an atomic access needs alignment.
    let src = "use std.atomic\n\nup fn main() -> i64 {\n    var bytes: [8]u8 = [0; 8]\n    let p = &bytes[1] as *u32\n    p.* = 7\n    atomic.store(p, 1 as u32, atomic.Order.SeqCst)\n    return 0\n}\n";
    let (_, _, err) = rails("atomic", src, &[]);
    assert!(err.contains("rails memory: finding: the program makes an atomic 4-byte access at an address 1 bytes into its block, not a multiple of 4, so it is not atomic\n    in main (p.str:7)"), "{err}");
}

#[test]
fn the_programs_own_stops_and_foreign_calls_end_the_run_by_name() {
    let src = "use std.io\n\nup fn main() -> i64 {\n    var a: [3]i64 = [1, 2, 3]\n    var k: i64 = 3\n    io.println(\"before\")\n    return a[k]\n}\n";
    let (code, out, err) = rails("stop", src, &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "before\n");
    assert!(err.contains("bounds check failed"), "{err}");
    assert!(err.contains("rails memory: the program stopped itself, with exit code 1"), "{err}");
    let src = "extern \"user32.dll\" fn GetSystemMetrics(index: i32) -> i32\n\nup fn main() -> i64 {\n    var t: i64 = 0\n    let _ = GetSystemMetrics(0)\n    return 0\n}\n";
    let (code, _, err) = rails("foreign", src, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: could not check the rest: the program calls `GetSystemMetrics` from user32.dll, which rails cannot run\n    in main (p.str:5)"), "{err}");
}

#[test]
fn a_run_that_would_take_more_memory_than_rails_may_ends_not_checked() {
    // 64 MB blocks kept for ever: past `--max-memory 1` the run ends, said why, and rails ran.
    let src = "use std.mem\n\nup fn main() -> i64 {\n    var total: i64 = 0\n    loop i in 0..200 {\n        let p = mem.heap_alloc(64 << 20)\n\
               \x20       p[0] = 1\n        total += p[0] as i64\n    }\n    return total\n}\n";
    let (code, _, err) = rails("limit", src, &["--max-memory", "1"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: could not check the rest: "), "{err}");
    assert!(err.contains("past rails' limit of 1.0 GB (--max-memory sets it)"), "{err}");
    assert!(err.contains("    in main (p.str:6)"), "{err}");
}
