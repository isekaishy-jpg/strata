//! `native` (REFERENCE.md §12; M327): the real program, built with rails' own copies of the `std`
//! modules that allocate and lock (`rails/std/`, compiled into rails) in place of `std`'s, and
//! run for real. Rails' `mem` puts every heap block and arena allocation against a guard page and
//! keeps freed blocks unmapped for a while; rails' `sync` checks who releases a lock and the order
//! locks are taken in. A finding stops the program, which writes `rails native: ...` and its
//! stack; rails reads them into its report. Fast enough for programs the exact engine cannot run,
//! less exact than `memory`.

use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use strata::driver::{BuildRequest, Product};

use crate::exact::memory::Place;
use crate::report::{Run, Status};

/// Rails' `std` modules: each replaces the one of the same name.
pub const MODULES: &[(&str, &str)] = &[
    ("mem.str", include_str!("../../std/mem.str")),
    ("sync.str", include_str!("../../std/sync.str")),
    ("fs.str", include_str!("../../std/fs.str")),
    ("mmap.str", include_str!("../../std/mmap.str")),
    ("pipe.str", include_str!("../../std/pipe.str")),
    ("proc.str", include_str!("../../std/proc.str")),
    ("testrun.str", include_str!("../../std/testrun.str")),
];

/// The toolchain's `std` with rails' modules written over it, made once for each `std` and each
/// rails: a folder in the temporary folder, named by a hash of both.
pub fn overlay(std_dir: &Path) -> Result<PathBuf, String> {
    let mut files = Vec::new();
    list(std_dir, std_dir, &mut files).map_err(|e| format!("reading {}: {e}", std_dir.display()))?;
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (rel, meta) in &files {
        rel.hash(&mut h);
        meta.hash(&mut h);
    }
    for (name, text) in MODULES {
        name.hash(&mut h);
        text.hash(&mut h);
    }
    let root = std::env::temp_dir().join(format!("strata_rails_std_{:016x}", h.finish()));
    let done = root.join("std");
    // What clears a temporary folder takes the files that have not been used for a while, one by one.
    let whole = || done.join(".complete").is_file() && files.iter().all(|(rel, _)| done.join(rel).is_file());
    if whole() {
        return Ok(done);
    }
    let building = std::env::temp_dir().join(format!("strata_rails_std_{:016x}_{}", h.finish(), std::process::id()));
    let _ = std::fs::remove_dir_all(&building);
    let into = building.join("std");
    for (rel, _) in &files {
        let to = into.join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let from = std_dir.join(rel);
        // A link where the folder allows one: nothing copied.
        if std::fs::hard_link(&from, &to).is_err() {
            std::fs::copy(&from, &to).map_err(|e| format!("copying {}: {e}", from.display()))?;
        }
    }
    for (name, text) in MODULES {
        let to = into.join(name);
        let _ = std::fs::remove_file(&to);
        std::fs::write(&to, text).map_err(|e| e.to_string())?;
    }
    std::fs::write(into.join(".complete"), b"").map_err(|e| e.to_string())?;
    // Another rails may have made it meanwhile, or part of one is left: what is not there is put
    // there, and either is the same.
    if std::fs::rename(&building, &root).is_err() {
        for rel in files.iter().map(|(rel, _)| rel.as_path()).chain([Path::new(".complete")]) {
            let to = done.join(rel);
            if !to.is_file() {
                if let Some(parent) = to.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::rename(into.join(rel), &to);
            }
        }
        let _ = std::fs::remove_dir_all(&building);
    }
    if whole() { Ok(done) } else { Err(format!("could not make rails' std in {}", root.display())) }
}

// Every file under `dir`, relative to `root`, with its size and time.
fn list(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, (u64, u128))>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let meta = e.metadata()?;
        if meta.is_dir() {
            list(root, &p, out)?;
        } else {
            let time = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            out.push((p.strip_prefix(root).unwrap_or(&p).to_path_buf(), (meta.len(), time)));
        }
    }
    Ok(())
}

/// What one real run did: its exit code (`None` if killed), output and errors.
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

/// Copy what `from` gives to `to` as it comes, and give all of it back.
fn pass_on(mut from: impl Read, mut to: Option<impl Write>) -> Vec<u8> {
    let mut all = Vec::new();
    let mut b = [0; 4096];
    while let Ok(n @ 1..) = from.read(&mut b) {
        all.extend_from_slice(&b[..n]);
        if let Some(to) = &mut to {
            let _ = to.write_all(&b[..n]).and_then(|()| to.flush());
        }
    }
    all
}

