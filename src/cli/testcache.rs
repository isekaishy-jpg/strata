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

use crate::quick::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use super::Failure;
use crate::driver::{self, BuildRequest, TestInfo};
use crate::locate::plain;
use crate::module::content_hash;
use crate::project::fresh::{self, DAY, KEPT_FOR};
use crate::project::files;

/// A test program ready to run.
pub(super) struct TestProgram {
    /// Where it is.
    pub exe: PathBuf,
    pub tests: Vec<TestInfo>,
    /// A hash of its bytes, which the passes recorded beside it are for.
    pub program: u64,
    /// Whether it is kept in the cache; a program that is not is removed once it has run.
    pub cached: bool,
    /// Where the files that go with it are, as it is told (`project::files::told`).
    pub files: String,
    /// The cache's program, held for as long as it runs: its tests are started one after another, and
    /// another run, of the file as it is by then, would put its own in the place of it.
    _held: Option<fs::File>,
}

/// The program at `exe`, open so that nobody can replace or remove it. None where it is not there, or
/// is being replaced now.
fn hold(exe: &Path) -> Option<fs::File> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        const FILE_SHARE_READ: u32 = 1;
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
    }
    options.open(exe).ok()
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

fn told(exe: &Path, request: &BuildRequest, inputs: &crate::module::Inputs) -> Result<String, Failure> {
    let read: Vec<PathBuf> = inputs.files.iter().map(|f| f.0.clone()).collect();
    files::told(exe, request, &read).map_err(Failure::failed)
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
        let files = told(&exe, request, &result.inputs)?;
        return Ok(TestProgram { exe, tests: result.tests, program, cached: false, files, _held: None });
    }
    // One place for each file and build, so that a new compiler replaces the program the old
    // one made rather than adding another; the record's key says which compiler made it.
    let entry = crate::locate::identity(&request.entry).unwrap_or_else(|_| request.entry.clone());
    let slot = content_hash(format!("{}|{}|{:?}", entry.display(), request.checks, request.product).as_bytes());
    let dir = cache_dir();
    fresh::prune(&dir, KEPT_FOR, DAY);
    fresh::prune_what_is_of_no_file(&dir.join("times"), KEPT_FOR, DAY);
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("test");
    let exe = dir.join(format!("{stem}-{slot:016x}.exe"));
    let tests_path = exe.with_extension("tests");
    // A `--debug` test program's debug information is kept beside it, under the program's own
    // name here: two files of one name in different folders each have theirs (BUG 345).
    let pdb_path = request.debug_info.is_some().then(|| exe.with_extension("pdb"));
    let request = &BuildRequest {
        debug_info: pdb_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()),
        ..request.clone()
    };
    let mut key = request.key();
    if let Some(text) = &request.source {
        key ^= content_hash(text.as_bytes()).rotate_left(17);
    }
    if let Some(held) = hold(&exe)
        && fresh::is_fresh(&exe, key)
        && pdb_path.as_ref().is_none_or(|pdb| pdb.is_file())
        && let Some(tests) = fs::read_to_string(&tests_path).ok().and_then(|t| read_tests(&t))
        && let Ok(bytes) = fs::read(&exe)
    {
        // Used now: `prune` goes by the newest of a program's files.
        fresh::mark_used(&tests_path);
        let files = files::told(&exe, request, &fresh::files_read(&exe)).map_err(Failure::failed)?;
        return Ok(TestProgram { exe, tests, program: content_hash(&bytes), cached: true, files, _held: Some(held) });
    }
    let result = driver::build(request).map_err(Failure::failed)?;
    let bytes = result.bytes().expect("a test program was built");
    let program = content_hash(bytes);
    let _ = fs::create_dir_all(&dir);
    // Written beside it and moved into place, so that another run never sees half a program. One that
    // moved its own there since is found by what is held not being this one.
    let part = temporary_path(input);
    let moved = fs::write(&part, bytes).is_ok() && fs::rename(&part, &exe).is_ok();
    let held = if moved { hold(&exe) } else { None };
    let Some(held) = held.filter(|_| fs::read(&exe).is_ok_and(|there| there == bytes)) else {
        // In use by another run, or the folder cannot be written: run it from where it is.
        if !part.exists() {
            fs::write(&part, bytes).map_err(|e| Failure::failed(format!("failed to write {}: {e}", part.display())))?;
        }
        let files = told(&part, request, &result.inputs)?;
        return Ok(TestProgram { exe: part, tests: result.tests, program, cached: false, files, _held: None });
    };
    let _ = fs::write(&tests_path, write_tests(&result.tests));
    if let (Some(pdb_path), driver::Output::Linked { link, .. }) = (&pdb_path, &result.output)
        && let Some(pdb) = &link.pdb_bytes
    {
        let _ = fs::write(pdb_path, pdb);
    }
    // Source given in memory is in the key, and is no file to read again.
    let mut inputs = result.inputs.clone();
    if request.source.is_some() {
        inputs.files.retain(|(path, _)| *path != request.entry && *path != entry);
    }
    let _ = fresh::write(&exe, key, bytes, &inputs);
    // Passes recorded for the program this one replaces, and for its mutants, are for that one.
    forget_passes(&exe);
    let files = told(&exe, request, &inputs)?;
    Ok(TestProgram { exe, tests: result.tests, program, cached: true, files, _held: Some(held) })
}

