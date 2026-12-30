//! `static` (REFERENCE.md §12; M328): what is found without running the program.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

const SOURCE: &str = "use std.mem\nuse std.sync\nuse std.vec\n\ntype Guarded = {\n    m: sync.Mutex = sync.Mutex {},\n    n: i64 = 0,\n}\n\nvar hits: i64 = 0\n\nfn leaky() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(1)\n    return v.len\n}\n\nfn early(flag: bool) -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(2)\n    if flag {\n        return 0\n    }\n    v.free()\n    return 1\n}\n\nfn tidy() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    v.push(3)\n    return v.len\n}\n\nfn handed_on() -> vec.Vec[i64] {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(4)\n    return v\n}\n\nfn copies(g: *Guarded) -> i64 {\n    let c = g.*\n    return c.n\n}\n\nfn worker(p: *u8) -> u32 {\n    hits = hits + 1\n    return 0\n}\n\nfn narrow(x: i64) -> u8 {\n    let y = x as u8\n    let x2 = 5\n    if y > 0 {\n        let y = 1\n        return y as u8\n    }\n    return y\n}\n\nfn checked_div(a: i64, b: i64) -> i64 {\n    if b == 0 {\n        panic(\"division by zero\")\n    }\n    return a / b\n}\n\ntest \"a thread counts\" {\n    var unused: u8 = 0\n    let t = sync.spawn(worker, &unused)\n    t.join()\n    assert(hits >= 0)\n}\n\ntest \"dividing by zero stops\" expects panic(\"division by zero\") {\n    let _ = checked_div(1, 0)\n}\n\ntest \"the rest\" {\n    assert(leaky() == 1)\n    assert(early(false) == 1)\n    assert(tidy() == 1)\n    var h = handed_on()\n    h.free()\n    var g = Guarded {}\n    assert(copies(&g) == 0)\n    assert(narrow(3) == 3)\n}\n";

