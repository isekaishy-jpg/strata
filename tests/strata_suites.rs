//! Every Strata `test` block in the repository, run by `strata test --both`, in release and then in
//! `--debug` (REFERENCE.md §11), so that `cargo test --release` covers all of them.
//!
//! The files are those under `tests`, `std` and `kit` with a `test "..."` block. They run in
//! parallel on the machine's threads, except the audio suites, which use the sound device and run
//! one after another in a lane of their own.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The `.str` files under `dir` that hold a `test` block. `std/windows`, the generated Win32
/// bindings, holds none and is not read.
fn files_with_tests(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "windows") && path.parent().is_some_and(|p| p.ends_with("std")) {
                continue;
            }
            files_with_tests(&path, found);
        } else if path.extension().is_some_and(|e| e == "str")
            && std::fs::read_to_string(&path).is_ok_and(|text| text.lines().any(|line| line.starts_with("test \"")))
        {
            found.push(path);
        }
    }
}

/// Run `strata test --both` on one file; `Err` carries what it printed.
fn run(file: &Path) -> Result<(), String> {
    let root = repo_root();
    let relative = file.strip_prefix(&root).unwrap_or(file);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_strata"));
    cmd.arg("test").arg(relative).arg("--both").current_dir(&root).env_remove("STRATA_HOME");
    let out = cmd.output().map_err(|e| format!("failed to run strata: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
    ))
}

#[test]
fn every_strata_test_block_passes_in_both_builds() {
    let root = repo_root();
    let mut files = Vec::new();
    for dir in ["tests", "std", "kit"] {
        files_with_tests(&root.join(dir), &mut files);
    }
    assert!(files.len() > 20, "only {} files with tests were found", files.len());
    let is_audio = |f: &Path| f.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("audio_"));
    let (audio, shared): (Vec<PathBuf>, Vec<PathBuf>) = files.iter().cloned().partition(|f| is_audio(f));
    let total = files.len();
    let shared = Mutex::new(shared);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).max(2);
    std::thread::scope(|scope| {
        // The audio suites, one at a time.
        scope.spawn(|| {
            for file in &audio {
                if let Err(out) = run(file) {
                    failures.lock().unwrap().push((file.clone(), out));
                }
            }
        });
        for _ in 0..threads - 1 {
            scope.spawn(|| {
                loop {
                    let Some(file) = shared.lock().unwrap().pop() else { break };
                    if let Err(out) = run(&file) {
                        failures.lock().unwrap().push((file, out));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    let mut report = String::new();
    for (file, out) in &failures {
        report.push_str(&format!("==== {} ====\n{out}\n", file.strip_prefix(&root).unwrap_or(file).display()));
    }
    assert!(failures.is_empty(), "{} of {total} files failed:\n{report}", failures.len());
    eprintln!("{total} files passed in both builds");
}