/// Text with a tab, a backslash or a character of a line's end written as `\t`, `\\`, `\n` or `\r`, so
/// that it fits in one field of one line.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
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
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// A test program's tests, a line each: whether it runs alone, whether it is a `bench`, then `-` or the text it
/// expects the program to stop with, then its name.
fn write_tests(tests: &[TestInfo]) -> String {
    let mut text = String::from("strata-tests 2\n");
    for t in tests {
        let expects = t.expects.as_deref().map_or("-".to_string(), |e| format!("+{}", escape(e)));
        text.push_str(&format!("{}\t{}\t{expects}\t{}\n", u8::from(t.isolated), u8::from(t.bench), escape(&t.name)));
    }
    text
}

fn read_tests(text: &str) -> Option<Vec<TestInfo>> {
    let mut lines = text.lines();
    if lines.next() != Some("strata-tests 2") {
        return None;
    }
    let mut tests = Vec::new();
    for line in lines {
        let mut fields = line.splitn(4, '\t');
        let isolated = fields.next()? == "1";
        let bench = fields.next()? == "1";
        let expects = match fields.next()? {
            "-" => None,
            e => Some(unescape(e.strip_prefix('+')?)),
        };
        tests.push(TestInfo { isolated, bench, expects, name: unescape(fields.next()?) });
    }
    Some(tests)
}

/// What the timed runs of a bench took, in nanoseconds a round: the fastest, and the ones a quarter,
/// half and three quarters of the way from it to the slowest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Times {
    pub fastest: f64,
    pub quarter: f64,
    pub middle: f64,
    pub three_quarters: f64,
}

/// What each bench of a file took the last time, by its name and how many before it have that name.
pub(super) type LastTimes = HashMap<(String, usize), Times>;

/// Where the times of the benches of `input` are kept, or with another `what` other times: in a folder
/// of the cache's own, where they stay as long as the file they are of, for a time a year old is still
/// one to compare with.
fn times_path(input: &Path, what: &str) -> PathBuf {
    let entry = crate::locate::identity(input).unwrap_or_else(|_| input.to_path_buf());
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("bench");
    cache_dir().join("times").join(format!("{stem}-{:016x}.{what}", content_hash(entry.display().to_string().as_bytes())))
}

/// Keep `lines`, sorted, for `input` at `path`: after what they are and the file they are of.
fn keep(path: &Path, header: &str, input: &Path, mut lines: Vec<String>) {
    lines.sort();
    let of = crate::locate::identity(input).unwrap_or_else(|_| input.to_path_buf());
    let _ = path.parent().map(fs::create_dir_all);
    let _ = fs::write(path, format!("{header}\n{}\n{}", of.display(), lines.concat()));
}

const TIMES: &str = "strata-times 2";

/// The last times of the benches of `input`, none when there are none that can be read.
pub(super) fn read_times(input: &Path) -> LastTimes {
    let text = fs::read_to_string(times_path(input, "times")).unwrap_or_default();
    let mut lines = text.lines();
    if lines.next() != Some(TIMES) || lines.next().is_none() {
        return HashMap::default();
    }
    let one = |line: &str| {
        let fields: Vec<&str> = line.split('\t').collect();
        let &[name, nth, fastest, quarter, middle, three_quarters] = fields.as_slice() else { return None };
        let ns = |text: &str| text.parse::<f64>().ok();
        let times = Times { fastest: ns(fastest)?, quarter: ns(quarter)?, middle: ns(middle)?, three_quarters: ns(three_quarters)? };
        Some(((unescape(name), nth.parse().ok()?), times))
    };
    lines.filter_map(one).collect()
}

