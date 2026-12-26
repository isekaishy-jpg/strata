//! The levels (REFERENCE.md §12, "Levels"; M333): run in a project's folder with no file, each level its
//! checks over the project's tests and its own steps, a manifest moving a check.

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
fn a_level_runs_over_a_project_that_uses_an_installed_kit() {
    let dir = std::env::temp_dir().join(format!("strata_rails_levels_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let store = dir.join("store");
    put(&store.join(r"twice\1.0\strata.toml"), "[package]\nname = \"twice\"\nversion = \"1.0\"\nkind = \"kit\"\nlicense = \"MIT\"\n");
    put(&store.join(r"twice\1.0\src\double.str"), "up fn twice(x: i64) -> i64 {\n    return x * 2\n}\n");
    let manifest = "[package]\nname = \"shapes\"\nversion = \"1.1\"\nkind = \"kit\"\nlicense = \"MIT\"\n\n[dependencies]\ntwice = \"1.0\"\n\n[rails]\nmemory = \"light\"\n";
    put(&dir.join(r"shapes\strata.toml"), manifest);
    put(
        &dir.join(r"shapes\src\area.str"),
        "use kit.twice.double\n\nup fn area(w: i64, h: i64) -> i64 {\n    return w * h\n}\n\nup fn double_area(w: i64, h: i64) -> i64 {\n    return double.twice(area(w, h))\n}\n\ntest \"a rectangle's area\" {\n    assert(area(2, 3) == 6)\n    assert(double_area(1, 1) == 2)\n}\n",
    );
    let rails_in = |folder: &str, args: &[&str]| {
        let out = Command::new(RAILS)
            .args(args)
            .current_dir(dir.join(folder))
            .env("STRATA_HOME", home())
            .env("STRATA_KITSTORE", &store)
            .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"))
    };
    let rails = |args: &[&str]| rails_in("shapes", args);
    let (code, err) = rails(&["light"]);
    let want = [
        // `memory`, moved to `light` by the manifest, over the tests, finding the installed kit.
        "rails memory: 1 test: 1 clean",
        "rails static: 0 findings, 0 hints",
        r"rails light: src\area.str: the tests in --debug: 1 passed, 0 failed",
        "rails light: no compiler warnings",
        "rails light: every file as `strata fmt` writes it (1)",
        "rails light: 0 findings beyond the checks",
    ];
    for w in want {
        assert!(err.contains(w), "missing: {w}\n--- got:\n{err}");
    }
    assert_eq!(code, Some(0), "{err}");
    assert!(!err.contains("rails moderate"), "{err}");
    // BUG 722: a file named from a folder of the project was looked for in its root, and "does not build".
    let (code, err) = rails_in(r"shapes\src", &["light", "area.str"]);
    assert!(code == Some(0) && err.contains("rails light: area.str: the tests in --debug: 1 passed, 0 failed"), "{err}");
    // A setting rails does not know is refused with its line.
    put(&dir.join(r"shapes\strata.toml"), &manifest.replace("memory = \"light\"", "memory = \"often\""));
    let (code, err) = rails(&["light"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("strata.toml:11: `memory` in [rails] is the level it runs at"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}
