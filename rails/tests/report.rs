//! Rails' report (REFERENCE.md §12, "Levels"; M321): tests under rails, one result each, through the test
//! runner's protocol; findings with how to replay them; grouped leaks; and `--json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn rails(name: &str, source: &str, args: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("strata_rails_report_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("t.str"), source).unwrap();
    let out = Command::new(RAILS)
        .args(args)
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

const TESTS: &str = "use std.mem\n\n\
    extern \"kernel32.dll\" fn GetProcessHeap() -> ?*u8\n\
    extern \"kernel32.dll\" fn HeapAlloc(heap: ?*u8, flags: u32, bytes: u64) -> ?*u8\n\n\
    fn raw(n: u64) -> *u8 {\n    let p = HeapAlloc(GetProcessHeap(), 8, n)\n    if p == null { panic(\"no memory\") }\n    return p\n}\n\n\
    test \"sound\" {\n    assert(1 + 1 == 2)\n}\n\n\
    test \"past the end\" {\n    let p = raw(4)\n    p[4] = 1\n}\n\n\
    test \"its own assert\" {\n    var n: i64 = 3\n    assert(n == 4)\n}\n\n\
    test \"a stop it expects\" expects panic(\"gone\") {\n    panic(\"gone wrong\")\n}\n\n\
    test \"leaks three\" {\n    loop i in 0..3 {\n        let _ = raw(24)\n    }\n}\n";

#[test]
fn each_test_runs_on_its_own_and_gets_its_own_result() {
    let (code, out, err) = rails("tests", TESTS, &["--memory", "--exact", "--test", "t.str"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "", "{out}");
    assert!(err.contains("rails memory: test \"sound\" ... ok\n"), "{err}");
    assert!(
        err.contains("rails memory: test \"past the end\" ... finding: the program writes 1 byte at offset 4 of a heap block, which has 4; it was made in raw (t.str:7)\n    in __strata_test_"),
        "{err}"
    );
    assert!(err.contains("    replay: strata rails --memory --exact --test \"past the end\" t.str\n"), "{err}");
    assert!(err.contains("rails memory: test \"its own assert\" ... failed: n: 3\n") || err.contains("rails memory: test \"its own assert\" ... failed: t.str:20: assert(n == 4) failed"), "{err}");
    assert!(err.contains("rails memory: test \"a stop it expects\" ... ok\n"), "{err}");
    // A leak made many times at one place is one line.
    assert!(err.contains("rails memory: test \"leaks three\" ... passed, with findings\n"), "{err}");
    assert!(err.contains("rails memory: finding: 3 heap blocks of 24 bytes each were never freed; each was made in raw (t.str:7), called from") || err.contains("rails memory: finding: 3 heap blocks of 24 bytes each were never freed; each was made in raw (t.str:7)"), "{err}");
    assert!(err.contains("rails memory: 5 tests: 2 clean, 2 with findings, 1 failed on its own, 0 not checked to the end"), "{err}");
    // One test, by part of its name.
    let (code, _, err) = rails("one", TESTS, &["--memory", "--exact", "--test", "past", "t.str"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("test \"past the end\" ... finding") && !err.contains("test \"sound\""), "{err}");
    assert!(err.contains("rails memory: 1 test: 0 clean, 1 with findings, 0 failed on their own, 0 not checked to the end"), "{err}");
    let (code, _, err) = rails("none", TESTS, &["--memory", "--exact", "--test", "nothing like it", "t.str"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("t.str has no test whose name holds \"nothing like it\""), "{err}");
}

#[test]
fn json_gives_tools_the_same_report() {
    let (code, out, err) = rails("json", TESTS, &["--memory", "--exact", "--test", "--json", "t.str"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(err, "", "{err}");
    let j = out.trim();
    assert!(j.starts_with("{\"file\":\"t.str\",\"checks\":[\"memory\"],\"runs\":[{\"test\":\"sound\",\"status\":\"ok\",\"leaks\":[],\"not_checked\":[],\"instructions\":"), "{j}");
    assert!(j.contains("{\"test\":\"past the end\",\"status\":\"finding\",\"finding\":\"writes 1 byte at offset 4 of a heap block, which has 4; it was made in raw (t.str:7)\",\"stack\":[{\"function\":"), "{j}");
    assert!(j.contains("\"replay\":\"strata rails --memory --exact --test \\\"past the end\\\" t.str\""), "{j}");
    assert!(j.contains("\"leaks\":[{\"what\":\"a heap block\",\"size\":24,\"count\":3,\"made\":{\"function\":\"raw\",\"file\":\"t.str\",\"line\":7"), "{j}");
    assert_eq!(j.lines().count(), 1);
    // A program's output stays out of the JSON.
    let (code, out, _) = rails("jsonprog", "use std.io\n\nup fn main() -> i64 {\n    io.println(\"hello\")\n    return 3\n}\n", &["--memory", "--exact", "--json", "t.str"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("{\"file\":\"t.str\",\"checks\":[\"memory\"],\"runs\":[{\"test\":null,\"status\":\"exited\",\"exit_code\":3,\"leaks\":[]"), "{out}");
    assert!(!out.contains("hello"), "{out}");
}