/// Keep `times` as the last of the benches of `input`.
pub(super) fn write_times(input: &Path, times: &LastTimes) {
    let lines = times
        .iter()
        .map(|((name, nth), t)| format!("{}\t{nth}\t{}\t{}\t{}\t{}\n", escape(name), t.fastest, t.quarter, t.middle, t.three_quarters))
        .collect();
    keep(&times_path(input, "times"), TIMES, input, lines);
}

/// How long each test of a file took when it last ran, in microseconds, by its name and how many
/// before it have that name. They outlive the program they were taken with, unlike its passes, so that
/// a profile's `under` still knows them after an edit.
pub(super) type Took = HashMap<(String, usize), u64>;

const TOOK: &str = "strata-took 2";

fn took_path(input: &Path, debug: bool) -> PathBuf {
    times_path(input, if debug { "debug.took" } else { "took" })
}

/// What is known of the times of the tests of `input` in one of its builds.
pub(super) fn read_took(input: &Path, debug: bool) -> Took {
    let text = fs::read_to_string(took_path(input, debug)).unwrap_or_default();
    let mut lines = text.lines();
    if lines.next() != Some(TOOK) || lines.next().is_none() {
        return Took::default();
    }
    let one = |line: &str| {
        let mut fields = line.split('\t');
        let (us, nth, name) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?, unescape(fields.next()?));
        Some(((name, nth), us))
    };
    lines.filter_map(one).collect()
}

/// Keep `took` for the tests of `input` in that build.
pub(super) fn write_took(input: &Path, debug: bool, took: &Took) {
    let lines = took.iter().map(|((name, nth), us)| format!("{us}\t{nth}\t{}\n", escape(name))).collect();
    keep(&took_path(input, debug), TOOK, input, lines);
}

/// The tests of a program that passed, each with the fixtures it read and their contents'
/// hashes then. A test is known by its name and, since a file may give one name to several
/// tests, by how many tests of that name come before it (BUG 342: kept by name alone, a test
/// that failed was taken as passed once another of its name had passed).
pub(super) struct Passes {
    tests: HashMap<(String, usize), Vec<(String, u64)>>,
}

/// For each of `tests`, how many before it have its name: with the name, what a test is known by
/// in the record of passes.
pub(super) fn same_name_before(tests: &[TestInfo]) -> Vec<usize> {
    let mut seen: HashMap<&str, usize> = HashMap::default();
    tests
        .iter()
        .map(|t| {
            let n = seen.entry(t.name.as_str()).or_insert(0);
            *n += 1;
            *n - 1
        })
        .collect()
}

/// What comes before an environment variable's name where it is kept among the files a test
/// read: no file's path starts so.
pub(super) const VARIABLE: &str = "env:";

/// And before the path of what it asked after, whether it is there and how large, and of a folder it listed.
pub(super) const LOOKED_AT: &str = "there:";
pub(super) const LISTED: &str = "folder:";