fn rails(args: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("strata_rails_static_{}_{}", args.len(), std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("s.str"), SOURCE).unwrap();
    let out = Command::new(RAILS).args(args).arg("s.str").current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

#[test]
fn findings_and_hints_are_seen_without_running_the_program() {
    let (code, _, err) = rails(&["--static", "--test"]);
    assert_eq!(code, 0, "{err}");
    let want = [
        "rails static: finding: s.str:13: the program makes `v`, a Vec[i64], and never frees it or hands it on",
        "rails static: finding: s.str:21: the program leaves the function here with `v`, the Vec[i64] made at line 19, not yet freed; `defer` its free where it is made",
        "rails static: finding: s.str:42: the program copies a Guarded by value, and the lock it holds with it: take its address instead",
        "rails static: finding: s.str:63: the program stops in checked_div on input the test \"dividing by zero stops\" gives it: an error the caller can handle would serve it better",
        "rails static: hint: s.str:52: `as` from i64 to u8 may cut the value short",
        "rails static: hint: s.str:55: `y` hides a variable of the same name outside this block",
        // It is joined before the read, and so no race (BUG 662).
        "rails static: hint: s.str:47: `hits`, a module-level var, is written here in worker, which a thread runs, and read by other code: a race unless that waits for the thread to end, or an atomic or a lock puts one after the other",
        "rails static: 4 findings, 4 hints",
    ];
    for w in want {
        assert!(err.contains(w), "missing {w}:\n{err}");
    }
    // A free deferred where the value is made, and a value handed back, are not findings.
    assert!(!err.contains("s.str:28") && !err.contains("s.str:35"), "{err}");
    let (_, out, _) = rails(&["--static", "--test", "--json"]);
    assert!(out.starts_with("{\"file\":\"s.str\",\"checks\":[\"static\"],\"findings\":[{\"file\":\"s.str\",\"line\":13,"), "{out}");
}

#[test]
fn a_value_made_in_an_arena_owes_no_free_of_its_own() {
    // BUG 359: `env.args(&arena)`, a Vec[str], was "never frees it or hands it on", though the
    // arena's `destroy` gives its memory back. One made from the heap, and an arena never
    // destroyed, are still found.
    let source = "use std.mem\nuse std.env\nuse std.vec\n\nfn in_arena() -> i64 {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    var a = env.args(&arena)\n    return a.len\n}\n\nfn from_heap() -> i64 {\n    var v = vec.Vec.new[str](&mem.heap)\n    v.push(\"x\")\n    return v.len\n}\n\nfn arena_kept() -> i64 {\n    var lost = mem.Arena.pages(4096)\n    return lost.cap\n}\n\nfn tidy() -> i64 {\n    var v = vec.Vec.new[str](&mem.heap)\n    defer v.free()\n    return v.len\n}\n\nfn main() {\n    let _ = in_arena() + from_heap() + arena_kept() + tidy()\n}\n";
    let dir = std::env::temp_dir().join(format!("strata_rails_static_arena_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.str"), source).unwrap();
    let out = Command::new(RAILS).args(["--static", "a.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    let lines: Vec<&str> = err.lines().filter(|l| l.contains("finding")).collect();
    assert_eq!(
        lines,
        [
            "rails static: finding: a.str:13: the program makes `v`, a Vec[str], and never frees it or hands it on",
            "rails static: finding: a.str:19: the program makes `lost`, a Arena, and never frees it or hands it on",
            "rails static: 2 findings, 0 hints",
        ],
        "{err}"
    );
}

#[test]
fn an_arena_by_another_name_and_a_guard_are_seen() {
    // BUG 723: a list made in `let a: mem.Allocator = &arena`, and a value freed by what a guard calls, were
    // "never frees it"; a foreign call in a guard was not counted.
    let source = "use std.fmt\nuse std.mem\nuse std.vec\n\nextern \"kernel32.dll\" fn GetTickCount() -> u32\n\ntype Bag = { n: i64 }\n\nfn Bag.new(n: i64) -> Bag { return Bag { n: n } }\nfn Bag.free(b: *Bag) { b.n = 0 }\nfn keep(b: *Bag) -> bool {\n    b.free()\n    return true\n}\n\nfn in_a_guard(x: i64) -> i64 {\n    var b = Bag.new(x)\n    return match x {\n        1 if keep(&b) => 5,\n        _ => 6,\n    }\n}\n\nfn guard_calls(x: i64) -> i64 {\n    match x {\n        1 if GetTickCount() > 0 => { return 1 }\n        _ => { return 2 }\n    }\n}\n\nfn by_name(n: i64) -> i64 {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    let a: mem.Allocator = &arena\n    var v = vec.Vec.new[i64](a)\n    v.push(n)\n    return v.len\n}\n\nfn by_pointer(n: i64) -> i64 {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    let p = &arena\n    var v = vec.Vec.new[i64](p)\n    v.push(n)\n    return v.len\n}\n\nfn never(n: i64) -> i64 {\n    let a: mem.Allocator = &mem.heap\n    var v = vec.Vec.new[i64](a)\n    v.push(n)\n    return v.len\n}\n\nfn main() {\n    fmt.println(\"{} {} {} {} {}\", in_a_guard(1), guard_calls(1), by_name(1), by_pointer(2), never(3))\n}\n";
    let dir = std::env::temp_dir().join(format!("strata_rails_static_names_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("n.str"), source).unwrap();
    let out = Command::new(RAILS).args(["--static", "n.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert_eq!(
        err,
        "rails static: finding: n.str:51: the program makes `v`, a Vec[i64], and never frees it or hands it on\n\
         rails static: unchecked in n.str: 0 integer-to-pointer casts (0 of them arithmetic), 1 foreign call\n\
         rails static: 1 finding, 0 hints\n"
    );
}

#[test]
fn a_generic_collection_is_must_free_though_the_program_frees_none() {
    // BUG 360: a type was must-free when the program held a `free` of it, and a generic
    // type's `free` is in the program only for the type arguments it is called with. The
    // program that freed no `Vec[i64]` was told nothing of the one it made.
    let source = "use std.mem\nuse std.vec\n\nfn leaky() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(1)\n    return v.len\n}\n\nfn main() {\n    let n = leaky()\n}\n";
    let dir = std::env::temp_dir().join(format!("strata_rails_static_generic_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("g.str"), source).unwrap();
    let out = Command::new(RAILS).args(["--static", "g.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("rails static: finding: g.str:5: the program makes `v`, a Vec[i64], and never frees it or hands it on"), "{err}");
    assert!(err.contains("rails static: 1 finding, 0 hints"), "{err}");
}

#[test]
fn a_bench_is_a_test_with_its_rounds_worked_once() {
    let dir = std::env::temp_dir().join(format!("rails_bench_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // `s` and `p` are read from outside the rounds, which hides nothing; `t` within them does.
    let src = "use std.testing\n\ntype P = { x: i64, y: i64 }\n\nbench \"b\" {\n    let s = \"text\"\n    let p = P { x: 1, y: 2 }\n    let n = 3\n    let t = 4\n    loop i in testing.rounds() {\n        let t = s.len + p.x * p.y + n\n        assert(t == 9)\n    }\n    assert(t == 4)\n}\n";
    fs::write(dir.join("b.str"), src).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(RAILS).args(args).arg("b.str").current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    };
    let said = run(&["--static", "--test"]);
    assert!(said.contains("b.str:11: `t` hides a variable of the same name outside this block") && said.contains("0 findings, 1 hint"), "{said}");
    for how in ["--memory", "--native"] {
        let said = run(&[how, "--test"]);
        assert!(said.contains("1 test: 1 clean"), "{said}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// BUG 543: a variable a reader-writer lock keeps, a value an `errdefer` frees, and casts in a function
/// of two instances.
const RIGHT: &str = r#"use std.mem
use std.vec
use std.sync

type Bad =
    | No

var total: i64 = 0
var guard: sync.RwLock = sync.RwLock {}

fn adds(p: *i64) -> u32 {
    guard.lock()
    total += 1
    guard.unlock()
    return 0
}

fn may(n: i64) -> i64 ! Bad {
    if n > 5 { return err(Bad.No) }
    return ok(n)
}

fn careful(n: i64) -> i64 ! Bad {
    var v = vec.Vec.new[i64](&mem.heap)
    errdefer v.free()
    v.push(n)
    let x = try may(n)
    v.free()
    return ok(x)
}

fn first[T](at: u64) -> T {
    let row = at as ^T
    let one = at as *T
    return row[0] + one.*
}

fn main() -> i64 {
    var x: i64 = 0
    var t = sync.spawn(adds, &x)
    t.join()
    guard.lock_read()
    let n = total
    guard.unlock_read()
    var a: i64 = 4
    var b: u8 = 4
    let c = first[i64]((&a) as u64) + first[u8]((&b) as u64) as i64
    return n + c + (careful(2) catch 0)
}
"#;

#[test]
fn what_a_lock_keeps_and_an_errdefer_frees_is_no_finding() {
    let run = |name: &str, text: &str| {
        let dir = std::env::temp_dir().join(format!("strata_rails_static_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.str"), text).unwrap();
        let out = Command::new(RAILS).args(["--static", "a.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let _ = fs::remove_dir_all(&dir);
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
    };
    let err = run("right", RIGHT);
    assert!(err.contains("unchecked in a.str: 2 integer-to-pointer casts (0 of them arithmetic)") && err.contains("0 findings") && !err.contains("module-level var"), "{err}");
    // BUG 815: nor is `[]` a cast from an integer, though made from one.
    let empty = RIGHT.replace("    let c = first[i64]", "    let none: []i64 = []\n    let c = none.len + first[i64]");
    assert!(empty != RIGHT);
    let err = run("empty", &empty);
    assert!(err.contains("unchecked in a.str: 2 integer-to-pointer casts (0 of them arithmetic)"), "{err}");
    // An `errdefer` does nothing for a `return` that is no error.
    let early = RIGHT.replace("    let x = try may(n)\n", "    let x = try may(n)\n    if x == 3 { return ok(x) }\n");
    let err = run("early", &early);
    assert!(err.contains("a.str:28: the program leaves the function here with `v`") && err.contains("1 finding,"), "{err}");
    let bare = RIGHT.replace("    guard.lock()\n", "").replace("    guard.unlock()\n", "");
    let err = run("bare", &bare);
    assert!(err.contains("hint: a.str:") && err.contains("`total`, a module-level var, is written here"), "{err}");
}

/// The ways out of a block that BUG 609 was blind to, one a function.
const WAYS_OUT: &str = r#"use std.mem
use std.vec

type E =
    | Bad

fn some(x: i64) -> i64 ! E {
    if x > 3 { return err(E.Bad) }
    return ok(x)
}

fn a1(x: i64) -> i64 {
    var v = vec.Vec.new[i64](&mem.heap)
    let n = some(x) catch { return 1 }
    v.push(n)
    v.free()
    return 0
}

fn a2(x: i64) -> i64 {
    loop i in 0..x {
        var v = vec.Vec.new[i64](&mem.heap)
        if i == 2 { continue }
        v.free()
    }
    return 0
}

fn a3(x: i64) -> i64 {
    loop i in 0..x {
        var v = vec.Vec.new[i64](&mem.heap)
        if i == 2 { break }
        v.free()
    }
    return 0
}

fn a4(x: i64) -> i64 {
    let n = some(x) catch {
        var w = vec.Vec.new[i64](&mem.heap)
        w.push(1)
        2
    }
    return n
}

fn a5(x: i64) -> i64 {
    var v = vec.Vec.new[i64](&mem.heap)
    let n = if x > 2 { 5 } else { return 7 }
    v.free()
    return n
}

fn a6(x: i64) -> i64 {
    var v = vec.Vec.new[i64](&mem.heap)
    let n = match x { 1 => 2, 2 => { return 4 }, _ => 9 }
    v.free()
    return n
}

fn hides(x: i64) -> i64 {
    let (a, b) = (x, 2)
    if x > 1 {
        let (a, c) = (3, 4)
        return a + c
    }
    return a + b
}

fn main() {
    let _ = a1(2) + a2(3) + a3(3) + a4(1) + a5(3) + a6(1) + hides(2)
}
"#;

/// The same shapes with nothing wrong.
const NO_WAY_OUT: &str = r#"use std.mem
use std.vec

type E =
    | Bad

fn some(x: i64) -> i64 ! E {
    if x > 3 { return err(E.Bad) }
    return ok(x)
}

fn make(x: i64) -> vec.Vec[i64] ! E {
    var v = vec.Vec.new[i64](&mem.heap)
    errdefer v.free()
    let n = try some(x)
    v.push(n)
    return ok(v)
}

fn given(x: i64) -> vec.Vec[i64] {
    return make(x) catch {
        var w = vec.Vec.new[i64](&mem.heap)
        w.push(1)
        w
    }
}

fn also(x: i64) -> vec.Vec[i64] {
    let v = if x > 1 {
        var w = vec.Vec.new[i64](&mem.heap)
        w.push(1)
        w
    } else {
        vec.Vec.new[i64](&mem.heap)
    }
    return v
}

fn freed(x: i64) -> i64 {
    var v = vec.Vec.new[i64](&mem.heap)
    let n = some(x) catch {
        v.free()
        return 1
    }
    v.free()
    return n
}

fn labelled(x: i64) -> i64 {
    var v = vec.Vec.new[i64](&mem.heap)
    'outer: loop i in 0..x {
        loop j in 0..x { if i + j == 2 { break 'outer } }
    }
    v.free()
    return 0
}

fn main() {
    var a = given(1)
    var b = also(2)
    let _ = (a.len + b.len + freed(1) + labelled(3))
    a.free()
    b.free()
}
"#;

#[test]
fn a_value_is_dropped_by_every_way_out_of_its_block() {
    let dir = std::env::temp_dir().join(format!("strata_rails_static_ways_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let said = |name: &str, source: &str| {
        fs::write(dir.join(name), source).unwrap();
        let out = Command::new(RAILS).args(["--static", name]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
    };
    let (bad, good) = (said("bad.str", WAYS_OUT), said("good.str", NO_WAY_OUT));
    let _ = fs::remove_dir_all(&dir);
    let at = |line: usize, what: &str| format!("bad.str:{line}: the program leaves {what} here with `v`, the Vec[i64] made at line {}", line - 1);
    let wanted = [
        at(14, "the function"),
        at(23, "the loop's round"),
        at(32, "the loop"),
        "bad.str:40: the program makes `w`, a Vec[i64], and never frees it or hands it on".to_string(),
        at(49, "the function"),
        at(56, "the function"),
        "bad.str:64: `a` hides a variable of the same name outside this block".to_string(),
        "6 findings, 1 hint".to_string(),
    ];
    for w in wanted {
        assert!(bad.contains(&w), "missing: {w}\n--- got:\n{bad}");
    }
    assert!(good.contains("0 findings, 0 hints"), "{good}");
}

/// What a thread writes, and where a test's input stops the program, inside values and a `defer`.
const IN_VALUES: &str = r#"use std.sync

type E =
    | Bad

var one: i64 = 0
var two: i64 = 0
var three: i64 = 0
var four: i64 = 0
var plain: i64 = 0

fn some(x: i64) -> i64 ! E {
    if x > 3 { return err(E.Bad) }
    return ok(x)
}

fn worker(p: *u8) -> u32 {
    plain = 1
    let a = some(9) catch {
        one = 1
        0
    }
    let b = if a > 0 {
        two = 1
        3
    } else {
        two = 2
        4
    }
    defer three = b
    let _ = match b {
        3 => {
            four = 1
            5
        },
        _ => {
            four = 2
            6
        },
    }
    return 0
}

fn stops(x: i64) -> i64 {
    return some(x) catch { panic("no such") }
}

fn also(x: i64) -> i64 {
    let y = if x > 3 { panic("too big") } else { 3 }
    return y
}

test "a thread" {
    var unused: u8 = 0
    let t = sync.spawn(worker, &unused)
    t.join()
    assert(one + two + three + four + plain >= 0)
}

test "one" expects panic("no such") { let _ = stops(9) }

test "two" expects panic("too big") { let _ = also(9) }

fn main() { }
"#;

#[test]
fn a_shared_write_or_a_stop_is_found_inside_a_value_too() {
    let dir = std::env::temp_dir().join(format!("strata_rails_static_values_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("g.str"), IN_VALUES).unwrap();
    let out = Command::new(RAILS).args(["--static", "--test", "g.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    for (line, var) in [(18, "plain"), (20, "one"), (24, "two"), (30, "three"), (33, "four")] {
        assert!(err.contains(&format!("hint: g.str:{line}: `{var}`, a module-level var, is written here in worker")), "{var}:\n{err}");
    }
    assert!(err.contains("g.str:45: the program stops in stops on input the test \"one\" gives it"), "{err}");
    assert!(err.contains("g.str:49: the program stops in also on input the test \"two\" gives it"), "{err}");
}

/// BUG 725: a test that expects a panic was told to free what it holds, which it never comes to.
#[test]
fn a_test_that_expects_a_panic_owes_no_free() {
    let source = "use std.mem\nuse std.vec\n\ntest \"stops\" expects panic(\"no such\") {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(1)\n    if v.len == 1 {\n        panic(\"no such\")\n    }\n}\n\ntest \"goes on\" {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(1)\n}\n";
    let dir = std::env::temp_dir().join(format!("strata_rails_static_expects_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("e.str"), source).unwrap();
    let out = Command::new(RAILS).args(["--static", "--test", "e.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("e.str:13: the program makes `v`") && !err.contains("e.str:5:") && err.contains("1 finding"), "{err}");
}

/// BUG 783: right programs that hand on, or free, what a value keeps by the address in it, or that never
/// come to where they would drop it; and wrong ones beside them.
const KEPT: &str = r#"use std.mem
use std.env
use std.fmt
use std.vec

type Buf = { at: ^u8, text: []u8, n: i64 }
type Kept = { p: ^u8, n: i64 }
type Two = { v: vec.Vec[i64], n: i64 }
fn make(n: i64) -> Buf {
    let p = mem.alloc_bytes(&mem.heap, n)
    return Buf { at: p, text: p[0..n], n: n }
}
fn Buf.free(b: *Buf) { mem.free_array(&mem.heap, b.at, b.n) }
fn two() -> Two { return Two { v: vec.Vec.new[i64](&mem.heap), n: 0 } }
fn Two.free(t: *Two) { t.v.free() }
var room: ?^u8 = null

// Right, each of them.
fn by_field(n: i64) -> ^u8 { let a = make(n) return a.at }
fn by_name(n: i64) -> Kept {
    let a = make(n)
    let p = a.at
    p[0] = 1
    return Kept { p: p, n: a.n }
}
fn stored() { let a = make(3) room = a.at }
fn by_hand() -> i64 { let a = make(3) let n = a.n mem.free_array(&mem.heap, a.text.ptr, a.n) return n }
fn a_part_freed() -> i64 { var t = two() t.v.push(4) let n = t.v.len t.v.free() return n }
fn serve(n: i64) {
    let a = make(n)
    'outer: loop {
        loop { if a.at[0] == 9 { break } if a.at[0] == 8 { continue 'outer } a.at[0] +%= 1 }
    }
}
fn ended() { let a = make(3) fmt.println("{}", a.n) env.exit(4) }
fn stopped() { let a = make(3) if a.n == 3 { panic("three") } else { env.exit(1) } }
// Wrong, each of them.
fn read_only() -> i64 { let w1 = make(3) let t = w1.text fmt.println("{}", t) return w1.n }
fn one_byte() -> u8 { let w2 = make(3) let p = w2.at return p[0] }
fn loop_ends() { let w3 = make(3) loop { if w3.at[0] == 0 { break } } }
fn left_first(n: i64) {
    let w4 = make(n)
    if n == 4 { return }
    loop { w4.at[0] = 1 }
}
up fn main() -> i64 {
    mem.free_array(&mem.heap, by_field(3), 3)
    mem.free_array(&mem.heap, by_name(3).p, 3)
    stored()
    let r = room
    if r != null { mem.free_array(&mem.heap, r, 3) }
    let n = by_hand() + a_part_freed() + read_only() + one_byte() as i64
    loop_ends()
    left_first(4)
    if n == 77 { serve(3) stopped() }
    ended()
    return 0
}
"#;

#[test]
fn what_is_handed_on_by_its_address_or_never_dropped_is_no_finding() {
    let dir = std::env::temp_dir().join(format!("strata_rails_static_kept_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("k.str"), KEPT).unwrap();
    let out = Command::new(RAILS).args(["--static", "k.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    for name in ["w1", "w2", "w3"] {
        assert!(err.contains(&format!("makes `{name}`, a Buf, and never frees it")), "{name}: {err}");
    }
    assert!(err.contains("leaves the function here with `w4`") && err.contains("static: 4 findings"), "{err}");
}

/// BUG 782: of the `panic`s a test expecting one could come to, each was said to be reached.
#[test]
fn only_the_panic_with_the_words_a_test_expects_is_reached() {
    let source = "fn check(n: i64) -> i64 {\n    if n < 0 { panic(\"below nothing\") }\n    if n > 100 { panic(\"too many\") }\n    return n\n}\nfn also(n: i64) -> i64 {\n    if n == 7 { panic(\"seven\") }\n    return check(n)\n}\ntest \"too many\" expects panic(\"too many\") { _ = also(101) }\nup fn main() -> i64 { return also(1) }\n";
    let dir = std::env::temp_dir().join(format!("strata_rails_static_words_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.str"), source).unwrap();
    let out = Command::new(RAILS).args(["--static", "--test", "p.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("p.str:3: the program stops in check") && err.contains("static: 1 finding,"), "{err}");
}

/// Each line that copies a lock, or makes what nothing frees, ends in `// !`.
const COPIED_AND_DROPPED: &str = r#"use std.fmt
use std.mem
use std.sync
use std.vec
type G = { m: sync.Mutex = sync.Mutex {}, n: i64 = 0 }
type R = { l: sync.RwLock = sync.RwLock {}, n: i64 = 0 }
type Many = { l: [2]sync.Mutex = [sync.Mutex {}; 2], n: i64 = 0 }
type Held = | Lock(sync.Mutex) | None
type K = { g: G }
type E = | Bad
var GG = G {}
fn made() -> G { return G { n: 1 } }
fn left_behind() -> G ! E {
    var g = G {}
    g.n = 2
    return ok(g)
}
fn given_back() -> G {
    return GG // !
}
fn behind(p: *G) -> G {
    return p.* // !
}
fn each(a: []G) {
    loop g in a { fmt.println("{}", g.n) } // !
    loop &g in a { g.n = 1 }
}
fn in_values(p: *G, b: bool) {
    var a = [p.*] // !
    a[0].n = 1
    let t = (p.*, 1) // !
    var k = K { g: p.* } // !
    k.g.n = t.1
    let o: ?G = p.* // !
    if o == null { return }
    var c = if b { p.* } else { made() } // !
    c.n = 2
}
fn matched(o: *?G, h: *Held) {
    match o.* {
        null => {}
        g => fmt.println("{}", g.n)
    } // ^
    match h.* { Lock(&l) => l.lock()  None => {} }
}
fn others(r: *R, m: *Many, h: *Held) {
    let a = r.* // !
    let b = m.* // !
    let c = h.* // !
    fmt.println("{} {}", a.n, b.n)
    match c { Lock(_) => {}  None => {} }
}
fn list() -> vec.Vec[i64] { return vec.Vec.new[i64](&mem.heap) }
fn maybe(b: bool) -> ?vec.Vec[i64] { return if b { list() } else { null } }
fn may(b: bool) -> vec.Vec[i64] ! E {
    if b { return err(E.Bad) }
    return ok(list())
}
fn pair() -> (vec.Vec[i64], i64) { return (list(), 1) }
fn choose(b: bool) {
    let v = if b { list() } else { list() } // !
    let w = match v.len { 0 => list()  _ => list() } // !
    fmt.println("{}", w.len)
}
fn may_be(b: bool) {
    let v = maybe(b) // !
    if v == null { return }
    fmt.println("{}", v.len)
}
fn may_be_freed(b: bool) {
    var v = maybe(b)
    if v != null { v.free() }
}
fn arms(b: bool) {
    match may(b) {
        ok(v) => fmt.println("{}", v.len)
        err(_) => {}
    } // ^
    match may(b) {
        ok(v) => {
            var it = v
            it.free()
        }
        err(_) => {}
    }
}
fn in_a_pair() {
    let (v, n) = pair() // !
    fmt.println("{} {}", v.len, n)
}
fn nameless() {
    fmt.println("{}", list().len) // !
    list().push(1) // !
}
fn beside(v: *vec.Vec[i64]) -> vec.Vec[i64] { return vec.Vec.new[i64](v.alloc) }
fn in_an_arena() {
    var room = mem.Arena.new(&mem.heap)
    defer room.destroy()
    var v = vec.Vec.new[i64](&room)
    v.push(1)
    var w = beside(&v)
    w.push(vec.Vec.new[i64](&room).len)
}
fn no_hints(n: i32) -> i64 {
    let _spare = n
    if n > 0 {
        let _spare = 1
        return n as i64
    }
    return 0
}
fn main() {
    var none: ?G = null
    matched(&none, &Held.None)
}
"#;

#[test]
fn a_lock_copied_and_a_value_dropped_are_seen_however_it_is_done() {
    // BUG 847.
    let dir = std::env::temp_dir().join(format!("strata_rails_static_copies_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("w.str"), COPIED_AND_DROPPED).unwrap();
    let out = Command::new(RAILS).args(["--static", "w.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    let mut found: Vec<usize> = err.lines().filter_map(|l| l.strip_prefix("rails static: finding: w.str:")?.split(':').next()?.parse().ok()).collect();
    found.dedup();
    let lines: Vec<&str> = COPIED_AND_DROPPED.lines().collect();
    // One of a `match` is told where the `match` begins, three lines up.
    let want: Vec<usize> = (0..lines.len()).filter_map(|i| if lines[i].ends_with("// !") { Some(i + 1) } else { lines[i].ends_with("// ^").then(|| i - 2) }).collect();
    assert_eq!(found, want, "{err}");
    assert!(err.contains(" 0 hints"), "{err}");
}

const LEFT_BEFORE: &str = r#"use std.mem
use std.vec
type E: u8 = | Bad = 1
fn may(n: i64) -> void ! E {
    if n > 3 {
        return err(E.Bad)
    }
    return ok()
}
fn deferred_late(n: i64) -> void ! E {
    var v = vec.Vec.new[i64](&mem.heap)
    try may(n) // !
    defer v.free()
    v.push(n)
    return ok()
}
fn round(n: i64) {
    loop i in 0..n {
        var v = vec.Vec.new[i64](&mem.heap)
        if i == 3 { // !
            continue
        }
        defer v.free()
        v.push(i)
    }
}
fn handed_on(n: i64) -> vec.Vec[i64] ! E {
    var v = vec.Vec.new[i64](&mem.heap)
    v.push(n)
    try may(n) // !
    return ok(v)
}
fn handed_on_well(n: i64) -> vec.Vec[i64] ! E {
    var v = vec.Vec.new[i64](&mem.heap)
    errdefer v.free()
    v.push(n)
    try may(n)
    return ok(v)
}
fn only_errors(n: i64) -> void ! E {
    if n > 5 {
        var v = vec.Vec.new[i64](&mem.heap)
        errdefer v.free()
        v.push(n)
        return err(E.Bad)
    }
    return ok()
}
fn main() {
    deferred_late(1) catch |_e| { }
    round(2)
    var a = handed_on(1) catch |_e| { return }
    a.free()
    var b = handed_on_well(1) catch |_e| { return }
    b.free()
    only_errors(1) catch |_e| { }
}
"#;

#[test]
fn a_way_out_before_the_defer_or_the_handing_on_is_seen() {
    // BUG 938.
    let dir = std::env::temp_dir().join(format!("strata_rails_static_left_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("w.str"), LEFT_BEFORE).unwrap();
    let out = Command::new(RAILS).args(["--static", "w.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    let found: Vec<usize> = err.lines().filter_map(|l| l.strip_prefix("rails static: finding: w.str:")?.split(':').next()?.parse().ok()).collect();
    let want: Vec<usize> = LEFT_BEFORE.lines().enumerate().filter(|(_, l)| l.ends_with("// !")).map(|(i, _)| i + 1).collect();
    assert_eq!(found, want, "{err}");
    assert!(err.contains("not yet freed; `defer` its free where it is made") && err.contains("neither freed nor handed on; free it first, or `errdefer` its free where it is made"), "{err}");
}
