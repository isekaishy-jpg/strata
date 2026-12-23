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
        "rails static: finding: s.str:47: the program writes the module-level var `hits` in worker, which a thread runs, and other code reads it, with no atomic or lock between them",
        "rails static: finding: s.str:63: the program stops in checked_div on input the test \"dividing by zero stops\" gives it: an error the caller can handle would serve it better",
        "rails static: hint: s.str:52: `as` from i64 to u8 may cut the value short",
        "rails static: hint: s.str:55: `y` hides a variable of the same name outside this block",
        "rails static: 5 findings, 3 hints",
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
    assert!(err.contains("unchecked in a.str: 2 integer-to-pointer casts (0 of them arithmetic)") && err.contains("0 findings"), "{err}");
    // An `errdefer` does nothing for a `return` that is no error.
    let early = RIGHT.replace("    let x = try may(n)\n", "    let x = try may(n)\n    if x == 3 { return ok(x) }\n");
    let err = run("early", &early);
    assert!(err.contains("a.str:28: the program leaves the function here with `v`") && err.contains("1 finding,"), "{err}");
    let bare = RIGHT.replace("    guard.lock()\n", "").replace("    guard.unlock()\n", "");
    let err = run("bare", &bare);
    assert!(err.contains("the module-level var `total`"), "{err}");
}