/// The start of what rails' `std` says when it stops the program.
const STOPS: [&str; 2] = ["rails native: the program ", "rails compiled: the program "];
/// What it says besides: a block never freed, and what it does not check.
const LEAK: &str = "rails leak: ";
const NOTE: &str = "rails note: ";

/// A program's errors as they come, a line at a time, without what rails' `std` says among them:
/// that is the report's to tell.
struct Errors {
    line: Vec<u8>,
    stopped: bool,
}

impl Write for Errors {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        for part in b.split_inclusive(|c| *c == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                self.say();
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Errors {
    fn say(&mut self) {
        let line = std::mem::take(&mut self.line);
        let find = |lead: &str| line.windows(lead.len()).position(|w| w == lead.as_bytes());
        let stop = STOPS.iter().filter_map(|l| find(l)).min();
        // The program may have written the start of the line.
        let own = [stop, find(LEAK), find(NOTE)].into_iter().flatten().min();
        if !self.stopped {
            let _ = std::io::stderr().write_all(&line[..own.unwrap_or(line.len())]);
        }
        self.stopped |= stop.is_some();
    }
}

impl Drop for Errors {
    fn drop(&mut self) {
        self.say();
    }
}

/// Run `exe` in `dir`. Given `stdin`, it reads that, and rails' own standard input otherwise; with
/// `shown`, what it writes is passed on as it comes.
fn run_exe(exe: &Path, dir: &Path, args: &[String], env: &[(&str, String)], stdin: Option<String>, shown: bool, limit: Duration) -> Ran {
    let mut cmd = Command::new(exe);
    let input = if stdin.is_some() { Stdio::piped() } else { Stdio::inherit() };
    cmd.args(args).current_dir(dir).stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let Ok(mut child) = cmd.spawn() else {
        return Ran { code: None, out: String::new(), err: format!("could not start {}", exe.display()) };
    };
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(stdin.unwrap_or_default().as_bytes());
    }
    let (o, e) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let ro = std::thread::spawn(move || pass_on(o, shown.then(std::io::stdout)));
    let re = std::thread::spawn(move || pass_on(e, shown.then(|| Errors { line: Vec::new(), stopped: false })));
    let t0 = Instant::now();
    let code = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status.code();
        }
        if t0.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).replace("\r\n", "\n");
    Ran { code, out: text(ro.join().unwrap_or_default()), err: text(re.join().unwrap_or_default()) }
}

/// A run's finding, if rails' `std` stopped it (`native`'s, or the compiled engine's): what the
/// program did, and its stack.
fn finding(err: &str) -> Option<(String, Vec<Place>)> {
    let (at, lead) = STOPS.iter().filter_map(|l| err.find(l).map(|at| (at, l.len()))).min()?;
    let line = err[at + lead..].lines().next().unwrap_or("").trim().to_string();
    let mut stack = Vec::new();
    if let Some(s) = err[at..].find("the stack, innermost first:") {
        for l in err[at + s..].lines().skip(1) {
            let Some(place) = l.strip_prefix("    ") else { break };
            let (file, line) = place.rsplit_once(':').unwrap_or((place, "0"));
            stack.push(Place { function: "".into(), file: file.into(), line: line.trim().parse().unwrap_or(0), from: None });
        }
    }
    // Rails' own frames (the fault's handler, its checks) come first: the program's follow.
    let own = |p: &Place| MODULES.iter().any(|(name, _)| *p.file == **name);
    let first = stack.iter().position(|p| !own(p)).unwrap_or(0);
    stack.drain(..first);
    Some((line, stack))
}

/// The blocks the compiled engine's heap said were never freed, as the program's `main`
/// returned: a line `rails leak: <bytes>` each. It keeps no record of where a block was made
/// (the exact engine's to say), so each is a leak made at no known place.
fn leaks(err: &str) -> Vec<(String, usize, Place)> {
    err.lines()
        .filter_map(|line| line.split_once(LEAK)?.1.trim().parse::<usize>().ok())
        .map(|size| ("a heap block".to_string(), size, Place { function: "".into(), file: "".into(), line: 0, from: None }))
        .collect()
}

