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