/// The state of something a test read, to tell later whether it is as it was: a file's
/// contents, a file's size, a folder's entries, where a link leads, or a variable's value, hashed; 0 for a file that is
/// not there (one the test wrote and took away again) or a variable that is not set. The variable `=`, a name none has,
/// is what variables there are.
fn state_of(read: &str, dir: &Path) -> u64 {
    let what_is = |found: fs::Metadata| if found.is_dir() { "folder".to_string() } else { found.len().to_string() };
    let state = |text: String| content_hash(text.as_bytes()) | 1;
    if read.strip_prefix(VARIABLE) == Some("=") {
        let mut names: Vec<String> = std::env::vars_os().map(|(name, _)| format!("{}\n", name.to_string_lossy())).collect();
        names.sort();
        state(names.concat())
    } else if let Some(name) = read.strip_prefix(VARIABLE) {
        std::env::var_os(name).map_or(0, |value| state(value.to_string_lossy().into_owned()))
    } else if let Some(path) = read.strip_prefix(LOOKED_AT) {
        let path = dir.join(path);
        let leads_to = fs::read_link(&path).ok();
        match (fs::metadata(&path).ok(), leads_to) {
            (None, None) => 0,
            (found, None) => state(found.map_or(String::new(), what_is)),
            (found, Some(to)) => state(format!("{} {}", found.map_or(String::new(), what_is), to.display())),
        }
    } else if let Some(path) = read.strip_prefix(LISTED) {
        fs::read_dir(dir.join(path)).map_or(0, |entries| {
            let mut entries: Vec<String> = entries.flatten().map(|e| format!("{} {}\n", e.metadata().map_or(String::new(), what_is), e.file_name().to_string_lossy())).collect();
            entries.sort();
            state(entries.concat())
        })
    } else {
        fs::read(dir.join(read)).map_or(0, |bytes| content_hash(&bytes) | 1)
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemTimeAsFileTime(time: *mut [u32; 2]);
}

/// The time as Windows would give it to a file written now: of its clock's last tick, up to 16 ms ago.
pub fn now_for_a_file() -> SystemTime {
    let mut t = [0u32; 2];
    unsafe { GetSystemTimeAsFileTime(&mut t) };
    // 100 ns each, from 1601; 1970 is 11,644,473,600 s after it.
    let ticks = u64::from(t[1]) << 32 | u64::from(t[0]);
    SystemTime::UNIX_EPOCH + Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100) - Duration::from_secs(11_644_473_600)
}

/// Whether what a test read (see `state_of`) has changed since `when`, or in the same tick of the clock: what is there now is then not what it read, or
/// may not be, for a later test of the run may have written it, or whoever is at the keyboard. Nor is it, perhaps, where nothing is there now and the
/// folder it would be in has changed: it may have been taken away. Not so with what the test made itself, or is in
/// what it made: `own`, named from `dir`.
fn changed_since(read: &str, dir: &Path, own: &[PathBuf], when: SystemTime) -> bool {
    // A folder's time is of its entries, and nothing is said of those but by its list.
    let new = |found: &fs::Metadata| if found.is_dir() { found.created() } else { found.modified() }.is_ok_and(|t| t >= when);
    if read.starts_with(VARIABLE) {
        false
    } else if let Some(gone) = Some(dir.join(read.strip_prefix(LOOKED_AT).or(read.strip_prefix(LISTED)).unwrap_or(read))).filter(|p| fs::symlink_metadata(p).is_err()) {
        // `fs.rmdir_all` names what it goes through as Windows wants a long path.
        let gone = plain(&gone);
        // The nearest folder that is there: with a file, its folder may have been taken away.
        !own.iter().any(|made| gone.starts_with(plain(made))) && gone.ancestors().skip(1).find_map(|p| fs::metadata(p).ok()).and_then(|m| m.modified().ok()).is_some_and(|t| t >= when)
    } else if let Some(path) = read.strip_prefix(LISTED) {
        let folder = dir.join(path);
        fs::metadata(&folder).and_then(|m| m.modified()).is_ok_and(|t| t >= when)
            || fs::read_dir(folder).is_ok_and(|entries| entries.flatten().filter_map(|e| e.metadata().ok()).any(|m| new(&m)))
    } else {
        fs::metadata(dir.join(read.strip_prefix(LOOKED_AT).unwrap_or(read))).is_ok_and(|m| new(&m))
    }
}

impl Passes {
    /// The passes recorded for `program`, or for its `mutant` when that is not 0; none for another
    /// program or with no record.
    pub fn read(program: &TestProgram, mutant: u64) -> Passes {
        let mut tests = HashMap::default();
        if let Ok(text) = fs::read_to_string(program.passes_path(mutant)) {
            let mut lines = text.lines();
            if lines.next() == Some(format!("strata-passed {:016x}", program.program).as_str()) {
                for line in lines {
                    let mut fields = line.split('\t');
                    let Some(name) = fields.next() else { continue };
                    // `#n`, with no space, is which test of that name; a fixture is `hash path`.
                    let fields: Vec<&str> = fields.collect();
                    let nth = fields.iter().find_map(|f| f.strip_prefix('#')?.parse::<usize>().ok()).unwrap_or(0);
                    let fixtures = fields
                        .iter()
                        .filter_map(|f| f.split_once(' '))
                        .filter_map(|(hash, path)| Some((unescape(path), u64::from_str_radix(hash, 16).ok()?)))
                        .collect();
                    tests.insert((unescape(name), nth), fixtures);
                }
            }
        }
        Passes { tests }
    }