/// One run as the report tells it.
fn report_run(test: Option<(&str, usize, Option<&str>)>, ran: &Ran, replay: String) -> Run {
    let mut run = Run {
        test: test.map(|t| t.0.to_string()),
        status: Status::Ok,
        finding: None,
        stack: Vec::new(),
        leaks: Vec::new(),
        unchecked: ran.err.lines().filter_map(|l| l.split_once(NOTE)).map(|l| l.1.to_string()).collect(),
        instructions: 0,
        replay,
        orders: None,
    };
    if let Some((what, stack)) = finding(&ran.err) {
        run.status = Status::Finding;
        run.finding = Some(what);
        run.stack = stack;
        return run;
    }
    run.leaks = crate::report::group_leaks(&leaks(&ran.err));
    // The engine that says where each was made is the one to run it on again.
    if !run.leaks.is_empty() && !run.replay.contains(" --exact") {
        run.replay = run.replay.replacen(" --memory", " --memory --exact", 1).replacen(" --threads", " --threads --exact", 1);
    }
    let said = || crate::report::last_said(&ran.out, &ran.err);
    run.status = match (ran.code, test) {
        (None, _) => Status::Failed("it ran out of time".to_string()),
        (Some(0), None) => Status::Ok,
        (Some(c), None) => Status::Exited(c as i64),
        (Some(_), Some(_)) if let Some(ended) = crate::report::ended_itself(&ran.out, said) => ended,
        (Some(_), Some((_, i, expects))) => {
            let passed = ran.out.contains(&format!("\u{2}T={i}\n"));
            match (passed, expects) {
                (true, None) => Status::Ok,
                (false, Some(text)) if ran.out.contains(text) || ran.err.contains(text) => Status::Ok,
                (true, Some(text)) => Status::Failed(format!("it ran to its end, but it expects the program to stop saying \"{text}\"")),
                (false, _) => Status::Failed(said()),
            }
        }
    };
    run
}

/// What a real run checks: `native`, or `memory` or `threads` on the compiled engine (M334, M339),
/// the same build through the compiled engine's pass.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Native,
    Memory,
    Threads,
}

