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
fn a_local_ends_with_its_block() {
    // BUG 567: a local was kept until its call returned, so an address the compiler cannot follow (here,
    // through a function value) was read after the local's block had ended and nothing was said.
    let with = |body: &str| format!("type E = | Bad(i64)\nfn put(to: **i64, p: *i64) {{ to.* = p }}\ntype Way = {{ put: fn(**i64, *i64) }}\nfn yes() -> bool {{ return true }}\nfn may(n: i64) -> i64 ! E {{ return if n == 2 {{ err(E.Bad(n)) }} else {{ ok(n) }} }}\nvar sum: i64 = 0\nfn add(n: i64) {{ sum += n }}\nfn work() -> i64 ! E {{\n    let way = Way {{ put: put }}\n    var first: i64 = 1\n    var p: *i64 = &first\n{body}\n    return ok(p.*)\n}}\nup fn main() -> i64 {{\n    let n = work() catch 7\n    add(n)\n    return 0\n}}\n");
    let wrong = [
        ("an if", "    if yes() {\n        var x: i64 = 5\n        way.put(&p, &x)\n    }"),
        ("the turn before", "    loop i in 0..2 {\n        var x: i64 = i\n        if i == 1 { add(p.*) }\n        way.put(&p, &x)\n    }\n    p = &first"),
        ("a loop left early", "    loop {\n        var x: i64 = 5\n        way.put(&p, &x)\n        if yes() { break }\n    }"),
        ("an item", "    var xs = [4, 5, 6]\n    loop x in xs[..] {\n        var y = x\n        way.put(&p, &y)\n        if x == 5 { continue }\n    }"),
        ("a counter", "    loop i in 0..3 { way.put(&p, &i) }"),
        ("a place", "    let xs = [4, 5, 6]\n    loop at, x in xs[..] {\n        add(x)\n        way.put(&p, &at)\n    }"),
        ("a failure", "    let got = may(2) catch |e| {\n        match e { E.Bad(n) => way.put(&p, &n) }\n        1\n    }\n    add(got)"),
        ("an arm's name", "    let some: ?i64 = if yes() { 5 } else { null }\n    match some { null => {}, v => way.put(&p, &v) }"),
        ("a name in a pattern", "    if yes() {\n        let (a, b) = (first, 2)\n        add(a)\n        way.put(&p, &b)\n    }"),
        ("a block's value", "    let v = match first { 1 => { var x: i64 = 5  way.put(&p, &x)  x + 1 }, _ => 0 }\n    add(v)"),
    ];
    for (name, body) in wrong {
        let (_, _, err) = rails("ended", &with(body), &[]);
        assert!(err.contains("reads the stack slot of `") && err.contains("after the block it belongs to ended; it was made in work (p.str:"), "{name}: {err}");
    }
    // What is read as its block ends, by a `defer` or as the block's value, is there still.
    let right = [
        ("a defer", "    loop i in 0..3 {\n        var x: i64 = i\n        defer add(x)\n        way.put(&p, &x)\n        defer add(p.*)\n        if i == 1 { continue }\n        x += 1\n    }\n    p = &first"),
        ("a failure passed on", "    loop i in 0..4 {\n        var x: i64 = i\n        defer add(x)\n        x = try may(i)\n    }"),
        ("a record from a block", "    let v = if yes() { var x = (first, [first; 5])  x.1[2] = 9  x } else { (0, [0; 5]) }\n    add(v.1[2] + v.0)"),
        ("a slice of what goes on", "    var xs = [1, 2, 3]\n    var s = xs[0..0]\n    loop i in 0..3 {\n        let t = xs[0..i]\n        s = t\n    }\n    add(s[1])"),
        ("the same name again", "    loop _ in 0..2 {\n        var x: i64 = 3\n        if yes() { var x: i64 = 4  add(x) }\n        way.put(&p, &x)\n        add(p.*)\n    }\n    p = &first"),
    ];
    for (name, body) in right {
        let (code, _, err) = rails("ended", &with(body), &[]);
        assert!(code == 0 && !err.contains("finding:"), "{name}: {err}");
    }
}

