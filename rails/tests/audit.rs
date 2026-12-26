//! `audit` (REFERENCE.md §12; M332): what a release needs beyond correct code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn a_kit_is_audited_against_its_last_version_its_dependencies_and_the_licences_it_accepts() {
    let dir = std::env::temp_dir().join(format!("strata_rails_audit_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let store = dir.join("store");
    put(&store.join(r"gplkit\2.0\strata.toml"), "[package]\nname = \"gplkit\"\nversion = \"2.0\"\nkind = \"kit\"\nlicense = \"GPL-3.0-only\"\n");
    put(&store.join(r"gplkit\2.0\src\gpl.str"), "up fn twice(x: i64) -> i64 {\n    return x * 2\n}\n");
    put(&store.join(r"shapes\1.0\strata.toml"), "[package]\nname = \"shapes\"\nversion = \"1.0\"\nkind = \"kit\"\nlicense = \"MIT\"\n");
    put(
        &store.join(r"shapes\1.0\src\area.str"),
        "up type Rect = {\n    w: i64,\n    h: i64,\n}\n\nup fn area(r: Rect) -> i64 {\n    return r.w * r.h\n}\n\nup fn perimeter(r: Rect) -> i64 {\n    return 2 * (r.w + r.h)\n}\n",
    );
    put(&dir.join(r"shapes\strata.toml"), "[package]\nname = \"shapes\"\nversion = \"1.1\"\nkind = \"kit\"\nlicense = \"MIT\"\n\n[dependencies]\ngplkit = \"2.0\"\n\n[rails]\nlicenses = \"MIT OR Apache-2.0\"\n");
    put(
        &dir.join(r"shapes\src\area.str"),
        "use kit.gplkit.gpl\n\nup type Rect = {\n    w: i64,\n    h: i64,\n    name: str = \"\",\n}\n\nup fn area(r: Rect) -> i64 {\n    if r.w < 0 {\n        return 0\n    }\n    return r.w * r.h\n}\n\nup fn double_area(r: Rect) -> i64 {\n    return gpl.twice(area(r))\n}\n\ntest \"a rectangle's area\" {\n    assert(area(Rect { w: 2, h: 3 }) == 6)\n    assert(double_area(Rect { w: 1, h: 1 }) == 2)\n}\n",
    );
    let out = Command::new(RAILS)
        .args(["--audit", r"src\area.str"])
        .current_dir(dir.join("shapes"))
        .env("STRATA_HOME", home())
        .env("STRATA_KITSTORE", &store)
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert_eq!(out.status.code(), Some(0), "{err}");
    let want = [
        r"rails audit: finding: coverage: src\area.str: 3 of 4 lines of code reached (75%); not reached: line 11",
        "rails audit: build: the same ",
        "rails audit: finding: interface: against shapes 1.0, a breaking change: area: `up fn perimeter(r: Rect) -> i64` was removed",
        "rails audit: finding: interface: against shapes 1.0, a breaking change: area: `up type Rect = { w: i64, h: i64, }` became `up type Rect = { w: i64, h: i64, name: str = \"\", }`",
        "rails audit: interface: against shapes 1.0: 2 breaking changes, 1 declaration added",
        "rails audit: dependency: gplkit 2.0, installed",
        "rails audit: licence: shapes is offered under MIT",
        "rails audit: finding: licence: kit gplkit 2.0 is offered under GPL-3.0-only, which is not among the licences accepted (MIT OR Apache-2.0)",
        "rails audit: 4 findings",
    ];
    for w in want {
        assert!(err.contains(w), "missing: {w}\n--- got:\n{err}");
    }
}

/// BUG 608: a comment inside a type was a breaking change, and a constant that became a float, its
/// type not written, was none.
#[test]
fn an_interface_is_its_declarations_and_their_types_and_not_what_comments_say() {
    let dir = std::env::temp_dir().join(format!("strata_rails_audit_face_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let store = dir.join("store");
    let about = |version: &str| format!("[package]\nname = \"faces\"\nversion = \"{version}\"\nkind = \"kit\"\nlicense = \"MIT\"\n");
    let was = "up type Rect = {\n    // How wide.\n    w: i64, // in points\n    site: str = \"a//b\",\n}\n\nup let RATE = 5\n\nup let CORNER = Rect { w: 1 }\n\nup let SIDES = [1, 2, 3]\n";
    let now = "up type Rect = {\n    w: i64, // in pixels\n    // Where it is from.\n    site: str = \"a//c\",\n}\n\nup let RATE = 5.5\n\nup let CORNER = Rect { w: 2 }\n\nup let SIDES = [1, 2, 3, 4]\n";
    put(&store.join(r"faces\1.0\strata.toml"), &about("1.0"));
    put(&store.join(r"faces\1.0\src\a.str"), was);
    put(&dir.join(r"faces\strata.toml"), &about("1.1"));
    put(&dir.join(r"faces\src\a.str"), now);
    // BUG 766: one that imports another was looked up by the wrong number.
    let user = |many: &str| format!("use std.mem\nuse std.str\n\nup let MANY = {many}\n\nup fn none(s: str) -> bool {{\n    return str.starts_with(s, \"0\")\n}}\n");
    put(&store.join(r"faces\1.0\src\b.str"), &user("7"));
    put(&dir.join(r"faces\src\b.str"), &user("7.5"));
    let out = Command::new(RAILS)
        .args(["--audit", r"src\a.str"])
        .current_dir(dir.join("faces"))
        .env("STRATA_HOME", home())
        .env("STRATA_KITSTORE", &store)
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    for w in [
        "a: `up let RATE: i64` became `up let RATE: f64`",
        "a: `up let SIDES: [3]i64` became `up let SIDES: [4]i64`",
        "a: `up type Rect = { w: i64, site: str = \"a//b\", }` became `up type Rect = { w: i64, site: str = \"a//c\", }`",
        "b: `up let MANY: i64` became `up let MANY: f64`",
        "interface: against faces 1.0: 4 breaking changes, 0 declarations added",
    ] {
        assert!(err.contains(w), "missing: {w}\n--- got:\n{err}");
    }
}

/// BUG 726: a module of types and constants was "no test reaches it", which nothing could mend, and a
/// generic function no test uses, which is then not compiled, was not missed.
#[test]
fn a_module_without_code_and_a_generic_function_no_test_uses_are_told_apart() {
    let dir = std::env::temp_dir().join(format!("strata_rails_audit_unused_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    put(&dir.join("strata.toml"), "[package]\nname = \"bits\"\nversion = \"1.0\"\nkind = \"kit\"\nlicense = \"MIT\"\n");
    put(&dir.join(r"src\shape.str"), "up type Point = { x: i64, y: i64 }\n\nup let LIMIT: i64 = 4\n");
    put(&dir.join(r"src\more.str"), "up fn most[T](a: T, b: T) -> T {\n    if a > b { return a }\n    return b\n}\n\nup fn same[T](a: T) -> T {\n    return a\n}\n\nup fn nothing() {}\n\ntest \"same\" {\n    assert(same(3) == 3)\n}\n");
    let out = Command::new(RAILS)
        .args(["--audit", r"src\more.str"])
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_KITSTORE", dir.join("store"))
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(err.contains("rails audit: finding: coverage: src\\more.str: no test uses most (line 1)\n"), "{err}");
    assert!(err.contains("rails audit: coverage: src\\shape.str: it has no code to reach\n"), "{err}");
    assert!(!err.contains("every line of code reached") && err.contains("rails audit: 1 finding"), "{err}");
}
