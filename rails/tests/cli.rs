//! `strata-rails` run as a program: its command line, and the lock to its compiler's build.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

// The repository, whose `std` a copy of rails outside it is pointed at.
fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("strata_rails_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(out: &Output) -> (String, String) {
    (String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"), String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"))
}

#[test]
fn with_nothing_asked_it_lists_the_levels_and_checks() {
    let out = Command::new(RAILS).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let (said, _) = text(&out);
    assert_eq!(out.status.code(), Some(0));
    for word in ["light", "moderate", "heavy", "full", "--memory", "--threads", "--native", "--static", "--audit", "--mutate"] {
        assert!(said.contains(&format!("\n  {word} ")), "{word}: {said}");
    }
    let out = Command::new(RAILS).arg("--version").output().unwrap();
    assert_eq!(text(&out).0, format!("strata-rails {} (compiler build {})\n", env!("CARGO_PKG_VERSION"), strata::BUILD));
}

#[test]
fn misuse_is_named_with_exit_code_2() {
    let out = Command::new(RAILS).args(["light", "--fast"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out).1.contains("strata-rails has no option '--fast'"));
}

#[test]
fn bug824_a_file_in_no_folder_is_named() {
    let dir = folder("bug824");
    for file in ["nofolder/x.str", "x.str"] {
        let out = Command::new(RAILS).args(["--memory", file]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
        let (_, err) = text(&out);
        assert!(out.status.code() == Some(1) && err.starts_with(&format!("{file}: error: failed to open source file: ")), "{err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_compiler_of_another_build_is_refused() {
    let out = Command::new(RAILS)
        .args(["--memory", "a.str"])
        .env("STRATA_RAILS_COMPILER_BUILD", "0123456789abcdef")
        .env("STRATA_RAILS_COMPILER", "C:\\tools\\strata.exe")
        .output()
        .unwrap();
    let (_, err) = text(&out);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains(&format!("strata-rails is from compiler build {}, but C:\\tools\\strata.exe is build 0123456789abcdef", strata::BUILD)), "{err}");

    // Run on its own, it asks the `strata.exe` beside it, here a program that is no compiler.
    let dir = folder("other");
    fs::copy(RAILS, dir.join("strata-rails.exe")).unwrap();
    fs::copy(RAILS, dir.join("strata.exe")).unwrap();
    let out = Command::new(dir.join("strata-rails.exe")).args(["--memory", "a.str"]).env_remove("STRATA_RAILS_COMPILER_BUILD").output().unwrap();
    let (_, err) = text(&out);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("strata.exe is build strata-rails"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_file_is_built_through_the_compiler_and_the_checks_named() {
    let dir = folder("file");
    fs::copy(RAILS, dir.join("strata-rails.exe")).unwrap();
    fs::write(dir.join("ok.str"), "up fn main() -> i64 {\n    return 0\n}\n").unwrap();
    fs::write(dir.join("bad.str"), "up fn main() -> i64 {\n    return nope\n}\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(dir.join("strata-rails.exe")).args(args).current_dir(&dir).env("STRATA_HOME", home()).env_remove("STRATA_RAILS_COMPILER_BUILD").output().unwrap()
    };
    // With no compiler beside it, rails runs with its own.
    let out = run(&["bad.str", "--static"]);
    let (_, err) = text(&out);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("bad.str") && err.contains("nope"), "{err}");
    let out = run(&["moderate", "--audit", "ok.str"]);
    let (_, err) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(err.starts_with("rails static: 0 findings, 0 hints\nrails native: the program ended with exit code 0\nrails audit: finding: coverage: ok.str has no tests\nrails audit: build: the same "), "{err}");
    // Then `moderate`'s own steps, and `light`'s below it; a file with no tests has none to run.
    assert!(err.contains("rails audit: 1 finding\nrails light: no compiler warnings\nrails light: every file as `strata fmt` writes it (1)\nrails moderate: a reproducible build: the same "), "{err}");
    assert!(err.ends_with("rails moderate: 0 findings beyond the checks\n"), "{err}");
    let out = run(&["--memory"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out).1.contains("needs the .str file to check"));
    let _ = fs::remove_dir_all(&dir);
}