    /// No passes: for a run that keeps none.
    pub fn read_none() -> Passes {
        Passes { tests: HashMap::default() }
    }

    /// Whether the test `name`, the one with `nth` of its name before it, passed and the files
    /// (named from `dir`) and environment variables it read are as they were.
    pub fn holds(&self, name: &str, nth: usize, dir: &Path) -> bool {
        self.tests.get(&(name.to_string(), nth)).is_some_and(|read| read.iter().all(|(what, state)| state_of(what, dir) == *state))
    }

    /// Record that `name` (see `holds`) passed in a run that began at `began` (`now_for_a_file`), having read `fixtures`: files, named from
    /// `dir`, and environment variables. It is not kept where one of them has changed since (see `changed_since`). `made` is what it made itself.
    pub fn passed(&mut self, name: &str, nth: usize, fixtures: &[String], made: &[PathBuf], dir: &Path, began: SystemTime) {
        let read: Vec<(String, u64)> = fixtures.iter().map(|f| (f.clone(), state_of(f, dir))).collect();
        // Asked after the states are taken: the tests after this one are running already.
        if fixtures.iter().any(|f| changed_since(f, dir, made, began)) {
            return self.failed(name, nth);
        }
        self.tests.insert((name.to_string(), nth), read);
    }

    /// Forget `name` (see `holds`), which did not pass.
    pub fn failed(&mut self, name: &str, nth: usize) {
        self.tests.remove(&(name.to_string(), nth));
    }