#[test]
fn a_let_with_padding_is_compared_and_nothing_said_of_it() {
    // BUG 585: at its scope's end a `let` whose address was taken is compared with what it was, all its
    // bytes; an optional's padding, and the value of a null, were never written.
    let with = |hold: &str| format!("fn some(n: i64) -> ?i64 {{ return if n > 0 {{ n }} else {{ null }} }}\nfn hold(p: *?i64) {{ {hold} }}\nup fn main() -> i64 {{\n    let v = some(7)\n    hold(&v)\n    let none: ?i64 = null\n    hold(&none)\n    return if v == null || none != null {{ 1 }} else {{ 0 }}\n}}\n");
    let (code, _, err) = rails("padding", &with(""), &[]);
    assert!(code == 0 && !err.contains("finding:"), "{err}");
    let (_, _, err) = rails("padding", &with("p.* = 8"), &[]);
    assert!(err.contains("changed before its scope ended"), "{err}");
}

#[test]
fn a_block_goes_back_at_its_size() {
    // BUG 577: Windows is told no size, so the one `std`'s heap was given was not looked at.
    let with = |body: &str| format!("use std.mem\nup fn main() -> i64 {{\n{body}\n    return 0\n}}\n");
    let wrong = [
        ("    let p = mem.alloc_array[i64](&mem.heap, 4)\n    mem.free_array(&mem.heap, p, 3)", "frees a heap block of 32 bytes as one of 24 bytes; it was made in HeapAllocator.alloc"),
        ("    let p = mem.alloc_bytes(&mem.heap, 1)\n    mem.heap.free(p, 2, 1)", "frees a heap block of 1 bytes as one of 2 bytes"),
        ("    let p = mem.heap.alloc(8, 8)\n    if p != null { let _ = mem.heap.resize(p, 16, 4, 8)  mem.heap.free(p, 4, 8) }", "resizes a heap block of 8 bytes as one of 16 bytes"),
        ("    let p = mem.heap.alloc(64, 32)\n    if p != null { mem.heap.free(p, 128, 32) }", "frees a heap block of 64 bytes as one of 128 bytes"),
    ];
    for (body, says) in wrong {
        let (_, _, err) = rails("size", &with(body), &[]);
        assert!(err.contains(says), "{says}: {err}");
    }
    let right = "    let p = mem.heap.alloc(0, 1)\n    if p != null { mem.heap.free(p, 0, 1) }\n    let q = mem.heap.alloc(64, 32)\n    if q != null { assert(mem.heap.resize(q, 64, 16, 32))  mem.heap.free(q, 16, 32) }\n    let r = mem.heap.alloc(64, 8)\n    if r != null { let n: u64 = if mem.heap.resize(r, 64, 16, 8) { 16 } else { 64 }  mem.heap.free(r, n, 8) }";
    let (code, _, err) = rails("size", &with(right), &[]);
    assert!(code == 0 && !err.contains("finding:"), "{err}");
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
    let source = "test use std.testing\ntest use std.mem\n\ntest \"folder\" {\n    assert(testing.temp_dir().len > 0)\n}\n\ntest \"fixture\" {\n    assert(testing.fixture(\"p.str\").len > 0)\n}\n\ntest \"its own\" {\n    let _ = mem.alloc_bytes(&mem.heap, 77)\n    assert(testing.temp_dir().len > 0)\n}\n";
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
    assert!(err.contains("rails memory: finding: the program reads the stack slot of `x` after the block it belongs to ended; it was made in leak_slot (p.str:2)\n    in main (p.str:8)"), "{err}");
    let of_parameter = src.replace("leak_slot() -> u64 {\n    var x: i64 = 5\n", "leak_slot(x: i64) -> u64 {\n\n").replace("leak_slot() as", "leak_slot(5) as");
    let (_, _, err) = rails("returned_parameter", &of_parameter, &[]);
    assert!(err.contains("rails memory: finding: the program reads a stack slot of a call that has returned\n    in main (p.str:8)"), "{err}");
    let src = "up fn main() -> i64 {\n    let p = 4096 as *i64\n    return p.*\n}\n";
    let (_, _, err) = rails("nowhere", src, &[]);
    assert!(err.contains("rails memory: finding: the program reads through address 0x1000, which is in no block the program has"), "{err}");
    // With --strict, the integer made a pointer is refused where it is made.
    let (_, _, err) = rails("strict", src, &["--strict"]);
    assert!(err.contains("rails memory: finding: the program makes a `*i64` from an integer with `as`, which --strict refuses\n    in main (p.str:2)"), "{err}");
}

