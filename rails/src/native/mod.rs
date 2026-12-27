//! `native` (REFERENCE.md §12; M327): the real program, built with rails' own copies of the `std`
//! modules that allocate and lock (`rails/std/`, compiled into rails) in place of `std`'s, and
//! run for real. Rails' `mem` puts every heap block and arena allocation against a guard page and
//! keeps freed blocks unmapped for a while; rails' `sync` checks who releases a lock and the order
//! locks are taken in. A finding stops the program, which writes `rails native: ...` and its
//! stack; rails reads them into its report. Fast enough for programs the exact engine cannot run,
//! less exact than `memory`.

use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use strata::driver::{BuildRequest, Product};
use strata::ir::is_stds;

use crate::exact::memory::Place;
use crate::report::{Run, Status};
use crate::started::{Folder, follow, not_made, start};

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

/// What the folders `overlay` makes begin with.
const OVERLAY: &str = "strata_rails_std_";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether `path` was last written longer than `age` ago.
fn older(path: &Path, age: Duration) -> bool {
    let written = std::fs::metadata(path).and_then(|m| m.modified());
    written.ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e > age)
}

/// Remove from `temp` what `overlay` made and nothing has used for `age`: its mark is written again as it is used.
fn clear_unused(temp: &Path, age: Duration) {
    for e in std::fs::read_dir(temp).into_iter().flatten().flatten() {
        let made = e.path();
        let mark = made.join("std").join(".complete");
        if e.file_name().to_string_lossy().starts_with(OVERLAY) && older(if mark.is_file() { &mark } else { &made }, age) {
            let _ = std::fs::remove_dir_all(&made);
        }
    }
}

/// The toolchain's `std` with rails' modules written over it, made once for each `std` and each
/// rails: a folder in the temporary folder, named by a hash of both.
pub fn overlay(std_dir: &Path) -> Result<PathBuf, String> {
    let mut files = Vec::new();
    list(std_dir, std_dir, &mut files).map_err(|e| format!("reading {}: {e}", std_dir.display()))?;
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // Those made before BUG 579 were links, and may hold another `std` by now.
    "copied".hash(&mut h);
    for (rel, meta) in &files {
        rel.hash(&mut h);
        meta.hash(&mut h);
    }
    for (name, text) in MODULES {
        name.hash(&mut h);
        text.hash(&mut h);
    }
    let temp = std::env::temp_dir();
    let root = temp.join(format!("{OVERLAY}{:016x}", h.finish()));
    let done = root.join("std");
    // What clears a temporary folder takes the files that have not been used for a while, one by one.
    let whole = || done.join(".complete").is_file() && files.iter().all(|(rel, _)| done.join(rel).is_file());
    if whole() {
        if older(&done.join(".complete"), DAY) {
            // Not by writing it again: Windows leaves an empty file's time as it was.
            let mark = std::fs::File::options().append(true).open(done.join(".complete"));
            let _ = mark.and_then(|f| f.set_modified(std::time::SystemTime::now()));
        }
        return Ok(done);
    }
    clear_unused(&temp, 7 * DAY);
    let building = temp.join(format!("{OVERLAY}{:016x}_{}", h.finish(), std::process::id()));
    let _ = std::fs::remove_dir_all(&building);
    let into = building.join("std");
    for (rel, _) in &files {
        let to = into.join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(not_made(parent))?;
        }
        let from = std_dir.join(rel);
        // Copied, not linked: a link would change with the file, and what is here is named for what it was.
        std::fs::copy(&from, &to).map_err(|e| format!("copying {}: {e}", from.display()))?;
    }
    for (name, text) in MODULES {
        let to = into.join(name);
        let _ = std::fs::remove_file(&to);
        std::fs::write(&to, text).map_err(not_made(&to))?;
    }
    let complete = into.join(".complete");
    std::fs::write(&complete, b"").map_err(not_made(&complete))?;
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

/// Run `exe` in `dir`. Given `stdin`, as a test is, it reads that, and rails' own standard input
/// otherwise; with `shown`, what it writes is passed on as it comes.
fn run_exe(exe: &Path, dir: &Path, args: &[String], env: &[(&str, String)], stdin: Option<String>, shown: bool, limit: Duration) -> Result<Ran, String> {
    let mut cmd = Command::new(exe);
    let input = if stdin.is_some() { Stdio::piped() } else { Stdio::inherit() };
    cmd.args(args).current_dir(dir).stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let child = start(&mut cmd)?;
    let test = stdin.is_some();
    let ended = if shown {
        follow(child, stdin, test, (limit, Duration::MAX), std::io::stdout(), Errors { line: Vec::new(), stopped: false })
    } else {
        follow(child, stdin, test, (limit, Duration::MAX), std::io::sink(), std::io::sink())
    };
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).replace("\r\n", "\n");
    Ok(Ran { code: ended.code, out: text(ended.out), err: text(ended.err) })
}