    /// Keep the passes beside the program, as its own or its `mutant`'s.
    pub fn write(&self, program: &TestProgram, mutant: u64) {
        let mut text = format!("strata-passed {:016x}\n", program.program);
        let mut names: Vec<&(String, usize)> = self.tests.keys().collect();
        names.sort();
        for key in names {
            text.push_str(&escape(&key.0));
            if key.1 > 0 {
                text.push_str(&format!("\t#{}", key.1));
            }
            for (path, hash) in &self.tests[key] {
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
    fn a_program_nothing_has_used_for_long_is_removed_and_the_rest_kept() {
        let dir = std::env::temp_dir().join(format!("strata_prune_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        let aged = |name: &str, days: u32| {
            let path = dir.join(name);
            fs::write(&path, b"x").unwrap();
            let at = std::time::SystemTime::now() - day * days;
            fs::File::options().append(true).open(&path).unwrap().set_modified(at).unwrap();
        };
        // An old program with its files; one as old whose list of tests was used yesterday.
        for name in ["gone-01.exe", "gone-01.exe.built", "gone-01.tests", "gone-01.passed", "gone-01.m7.passed", "gone-01.pdb"] {
            aged(name, 30);
        }
        for name in ["kept-02.exe", "kept-02.exe.built", "kept-02.passed"] {
            aged(name, 30);
        }
        aged("kept-02.tests", 1);
        aged("new-03.exe", 0);
        fresh::prune(&dir, KEPT_FOR, DAY);
        let mut left: Vec<String> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["kept-02.exe", "kept-02.exe.built", "kept-02.passed", "kept-02.tests", "new-03.exe", "pruned"]);
        // Looked through a moment ago: not again, whatever has aged since.
        aged("late-04.exe", 60);
        fresh::prune(&dir, KEPT_FOR, DAY);
        assert!(dir.join("late-04.exe").exists());
        fresh::prune(&dir, KEPT_FOR, std::time::Duration::ZERO);
        assert!(!dir.join("late-04.exe").exists());
        // Once the last look is a day old it is done again, and its time kept again (BUG 410): the
        // date of an empty file stays as it was when it is emptied.
        fs::write(dir.join("pruned"), b"").unwrap();
        fs::File::options().append(true).open(dir.join("pruned")).unwrap().set_modified(std::time::SystemTime::now() - day * 2).unwrap();
        fresh::prune(&dir, KEPT_FOR, DAY);
        let looked = fs::metadata(dir.join("pruned")).unwrap().modified().unwrap();
        assert!(looked.elapsed().unwrap_or_default() < day);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_times_of_benches_read_back_as_written() {
        let input = std::env::temp_dir().join(format!("strata_times_{}.str", std::process::id()));
        assert!(read_times(&input).is_empty());
        let mut times = LastTimes::default();
        times.insert(("a\tb".to_string(), 0), Times { fastest: 0.23, quarter: 0.24, middle: 1.0 / 3.0, three_quarters: 5e9 });
        times.insert(("a\tb".to_string(), 1), Times { fastest: 1.0, quarter: 2.0, middle: 3.0, three_quarters: 4.0 });
        write_times(&input, &times);
        assert_eq!(read_times(&input), times);
        fs::write(times_path(&input, "times"), "something else\n").unwrap();
        assert!(read_times(&input).is_empty());
        let _ = fs::remove_file(times_path(&input, "times"));
    }

    #[test]
    fn the_times_of_tests_read_back_as_written_for_each_build() {
        let input = std::env::temp_dir().join(format!("strata_took_{}.str", std::process::id()));
        let mut took = Took::default();
        took.insert(("a\tb\nc".to_string(), 0), 0);
        took.insert(("a\tb\nc".to_string(), 1), u64::MAX);
        write_took(&input, false, &took);
        assert_eq!(read_took(&input, false), took);
        assert!(read_took(&input, true).is_empty());
        let _ = fs::remove_file(took_path(&input, false));
    }

    #[test]
    fn bug571_times_go_with_the_file_they_are_of() {
        let dir = std::env::temp_dir().join(format!("strata_times_of_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        let put = |name: &str, text: String, days: u32| {
            fs::write(dir.join(name), text).unwrap();
            fs::File::options().append(true).open(dir.join(name)).unwrap().set_modified(std::time::SystemTime::now() - day * days).unwrap();
        };
        let here = dir.join("here.str");
        put("here.str", "\n".to_string(), 0);
        put("a.took", format!("{TOOK}\n{}\n5\t0\tx\n", here.display()), 400);
        put("b.took", format!("{TOOK}\n{}\n5\t0\tx\n", dir.join("gone.str").display()), 0);
        put("c.took", "strata-took 1\n5\t0\tx\n".to_string(), 20);
        put("d.took", "strata-took 1\n5\t0\tx\n".to_string(), 2);
        let left = || ["a.took", "b.took", "c.took", "d.took"].map(|name| dir.join(name).exists());
        fresh::prune_what_is_of_no_file(&dir, KEPT_FOR, DAY);
        assert_eq!(left(), [true, false, false, true]);
        fs::remove_file(&here).unwrap();
        fresh::prune_what_is_of_no_file(&dir, KEPT_FOR, DAY);
        assert_eq!(left(), [true, false, false, true]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_test_list_reads_back_as_written() {
        let tests = vec![
            TestInfo { name: "plain".to_string(), isolated: false, bench: true, expects: None },
            TestInfo { name: "tab\there\nand a line\\".to_string(), isolated: true, bench: false, expects: Some("stop -".to_string()) },
            TestInfo { name: "-".to_string(), isolated: false, bench: false, expects: Some(String::new()) },
        ];
        assert_eq!(read_tests(&write_tests(&tests)), Some(tests));
        assert_eq!(read_tests("strata-tests 3\n"), None);
    }

    /// BUG 749: a run's program is its own until it is done with it, whatever becomes of the file.
    #[test]
    fn a_program_is_not_replaced_while_a_run_has_it() {
        let input = std::env::temp_dir().join(format!("strata_held_{}.str", std::process::id()));
        let program = |n: i32| {
            fs::write(&input, format!("test \"one\" {{ assert({n} == {n}) }}\n")).unwrap();
            let request = BuildRequest::new(&input, driver::Product::Tests);
            test_program(&input, &request, true).unwrap_or_else(|_| panic!("it builds"))
        };
        let is_there = |p: &TestProgram| content_hash(&fs::read(&p.exe).unwrap()) == p.program;
        let first = program(1);
        let second = program(2);
        assert!(first.cached && !second.cached && first.exe != second.exe);
        assert!(is_there(&first) && is_there(&second));
        // Two runs may have one program, and the last of them lets it go.
        let again = program(1);
        assert!(again.cached && again.exe == first.exe);
        second.done();
        drop((first, again));
        let third = program(2);
        assert!(third.cached && is_there(&third));
        let kept = third.exe.clone();
        drop(third);
        for ending in ["exe", "exe.built", "tests"] {
            let _ = fs::remove_file(kept.with_extension(ending));
        }
        let _ = fs::remove_file(&input);
    }
}