/// BUG 815: `[]` is made from a number as an address, and is no cast of the program's.
#[test]
fn bug815_an_empty_slice_is_no_cast_from_an_integer() {
    let src = "let NONE: []i64 = []\ntype L = { more: []i64 = [], n: i64 = 5 }\n\nfn count(xs: []i64) -> i64 {\n    var n = 0\n    loop _ in xs { n += 1 }\n    return n\n}\n\nup fn main() -> i64 {\n    let l = L {}\n    return count([]) + count(l.more) + count(NONE) + l.n\n}\n";
    let (_, _, err) = rails("empty_slice", src, &["--strict"]);
    assert!(err.contains("the program ended with exit code 5") && !err.contains("finding"), "{err}");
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
    let src = "use std.mem\n\nup fn main() -> i64 {\n    var total: i64 = 0\n    loop i in 0..200 {\n        let p = mem.alloc_bytes(&mem.heap, 64 << 20)\n\
               \x20       p[0] = 1\n        total += p[0] as i64\n    }\n    return total\n}\n";
    let (code, _, err) = rails("limit", src, &["--max-memory", "1"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: could not check the rest: "), "{err}");
    assert!(err.contains("past rails' limit of 1.0 GB (--max-memory sets it)"), "{err}");
    assert!(err.contains("    in main (p.str:6)"), "{err}");
}

/// BUG 611: a second thread's copy of a `threadlocal var` had no strings, and reading one was a finding.
#[test]
fn a_threads_own_copy_of_a_variable_starts_with_its_strings() {
    let src = "use std.io\nuse std.sync\n\ntype Conf = { n: i64, name: str }\n\n\
               threadlocal var word: str = \"hello\"\nthreadlocal var conf: Conf = Conf { n: 4, name: \"abc\" }\nthreadlocal var names: [2]str = [\"one\", \"three\"]\n\n\
               fn show() {\n    io.println(word)\n    io.println(conf.name)\n    io.println(names[1])\n}\n\n\
               fn worker(p: *u8) -> u32 {\n    show()\n    word = \"changed\"\n    show()\n    return 0\n}\n\n\
               up fn main() -> i64 {\n    var unused: u8 = 0\n    let t = sync.spawn(worker, &unused)\n    t.join()\n    show()\n    return 0\n}\n";
    let (code, out, err) = rails("thread_local_strings", src, &[]);
    assert_eq!((code, out.as_str()), (0, "hello\nabc\nthree\nchanged\nabc\nthree\nhello\nabc\nthree\n"), "{err}");
    assert!(!err.contains("finding"), "{err}");
}

/// BUG 612: `SwitchToThread`, called while another thread is there to run, gave a value never written.
#[test]
fn giving_way_to_another_thread_has_a_result() {
    let src = "use std.io\nuse std.sync\n\nextern \"kernel32.dll\" fn SwitchToThread() -> i32\n\n\
               fn worker(p: *u8) -> u32 {\n    return 0\n}\n\n\
               up fn main() -> i64 {\n    var unused: u8 = 0\n    let t = sync.spawn(worker, &unused)\n    let with = SwitchToThread()\n    t.join()\n    let alone = SwitchToThread()\n\
               \x20   io.println_i64(with as i64 * 10 + alone as i64)\n    return 0\n}\n";
    let (code, out, err) = rails("gives_way", src, &[]);
    assert_eq!((code, out.as_str()), (0, "10\n"), "{err}");
}

/// BUG 781: a block of more than 2 GB was refused as if there were no memory, and rails said nothing of it.
#[test]
fn a_block_too_large_to_check_is_said_and_one_no_machine_has_is_refused() {
    let src = |size: &str| with_heap("", &format!("    let p = HeapAlloc(GetProcessHeap(), 0, {size})\n    if p == null {{ return 3 }}\n    _ = HeapFree(GetProcessHeap(), 0, p)"));
    let (code, _, err) = rails("large", &src("0xC000_0000"), &["--isolate"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("could not check the rest: the program asks for a block of 3.0 GB, and rails checks none over 2 GB\n    in main (p.str:"), "{err}");
    let (_, _, err) = rails("large", &src("1 << 50"), &[]);
    assert!(err.contains("the program ended with exit code 3"), "{err}");
}

/// BUG 774: a length that goes round made rails itself crash.
#[test]
fn a_length_that_goes_round_is_a_finding() {
    let src = "extern \"kernel32.dll\" fn RtlMoveMemory(to: ^u8, from: ^u8, n: u64)\nextern \"bcryptprimitives.dll\" fn ProcessPrng(to: ^u8, n: u64) -> i32\n\n\
               up fn main() -> i64 {\n    var a: [16]u8 = [1; 16]\n    var b: [16]u8 = [2; 16]\n    let less: i64 = -4\n    CALL\n    return a[8] as i64 + b[8] as i64\n}\n";
    for (call, does) in [("RtlMoveMemory(^a[8], ^b[8], less as u64)", "reads"), ("_ = ProcessPrng(^a[8], less as u64)", "writes")] {
        let (code, _, err) = rails("goes_round", &src.replace("CALL", call), &[]);
        assert_eq!(code, 0, "{err}");
        assert!(err.contains(&format!("finding: the program {does} 18446744073709551612 bytes at offset 8 of the stack slot of `")), "{err}");
    }
}

/// BUG 775: a value never written, given to a foreign function or given back by `main`, was told of by nothing.
#[test]
fn what_leaves_the_program_must_have_been_written() {
    let head = "extern \"kernel32.dll\" fn SetLastError(code: u32)\ntype Pair = { a: u8, b: u32 }\nextern \"own.dll\" fn takes(p: Pair) -> i32\n";
    let from = "uses a value read from memory that was never written: byte 0 of a heap block, made in raw (p.str:";
    for (body, want) in [
        ("    let p = raw(4) as *u32\n    SetLastError(p.*)", from),
        ("    let p = raw(4) as *u32\n    let call = SetLastError\n    call(p.*)", from),
        ("    let p = raw(8) as *i64\n    if p.* as u64 as i64 == 0 { }\n    return p.*", from),
        ("    let p = raw(8) as *i64\n    let n = p.*\n    _ = HeapFree(GetProcessHeap(), 0, p as ^u8)\n    return n", from),
        // A record given by value takes its padding along, which nothing writes.
        ("    var p = Pair { a: 1, b: 2 }\n    _ = takes(p)", "could not check the rest: the program calls `takes` from own.dll, which rails cannot run"),
    ] {
        let (code, _, err) = rails("leaves", &with_heap(head, body), &[]);
        assert_eq!(code, 0, "{err}");
        assert!(err.contains(want), "{body}: {err}");
    }
}

/// BUG 776: of a value never written, given to a function, only the function's parameter was named.
#[test]
fn a_value_never_written_is_told_from_where_it_was_read() {
    let head = "type R = { a: i64, b: i64 }\nfn more(n: i64) -> i64 {\n    return n + 1\n}\nfn same(n: i64) -> i64 {\n    return n\n}\n";
    for (body, of) in [
        ("    let p = raw(8) as *i64\n    return more(p.*)", "byte 0 of a heap block, made in raw (p.str:"),
        ("    let p = raw(8) as *i64\n    let n = same(p.*)\n    return more(n)", "byte 0 of a heap block, made in raw (p.str:"),
        // A copy of the whole is what it was read from then, whatever lay there before.
        ("    let p = raw(16) as *R\n    var n = R { a: 1, b: 2 }\n    n.b = (raw(8) as *i64).*\n    n = p.*\n    return more(n.b)", "byte 8 of the stack slot of `n`, made in main (p.str:"),
    ] {
        let (code, _, err) = rails("told_from", &with_heap(head, body), &[]);
        assert_eq!(code, 0, "{err}");
        assert!(err.contains(&format!("uses a value read from memory that was never written: {of}")), "{body}: {err}");
    }
}

/// A check leaves out the tables of `std`, and the exact engine, which runs what was checked, had
/// zeros for them: a float was never done being written.
#[test]
fn the_tables_of_std_are_there_when_a_checked_program_runs() {
    let src = "use std.fmt\nuse std.num\n\nup fn main() -> i64 {\n    let x = num.parse_f64(\"2.5e30\") catch 0.0\n    fmt.println(\"{} {}\", x, 0.1 + 0.2)\n    return 0\n}\n";
    let (code, out, err) = rails("tables", src, &[]);
    assert_eq!((code, out.trim_end()), (0, "2500000000000000000000000000000 0.30000000000000004"), "{err}");
}

/// `mem.unfilled` leaves the memory unwritten here, where a `--debug` build fills it with a pattern.
#[test]
fn what_was_never_put_in_unfilled_room_is_not_read() {
    let src = "use std.mem\n\nup fn main() -> i64 {\n    var a = mem.unfilled[[16]i64]()\n    loop i in 0..5 { a[i] = i }\n    var s: i64 = 0\n    loop i in 0..5 { s += a[i] }\n    if s != 10 { return 1 }\n    if a[5] == 3 { return 2 }\n    return 0\n}\n";
    let (_, _, err) = rails("unfilled", src, &[]);
    assert!(err.contains("finding: the program uses a value read from memory that was never written") && err.contains("in main (p.str:9)") && err.matches("finding").count() == 1, "{err}");
}
