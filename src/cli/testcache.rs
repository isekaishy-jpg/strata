//! `strata test`'s caches (REFERENCE.md §11).
//!
//! A file's test program is kept, one for each file and build, in a folder under the system's
//! temporary folder, with the record `project::fresh` keeps beside a project's outputs: it is
//! built again only when the compiler, the request or a source file it was made from has
//! changed. The tests run from there, so an unchanged program is not even written again.
//!
//! Beside it is the list of its tests that passed, each with the fixtures it read and their
//! contents' hashes: such a test is not run again while the program and those files are
//! unchanged. Only passes are kept, as Go and Bazel do; `--no-cache` uses neither cache.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::Failure;
use crate::driver::{self, BuildRequest, TestInfo};
use crate::module::content_hash;
use crate::project::fresh;

/// A test program ready to run.
pub(super) struct TestProgram {
    /// Where it is.
    pub exe: PathBuf,
    pub tests: Vec<TestInfo>,
    /// A hash of its bytes, which the passes recorded beside it are for.
    pub program: u64,
    /// Whether it is kept in the cache; a program that is not is removed once it has run.
    pub cached: bool,
}

impl TestProgram {
    /// Remove the program, unless the cache keeps it.
    pub fn done(&self) {
        if !self.cached {
            let _ = fs::remove_file(&self.exe);
        }
    }

    /// Where the passes of this program are recorded: for the program as written, or for one of
    /// its mutants (`strata test --mutant n`), each of which passes or fails on its own.
    fn passes_path(&self, mutant: u64) -> PathBuf {
        if mutant == 0 { self.exe.with_extension("passed") } else { self.exe.with_extension(format!("m{mutant}.passed")) }
    }
}

/// Remove every record of passes kept beside `exe`: the program's own and each mutant's.
fn forget_passes(exe: &Path) {
    let _ = fs::remove_file(exe.with_extension("passed"));
    let (Some(dir), Some(stem)) = (exe.parent(), exe.file_stem().map(|s| s.to_string_lossy().into_owned())) else { return };
    let mutants = format!("{stem}.m");
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&mutants) && name.ends_with(".passed") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("strata-test-cache")
}

/// A fresh path for a program kept nowhere.
fn temporary_path(input: &Path) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let stem = input.file_stem().and_then(|s| s.to_str()).filter(|s| *s != "-").unwrap_or("stdin");
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{stem}_{}_{n}.exe", std::process::id()))
}

/// The test program for `request`, from the cache when it is still what a build would make, or
/// built (and with `cache`, kept). Source given in memory (`strata test -`) is kept under its
/// text's hash, which stands for the file it stands for.
pub(super) fn test_program(input: &Path, request: &BuildRequest, cache: bool) -> Result<TestProgram, Failure> {
    if !cache {
        let result = driver::build(request).map_err(Failure::failed)?;
        let bytes = result.bytes().expect("a test program was built");
        let exe = temporary_path(input);
        fs::write(&exe, bytes).map_err(|e| Failure::failed(format!("failed to write {}: {e}", exe.display())))?;
        let program = content_hash(bytes);
        return Ok(TestProgram { exe, tests: result.tests, program, cached: false });
    }
    // One place for each file and build, so that a new compiler replaces the program the old
    // one made rather than adding another; the record's key says which compiler made it.
    let entry = crate::locate::identity(&request.entry).unwrap_or_else(|_| request.entry.clone());
    let slot = content_hash(format!("{}|{}|{:?}", entry.display(), request.checks, request.product).as_bytes());
    let dir = cache_dir();
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("test");
    let exe = dir.join(format!("{stem}-{slot:016x}.exe"));
    let tests_path = exe.with_extension("tests");
    let mut key = request.key();
    if let Some(text) = &request.source {
        key ^= content_hash(text.as_bytes()).rotate_left(17);
    }
    if fresh::is_fresh(&exe, key)
        && let Some(tests) = fs::read_to_string(&tests_path).ok().and_then(|t| read_tests(&t))
        && let Ok(bytes) = fs::read(&exe)
    {
        return Ok(TestProgram { exe, tests, program: content_hash(&bytes), cached: true });
    }
    let result = driver::build(request).map_err(Failure::failed)?;
    let bytes = result.bytes().expect("a test program was built");
    let program = content_hash(bytes);
    let _ = fs::create_dir_all(&dir);
    // Written beside it and moved into place, so that another run never sees half a program.
    let part = temporary_path(input);
    let kept = fs::write(&part, bytes).is_ok() && fs::rename(&part, &exe).is_ok();
    if !kept {
        // In use by another run, or the folder cannot be written: run it from where it is.
        if !part.exists() {
            fs::write(&part, bytes).map_err(|e| Failure::failed(format!("failed to write {}: {e}", part.display())))?;
        }
        return Ok(TestProgram { exe: part, tests: result.tests, program, cached: false });
    }
    let _ = fs::write(&tests_path, write_tests(&result.tests));
    // Source given in memory is in the key, and is no file to read again.
    let mut inputs = result.inputs.clone();
    if request.source.is_some() {
        inputs.files.retain(|(path, _)| *path != request.entry && *path != entry);
    }
    let _ = fresh::write(&exe, key, bytes, &inputs);
    // Passes recorded for the program this one replaces, and for its mutants, are for that one.
    forget_passes(&exe);
    Ok(TestProgram { exe, tests: result.tests, program, cached: true })
}