/// Run `native` on `file`: the program, or with `tests` each test in a process of its own; or, by
/// `engine`, `memory` or `threads` on the compiled engine. With `quiet` a program's output is not
/// passed on: the report is for tools.
pub fn check(file: &Path, tests: Option<Option<String>>, args: &[String], shown: &str, engine: Engine, quiet: bool) -> Result<Vec<Run>, String> {
    let mut libraries = strata::project::libraries_for(file)?.ok_or("the toolchain's std was not found")?;
    let original = libraries.std.clone();
    libraries.std = overlay(&original)?;
    // A file of the toolchain's `std` that rails does not replace is built from the overlay's link
    // to it: the same file, so the module it is also imported as (`std.reflect`, which the
    // compiler loads for `type_info`) is the same module, not a second one.
    let in_overlay = std::fs::canonicalize(file).ok().zip(std::fs::canonicalize(&original).ok()).and_then(|(f, std)| {
        let rel = f.strip_prefix(&std).ok()?.to_path_buf();
        let replaced = MODULES.iter().any(|(name, _)| Path::new(name) == rel);
        (!replaced).then(|| libraries.std.join(rel))
    });
    let file = in_overlay.as_deref().unwrap_or(file);
    let product = if tests.is_some() { Product::Tests } else { Product::Program };
    let extra_pass = match engine {
        Engine::Native => None,
        Engine::Memory => Some(strata::driver::ExtraPass { name: "rails compiled".to_string(), run: std::sync::Arc::new(crate::compiled::pass) }),
        Engine::Threads => Some(strata::driver::ExtraPass { name: "rails compiled threads".to_string(), run: std::sync::Arc::new(crate::compiled::pass_threads) }),
    };
    let request = BuildRequest { libraries: Some(libraries), extra_pass, ..crate::request_for(file, product)? };
    let flag = match engine {
        Engine::Native => "--native",
        Engine::Memory => "--memory",
        Engine::Threads => "--threads",
    };
    let built = strata::driver::build(&request).map_err(|d| d.to_string())?;
    let temp = std::env::temp_dir().join(format!("strata_rails_native_{}", std::process::id()));
    std::fs::create_dir_all(&temp).map_err(|e| e.to_string())?;
    let exe = temp.join(file.file_stem().map_or("program".into(), |s| s.to_string_lossy().into_owned()) + ".exe");
    std::fs::write(&exe, built.bytes().ok_or("the program was not made")?).map_err(|e| e.to_string())?;
    let read: Vec<PathBuf> = built.inputs.files.iter().map(|f| f.0.clone()).collect();
    let files = (strata::project::files::TOLD, strata::project::files::told(&exe, &request, &read)?);
    let here = std::env::current_dir().unwrap_or_default();
    let folder = file.parent().map(Path::to_path_buf).unwrap_or_else(|| here.clone());
    let root = strata::project::Project::find(&folder).ok().flatten().map(|p| p.root).unwrap_or_else(|| here.clone());
    let mut runs = Vec::new();
    match tests {
        None => {
            let ran = run_exe(&exe, &here, args, std::slice::from_ref(&files), None, !quiet, Duration::from_secs(600));
            let quoted: String = args.iter().map(|a| format!(" {}", crate::quoted(a))).collect();
            let tail = if args.is_empty() { String::new() } else { format!(" --{quoted}") };
            runs.push(report_run(None, &ran, format!("strata rails {flag} {}{tail}", crate::quoted(shown))));
        }
        Some(wanted) => {
            for (i, t) in built.tests.iter().enumerate() {
                if wanted.as_ref().is_some_and(|w| !t.name.contains(w.as_str())) {
                    continue;
                }
                let env = [("STRATA_TEST_RUNNER", "1".to_string()), ("STRATA_TEST_TEMP", temp.join("t").display().to_string()), files.clone()];
                let ran = run_exe(&exe, &root, &[], &env, Some(format!("{i}\n")), false, Duration::from_secs(600));
                let replay = format!("strata rails {flag} --test {} {}", crate::quoted(&t.name), crate::quoted(shown));
                runs.push(report_run(Some((&t.name, i, t.expects.as_deref())), &ran, replay));
            }
            if runs.is_empty() {
                let _ = std::fs::remove_dir_all(&temp);
                return Err(format!("{shown} has no test whose name holds \"{}\"", wanted.unwrap_or_default()));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&temp);
    Ok(runs)
}

#[cfg(test)]
mod tests {
    /// The first line of each `up` declaration in `text`, as written. Rails' own, named `rails_`,
    /// are its copies' and no program's: the count of handles `std` opened (BUG 265).
    fn ups(text: &str) -> Vec<String> {
        let ours = |l: &str| ["up fn rails_", "up var rails_", "up let rails_"].iter().any(|p| l.starts_with(p));
        let mut v: Vec<String> = text.lines().filter(|l| l.starts_with("up ") && !ours(l)).map(|l| l.trim_end().to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn rails_copies_keep_every_up_declaration_of_std() {
        // A copy that drifts from `std` would build programs differently under `native`: each of
        // its `up` declarations must be `std`'s, and the other way round.
        let std_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("std");
        for (name, copy) in super::MODULES {
            let original = std::fs::read_to_string(std_dir.join(name)).unwrap();
            assert_eq!(ups(copy), ups(&original), "rails/std/{name} has drifted from std/{name}: bring its `up` declarations in step");
        }
    }

    #[test]
    fn a_finding_and_its_stack_are_read_from_the_programs_errors() {
        let err = "rails native: the program writes byte 16 of a heap block of 16 bytes, past its end\nthe stack, innermost first:\n    mem.str:413\n    nat.str:43\n";
        let (what, stack) = super::finding(err).unwrap();
        assert_eq!(what, "writes byte 16 of a heap block of 16 bytes, past its end");
        assert_eq!(stack.len(), 1);
        assert_eq!((&*stack[0].file, stack[0].line), ("nat.str", 43));
    }

    /// BUG 382: a folder of the temporary folder is cleared a file at a time, by Windows when the disk
    /// is short, and what was left with its mark of being whole was taken for the whole.
    #[test]
    fn a_std_that_lost_files_is_mended() {
        let from = std::env::temp_dir().join(format!("strata_overlay_{}", std::process::id()));
        std::fs::create_dir_all(from.join("deep")).unwrap();
        for name in ["one.str", "deep/two.str"] {
            std::fs::write(from.join(name), format!("// {name} of {}\n", std::process::id())).unwrap();
        }
        let made = super::overlay(&from).unwrap();
        std::fs::remove_file(made.join("one.str")).unwrap();
        std::fs::remove_dir_all(made.join("deep")).unwrap();
        assert_eq!(super::overlay(&from).unwrap(), made);
        assert!(made.join("one.str").is_file() && made.join("deep/two.str").is_file() && made.join("mem.str").is_file());
        std::fs::remove_dir_all(made.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(&from).unwrap();
    }
}
