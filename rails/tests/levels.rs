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

// BUG 936: a warning was told with the compiler's word for a mistake, and a tab in a test's name as a `t`.
#[test]
fn a_level_tells_what_fails_what_is_skipped_and_what_the_compiler_warns_of() {
    let dir = std::env::temp_dir().join(format!("strata_rails_levels_told_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    put(&dir.join("strata.toml"), "[package]\nname = \"p\"\n");
    put(
        &dir.join(r"src\main.str"),
        "use std.io\nuse std.testing\nfn half(a: i64) -> i64 { let q = 3  return a / 2 }\nfn main() { io.println_i64(half(8)) }\ntest \"fine\" { assert(half(4) == 2) }\ntest \"left out\" { testing.skip(\"no device\") }\ntest \"a\\t\\\"b\\\"\" { assert(half(4) == 3) }\n",
    );
    let out = Command::new(RAILS).args(["light", "--deny-findings"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    let want = [
        "rails light: finding: the test \"a\t\"b\"\" of src\\main.str failed in --debug\n",
        "rails light: src\\main.str: the tests in --debug: 1 passed, 1 failed, 1 skipped\n",
        "rails light: finding: a compiler warning: src\\main.str:3:26: unused variable 'q'",
        "rails light: finding: src\\main.str is not as `strata fmt` writes it",
        "rails light: 3 findings beyond the checks",
    ];
    for w in want {
        assert!(err.contains(w), "missing: {w}\n--- got:\n{err}");
    }
    assert!(!err.contains("error:") && out.status.code() != Some(0), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

// BUG 937: in a folder whose manifest is only a workspace, rails could check nothing, not even one file;
// and a DLL's build was not made twice.
#[test]
fn rails_in_a_workspaces_folder_checks_a_file_and_names_the_members() {
    let dir = std::env::temp_dir().join(format!("strata_rails_workspace_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let tested = "fn half(a: i64) -> i64 {\n    return a / 2\n}\n\ntest \"half\" {\n    assert(half(4) == 2)\n}\n";
    put(&dir.join("strata.toml"), "[workspace]\nmembers = [\"lib\", \"kit\"]\n");
    put(&dir.join(r"lib\strata.toml"), "[package]\nname = \"lib\"\nkind = \"dll\"\nlicense = \"MIT\"\n");
    put(&dir.join(r"lib\src\main.str"), "up fn f(a: i64) -> i64 {\n    return a\n}\n");
    put(&dir.join(r"kit\strata.toml"), "[package]\nname = \"kit\"\nkind = \"kit\"\n");
    put(&dir.join(r"kit\src\core.str"), tested);
    put(&dir.join("loose.str"), tested);
    let rails = |folder: &str, args: &[&str]| {
        let out = Command::new(RAILS).args(args).current_dir(dir.join(folder)).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"))
    };
    let (code, err) = rails("", &["light", "loose.str"]);
    assert!(code == Some(0) && err.contains("rails light: loose.str: the tests in --debug: 1 passed, 0 failed"), "{err}");
    let (code, err) = rails("", &["--audit", "loose.str"]);
    assert!(code == Some(0) && err.contains("rails audit: coverage: loose.str: every line of code reached (1)"), "{err}");
    let several = "this is a workspace, and rails checks one project at a time: run it in the folder of one (lib, kit)";
    let (code, err) = rails("", &["light"]);
    assert!(code == Some(1) && err.contains(several), "{err}");
    // BUG 939: neither a kit's module nor a DLL was checked without a `main`.
    let (code, err) = rails("kit", &["--static", "--memory"]);
    assert!(code == Some(0) && err.contains("rails memory: 1 test: 1 clean") && err.contains("rails static: 0 findings"), "{err}");
    let (code, err) = rails("lib", &["moderate"]);
    let none = "src\\main.str has no tests and is no program: only what needs nothing run is checked\n";
    assert!(code == Some(0) && err.contains(none) && err.contains("rails light: no compiler warnings") && err.contains("a reproducible build"), "{err}");
    let (code, err) = rails("lib", &["--memory"]);
    assert!(code == Some(1) && err == none, "{err}");
    let (code, err) = rails("lib", &["--audit"]);
    assert!(code == Some(0) && err.contains("rails audit: build: the same ") && err.contains("built twice"), "{err}");
    // A megakit is its members, too.
    put(&dir.join("strata.toml"), "[package]\nname = \"mega\"\nversion = \"1.0\"\nkind = \"megakit\"\n\n[workspace]\nmembers = [\"kit\"]\n");
    let (code, err) = rails("", &["--static"]);
    assert!(code == Some(1) && err.contains("run it in the folder of one (kit)"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}