/// Text with a tab, a line end or a backslash written as `\t`, `\n` or `\\`, so that it fits
/// in one field of one line.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// A test program's tests, a line each: whether it runs alone, then `-` or the text it
/// expects the program to stop with, then its name.
fn write_tests(tests: &[TestInfo]) -> String {
    let mut text = String::from("strata-tests 1\n");
    for t in tests {
        let expects = t.expects.as_deref().map_or("-".to_string(), |e| format!("+{}", escape(e)));
        text.push_str(&format!("{}\t{expects}\t{}\n", u8::from(t.isolated), escape(&t.name)));
    }
    text
}

fn read_tests(text: &str) -> Option<Vec<TestInfo>> {
    let mut lines = text.lines();
    if lines.next() != Some("strata-tests 1") {
        return None;
    }
    let mut tests = Vec::new();
    for line in lines {
        let mut fields = line.splitn(3, '\t');
        let isolated = fields.next()? == "1";
        let expects = match fields.next()? {
            "-" => None,
            e => Some(unescape(e.strip_prefix('+')?)),
        };
        tests.push(TestInfo { isolated, expects, name: unescape(fields.next()?) });
    }
    Some(tests)
}

/// The tests of a program that passed, each with the fixtures it read and their contents'
/// hashes then.
pub(super) struct Passes {
    tests: HashMap<String, Vec<(String, u64)>>,
}

impl Passes {
    /// The passes recorded for `program`, or for its `mutant` when that is not 0; none for another
    /// program or with no record.
    pub fn read(program: &TestProgram, mutant: u64) -> Passes {
        let mut tests = HashMap::new();
        if let Ok(text) = fs::read_to_string(program.passes_path(mutant)) {
            let mut lines = text.lines();
            if lines.next() == Some(format!("strata-passed {:016x}", program.program).as_str()) {
                for line in lines {
                    let mut fields = line.split('\t');
                    let Some(name) = fields.next() else { continue };
                    let fixtures = fields
                        .filter_map(|f| f.split_once(' '))
                        .filter_map(|(hash, path)| Some((unescape(path), u64::from_str_radix(hash, 16).ok()?)))
                        .collect();
                    tests.insert(unescape(name), fixtures);
                }
            }
        }
        Passes { tests }
    }

    /// No passes: for a run that keeps none.
    pub fn read_none() -> Passes {
        Passes { tests: HashMap::new() }
    }

    /// Whether `name` passed and the fixtures it read, named from `dir`, are as they were.
    pub fn holds(&self, name: &str, dir: &Path) -> bool {
        self.tests.get(name).is_some_and(|fixtures| {
            fixtures.iter().all(|(path, hash)| fs::read(dir.join(path)).is_ok_and(|bytes| content_hash(&bytes) == *hash))
        })
    }

    /// Record that `name` passed, having read `fixtures` (named from `dir`).
    pub fn passed(&mut self, name: &str, fixtures: &[String], dir: &Path) {
        let read: Vec<(String, u64)> =
            fixtures.iter().map(|f| (f.clone(), fs::read(dir.join(f)).map(|b| content_hash(&b)).unwrap_or(0))).collect();
        self.tests.insert(name.to_string(), read);
    }

    /// Forget `name`, which did not pass.
    pub fn failed(&mut self, name: &str) {
        self.tests.remove(name);
    }

    /// Keep the passes beside the program, as its own or its `mutant`'s.
    pub fn write(&self, program: &TestProgram, mutant: u64) {
        let mut text = format!("strata-passed {:016x}\n", program.program);
        let mut names: Vec<&String> = self.tests.keys().collect();
        names.sort();
        for name in names {
            text.push_str(&escape(name));
            for (path, hash) in &self.tests[name] {
                text.push_str(&format!("\t{hash:016x} {}", escape(path)));
            }
            text.push('\n');
        }
        let _ = fs::write(program.passes_path(mutant), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_list_reads_back_as_written() {
        let tests = vec![
            TestInfo { name: "plain".to_string(), isolated: false, expects: None },
            TestInfo { name: "tab\there\nand a line\\".to_string(), isolated: true, expects: Some("stop -".to_string()) },
            TestInfo { name: "-".to_string(), isolated: false, expects: Some(String::new()) },
        ];
        assert_eq!(read_tests(&write_tests(&tests)), Some(tests));
        assert_eq!(read_tests("strata-tests 2\n"), None);
    }
}