/// A run's finding, if rails' `std` stopped it (`native`'s, or the compiled engine's): what the
/// program did, and its stack. `twins` are the program's own files with a name of rails' modules.
fn finding(err: &str, twins: &[String]) -> Option<(String, Vec<Place>)> {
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
    let own = |p: &Place| MODULES.iter().any(|(name, _)| *p.file == **name) && !twins.iter().any(|t| **t == *p.file);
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

/// One run as the report tells it; `twins` as `finding` has them.
fn report_run(test: Option<(&str, usize, Option<&str>)>, ran: &Ran, replay: String, twins: &[String]) -> Run {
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
    if let Some((what, stack)) = finding(&ran.err, twins) {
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

/// What `std` asks of a program run by rails, whose allocators would hide mistakes from it. `testing.alloc`
/// gives the heap's own blocks, only counted (BUG 646): the header it keeps before each, and the freed ones
/// it holds back, are memory in use to rails. `mem.Arena` makes a block for each allocation (BUG 648) on the
/// `exact` engine, which can say of any address whether a heap block starts there. Rails' copy of `std.mem`,
/// for the others, always does; `std/mem.str` itself, when it is the file checked, does not (BUG 758).
pub fn blocks_to_be_seen(ir: &mut strata::ir::IrProgram, exact: bool) {
    for g in ir.globals.iter_mut().filter(|g| is_stds(&ir.module_files, &g.name, "testing", "rails_heap") || exact && is_stds(&ir.module_files, &g.name, "mem", "rails_blocks")) {
        if let Some(b) = g.init_bytes.first_mut() {
            *b = 1;
        }
    }
}

/// Run `native` on `file`: the program, or with `tests` each test in a process of its own; or, by
/// `engine`, `memory` or `threads` on the compiled engine. With `quiet` a program's output is not
/// passed on: the report is for tools.
pub fn check(file: &Path, tests: Option<Option<String>>, args: &[String], shown: &str, engine: Engine, quiet: bool) -> Result<Vec<Run>, String> {
    let mut libraries = strata::project::libraries_for(file)?.ok_or("the toolchain's std was not found")?;
    let original = libraries.std.clone();
    libraries.std = overlay(&original)?;
    let std = std::fs::canonicalize(&libraries.std).unwrap_or_else(|_| libraries.std.clone());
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
    let (name, checks): (&str, fn(&mut strata::ir::IrProgram)) = match engine {
        Engine::Native => ("rails native", |_| {}),
        Engine::Memory => ("rails compiled", crate::compiled::pass),
        Engine::Threads => ("rails compiled threads", crate::compiled::pass_threads),
    };
    let run = move |ir: &mut strata::ir::IrProgram| {
        blocks_to_be_seen(ir, false);
        // The function a mistake is in is in the stack of its report (BUG 715).
        ir.whole_stacks = true;
        checks(ir);
    };
    let extra_pass = strata::driver::ExtraPass { name: name.to_string(), run: std::sync::Arc::new(run) };
    let request = BuildRequest { libraries: Some(libraries), extra_pass: Some(extra_pass), ..crate::request_for(file, product)? };
    let flag = match engine {
        Engine::Native => "--native",
        Engine::Memory => "--memory",
        Engine::Threads => "--threads",
    };
    let built = strata::driver::build(&request).map_err(|d| d.to_string())?;
    let temp = Folder::new("native")?;
    let name = file.file_stem().map_or("program".into(), |s| s.to_string_lossy().into_owned()) + ".exe";
    let exe = temp.write(&name, built.bytes().ok_or("the program was not made")?)?;
    let read: Vec<PathBuf> = built.inputs.files.iter().map(|f| f.0.clone()).collect();
    let twins: Vec<String> = read.iter().filter(|f| !f.starts_with(&std)).filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).filter(|n| MODULES.iter().any(|(name, _)| n == name)).collect();
    let files = (strata::project::files::TOLD, strata::project::files::told(&exe, &request, &read)?);
    let here = std::env::current_dir().unwrap_or_default();
    let folder = file.parent().map(Path::to_path_buf).unwrap_or_else(|| here.clone());
    let root = strata::project::Project::find(&folder).ok().flatten().map(|p| p.root).unwrap_or_else(|| here.clone());
    let mut runs = Vec::new();
    match tests {
        None => {
            // For as long as it goes on, as under `strata run`: a game, or a server.
            let ran = run_exe(&exe, &here, args, std::slice::from_ref(&files), None, !quiet, Duration::MAX)?;
            let quoted: String = args.iter().map(|a| format!(" {}", crate::quoted(a))).collect();
            let tail = if args.is_empty() { String::new() } else { format!(" --{quoted}") };
            runs.push(report_run(None, &ran, format!("strata rails {flag} {}{tail}", crate::quoted(shown)), &twins));
        }
        Some(wanted) => {
            for (i, t) in built.tests.iter().enumerate() {
                if wanted.as_ref().is_some_and(|w| !t.name.contains(w.as_str())) {
                    continue;
                }
                let env = [("STRATA_TEST_RUNNER", "1".to_string()), ("STRATA_TEST_TEMP", temp.path().join("t").display().to_string()), files.clone()];
                let ran = run_exe(&exe, &root, &[], &env, Some(format!("{i}\n")), false, Duration::from_secs(600))?;
                let replay = format!("strata rails {flag} --test {} {}", crate::quoted(&t.name), crate::quoted(shown));
                runs.push(report_run(Some((&t.name, i, t.expects.as_deref())), &ran, replay, &twins));
            }
            if runs.is_empty() {
                return Err(format!("{shown} has no test whose name holds \"{}\"", wanted.unwrap_or_default()));
            }
        }
    }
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

    /// The lines of code in `text` up to its tests, which are never built from a copy, with what
    /// rails puts round the opening and closing of a handle taken off.
    fn code(text: &str) -> Vec<String> {
        let tests = |l: &str| l == "// Tests" || l.starts_with("test ") && !l.starts_with("test use ");
        let code = text.lines().take_while(|l| !tests(l)).filter(|l| !l.trim_start().starts_with("//") && !l.starts_with("test use "));
        let plain = code.map(|l| l.replace("rails_close(", "win32.CloseHandle(").replace("rails_opened(", "").trim_end_matches([')', ' ']).to_string());
        plain.filter(|l| !l.is_empty()).collect()
    }

    /// BUG 599: the functions of `std` that are not `up` drifted unseen: a program run by rails gave a
    /// batch file arguments that `std.proc` had long refused.
    #[test]
    fn rails_copies_that_only_watch_handles_hold_all_the_code_of_std() {
        let std_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("std");
        // What rails does its own way there.
        let own = ["    assert(n > 0", "    return win32.CloseHandle(h"];
        for (name, copy) in super::MODULES.iter().filter(|(name, _)| !["mem.str", "sync.str"].contains(name)) {
            let copied = code(copy);
            let mut rest = copied.iter();
            for line in code(&std::fs::read_to_string(std_dir.join(name)).unwrap()) {
                let held = own.contains(&&*line) || rest.any(|l| *l == line);
                assert!(held, "rails/std/{name} has drifted from std/{name}: it lacks, or has elsewhere, `{line}`");
            }
        }
    }

    #[test]
    fn a_finding_and_its_stack_are_read_from_the_programs_errors() {
        let err = "rails native: the program writes byte 16 of a heap block of 16 bytes, past its end\nthe stack, innermost first:\n    mem.str:413\n    nat.str:43\n";
        let (what, stack) = super::finding(err, &[]).unwrap();
        assert_eq!(what, "writes byte 16 of a heap block of 16 bytes, past its end");
        assert_eq!(stack.len(), 1);
        assert_eq!((&*stack[0].file, stack[0].line), ("nat.str", 43));
        // BUG 727: a `mem.str` of the program's own is its to see.
        assert_eq!(super::finding(err, &["mem.str".to_string()]).unwrap().1.len(), 2);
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

    /// BUG 579: what is made for a `std` was links to its files, and so changed as they were edited.
    #[test]
    fn a_std_made_before_an_edit_stays_what_it_was() {
        let from = std::env::temp_dir().join(format!("strata_overlay_edit_{}", std::process::id()));
        std::fs::create_dir_all(&from).unwrap();
        let file = from.join("one.str");
        std::fs::write(&file, "// before\n").unwrap();
        let made = super::overlay(&from).unwrap();
        // Written where it is, as an editor may.
        std::fs::write(&file, "// after, longer\n").unwrap();
        let next = super::overlay(&from).unwrap();
        assert_ne!(made, next);
        assert_eq!(std::fs::read_to_string(made.join("one.str")).unwrap(), "// before\n");
        assert_eq!(std::fs::read_to_string(next.join("one.str")).unwrap(), "// after, longer\n");
        // Using one says so, for those not used are removed.
        let mark = next.join(".complete");
        let three_days_ago = std::time::SystemTime::now() - 3 * super::DAY;
        std::fs::File::options().append(true).open(&mark).unwrap().set_modified(three_days_ago).unwrap();
        assert_eq!(super::overlay(&from).unwrap(), next);
        assert!(!super::older(&mark, super::DAY));
        for dir in [made.parent().unwrap(), next.parent().unwrap(), &from] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// BUG 579: and none was ever removed.
    #[test]
    fn a_std_not_used_for_long_is_removed() {
        let temp = std::env::temp_dir().join(format!("strata_overlay_old_{}", std::process::id()));
        let make = |name: &str, days: u32| {
            let std = temp.join(name).join("std");
            std::fs::create_dir_all(&std).unwrap();
            let mark = std::fs::File::create(std.join(".complete")).unwrap();
            mark.set_modified(std::time::SystemTime::now() - days * super::DAY).unwrap();
        };
        make("strata_rails_std_old", 9);
        make("strata_rails_std_used", 2);
        make("another", 9);
        super::clear_unused(&temp, 7 * super::DAY);
        let left = |name: &str| temp.join(name).is_dir();
        assert!(!left("strata_rails_std_old") && left("strata_rails_std_used") && left("another"));
        std::fs::remove_dir_all(&temp).unwrap();
    }
}
