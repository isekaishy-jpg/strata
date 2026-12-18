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
        r"rails audit: finding: coverage: src\area.str: 3 of 4 statements reached (75%); not reached: line 11",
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
