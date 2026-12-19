//! `build`, `run`, `test` and `check`: the commands that compile a program.
//!
//! Each works on one source file, or on projects. Given a file, that file is built on its own.
//! Given a folder or a `strata.toml`, or nothing at all, projects are used: with nothing given,
//! the one the current directory is in. In a workspace's root folder that is every member, and
//! `-p` picks one of them. A file named `-` is source read from standard input, as `stdin.str`
//! in the current folder, so a generated program is built without being written to disk.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Instant;

use super::report::{diagnostics_json, grouped};
use super::testcache::{self, Passes, TestProgram};
use super::testrun;
use super::{Failure, Invocation, Outcome};
use crate::diag::Diagnostic;
use crate::driver::{self, BuildRequest, BuildResult, Output, Product};
use crate::locate;
use crate::project::{self, Built, MANIFEST_NAME, Mode, Project, ProjectError, TargetKind};

/// What a compiling command was pointed at.
enum Target {
    File(PathBuf),
    Projects(Vec<Project>),
}

fn target(inv: &Invocation) -> Result<Target, Failure> {
    target_at(inv, inv.args.first().map(String::as_str))
}

/// What `place`, a file, a folder or a manifest, or nothing for the project here, points at.
fn target_at(inv: &Invocation, place: Option<&str>) -> Result<Target, Failure> {
    let found = match place {
        None => {
            let here = env::current_dir().map_err(|e| Failure::failed(format!("failed to read the current directory: {e}")))?;
            match Project::find_all(&here).map_err(Failure::failed)? {
                Some(found) => found,
                None => {
                    return Err(Failure::misuse(format!(
                        "no file was given, and there is no {MANIFEST_NAME} here or in a folder above"
                    )));
                }
            }
        }
        Some(arg) => {
            let path = PathBuf::from(arg);
            if path.is_dir() {
                Project::load_all(&path.join(MANIFEST_NAME)).map_err(Failure::failed)?
            } else if path.file_name().is_some_and(|name| name == MANIFEST_NAME) {
                Project::load_all(&path).map_err(Failure::failed)?
            } else if inv.flag("-p") {
                return Err(Failure::misuse("'-p' picks a member of a workspace; it does not go with a file"));
            } else {
                return Ok(Target::File(path));
            }
        }
    };
    let Some(wanted) = inv.value("-p") else {
        return Ok(Target::Projects(found.projects));
    };
    let names: Vec<String> = found.projects.iter().map(|p| p.package.name.clone()).collect();
    match found.projects.into_iter().find(|p| p.package.name == wanted) {
        Some(project) => Ok(Target::Projects(vec![project])),
        None => Err(Failure::failed(format!("there is no member named '{wanted}' here; there is: {}", names.join(", ")))),
    }
}

fn mode(inv: &Invocation) -> Mode {
    if inv.flag("--debug") { Mode::Debug } else { Mode::Release }
}

/// Whether a command was given `-` for its file: source read from standard input.
fn is_stdin(input: &Path) -> bool {
    input.as_os_str() == "-"
}

/// How a file is named in what a command prints: `-` is "standard input".
fn shown(input: &Path) -> String {
    if is_stdin(input) { "standard input".to_string() } else { input.display().to_string() }
}

/// The file a build starts from and, for `-`, its text: standard input, read once, standing as
/// `stdin.str` in the current folder, where an import with no prefix is then looked for.
fn entry_of(input: &Path) -> Result<(PathBuf, Option<String>), Failure> {
    if !is_stdin(input) {
        return Ok((input.to_path_buf(), None));
    }
    static TEXT: OnceLock<Result<String, String>> = OnceLock::new();
    let text = TEXT.get_or_init(|| {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).map(|_| text).map_err(|e| e.to_string())
    });
    let text = text.clone().map_err(|e| Failure::failed(format!("failed to read the source from standard input: {e}")))?;
    let here = env::current_dir().map_err(|e| Failure::failed(format!("failed to read the current directory: {e}")))?;
    Ok((here.join("stdin.str"), Some(text)))
}

/// The request for one file, with the options every compiling command shares. `--debug` turns
/// on run-time checks and records where the debug information will be; `--stack` sets the
/// program's stack.
pub(super) fn file_request(inv: &Invocation, input: &Path, product: Product) -> Result<BuildRequest, Failure> {
    let stack = match inv.value("--stack") {
        Some(text) => Some(crate::linker::parse_stack_size(text).map_err(|m| Failure::misuse(format!("--stack: {m}")))?),
        None => None,
    };
    let debug = inv.flag("--debug");
    let (entry, source) = entry_of(input)?;
    let debug_info = debug.then(|| {
        entry
            .file_stem()
            .map(|stem| format!("{}.pdb", stem.to_string_lossy()))
            .unwrap_or_else(|| "strata.pdb".to_string())
    });
    Ok(BuildRequest {
        source,
        checks: debug,
        debug_info,
        libraries: project::libraries_for(&entry).map_err(Failure::failed)?,
        root: project::import_root_for(&entry),
        stack,
        ..BuildRequest::new(&entry, product)
    })
}

/// A project's stack is its manifest's to say, like what it builds.
fn refuse_stack_flag(inv: &Invocation) -> Outcome {
    if inv.value("--stack").is_some() {
        return Err(Failure::misuse(format!(
            "'--stack' is for building one file; a project's {MANIFEST_NAME} sets it with `stack = \"8MiB\"` under [package]"
        )));
    }
    Ok(())
}

/// Carry out a request. A compile error is returned as the failure, to be printed once.
pub(super) fn compile(request: &BuildRequest) -> Result<BuildResult, Failure> {
    driver::build(request).map_err(Failure::failed)
}

pub(super) fn build(inv: &Invocation) -> Outcome {
    match target(inv)? {
        Target::File(input) => build_file(inv, &input),
        Target::Projects(projects) => {
            // What a project builds to, and where, is the manifest's to say.
            refuse_stack_flag(inv)?;
            for option in ["-o", "--gui", "--dll", "--obj"] {
                if inv.flag(option) {
                    return Err(Failure::misuse(format!(
                        "'{option}' is for building one file; a project's {MANIFEST_NAME} says what it builds"
                    )));
                }
            }
            if projects.is_empty() {
                inv.report.status("Nothing", "to build: this workspace has no members");
            }
            for project in &projects {
                build_project(inv, project, true)?;
            }
            Ok(())
        }
    }
}

fn build_file(inv: &Invocation, input: &Path) -> Outcome {
    let kinds = [inv.flag("--gui"), inv.flag("--dll"), inv.flag("--obj")];
    if kinds.iter().filter(|given| **given).count() > 1 {
        return Err(Failure::misuse("--gui, --dll and --obj each ask for a different output; give one"));
    }
    let extension = if inv.flag("--obj") {
        "obj"
    } else if inv.flag("--dll") {
        "dll"
    } else {
        "exe"
    };
    if is_stdin(input) && inv.value("-o").is_none() {
        return Err(Failure::misuse("a program read from standard input has no name to give its output: give one with -o"));
    }
    let target = inv.value("-o").map(PathBuf::from).unwrap_or_else(|| input.with_extension(extension));
    let product = if inv.flag("--obj") {
        Product::Object
    } else if inv.flag("--dll") {
        let file_name = target.file_name().and_then(|name| name.to_str()).unwrap_or("strata.dll").to_string();
        Product::Library { file_name }
    } else if inv.flag("--gui") {
        Product::Windowed
    } else {
        Product::Program
    };

    let request = file_request(inv, input, product)?;
    inv.report.status("Building", shown(input));
    let started = Instant::now();
    let result = compile(&request)?;
    for warning in &result.warnings {
        inv.report.warning(warning);
    }
    let bytes = result.bytes().expect("a build makes a file");
    fs::write(&target, bytes).map_err(|e| Failure::failed(format!("failed to write {}: {e}", target.display())))?;
    // The `.pdb` goes beside the program, under the name its debug directory gives, where
    // debuggers look for it.
    if let Output::Linked { link, .. } = &result.output
        && let (Some(pdb), Some(name)) = (&link.pdb_bytes, &request.debug_info)
    {
        let pdb_path = target.with_file_name(name);
        fs::write(&pdb_path, pdb).map_err(|e| Failure::failed(format!("failed to write {}: {e}", pdb_path.display())))?;
    }

    let mut made = format!("{} ({} bytes", target.display(), grouped(bytes.len()));
    if let Output::Linked { link, .. } = &result.output
        && !link.exports.is_empty() {
            made.push_str(&format!(", exports: {}", link.exports.join(", ")));
        }
    inv.report.status("Finished", format!("{made}) in {:.2}s", started.elapsed().as_secs_f64()));
    Ok(())
}

/// Build a project, saying what happened when `announce` is set. Returns the output's path if
/// the project builds to a file.
fn build_project(inv: &Invocation, project: &Project, announce: bool) -> Result<Option<PathBuf>, Failure> {
    let mode = mode(inv);
    let started = Instant::now();
    let name = &project.shown_name();
    let mut on_compile = || {
        if announce {
            match project.package.kind {
                TargetKind::Kit => inv.report.status("Checking", format!("kit {name}")),
                _ => inv.report.status("Building", format!("{name} ({})", mode.name())),
            }
        }
    };
    let built = project.build(mode, None, &mut on_compile).map_err(Failure::failed)?;
    let took = started.elapsed().as_secs_f64();
    match built {
        Built::UpToDate { output } => {
            if announce {
                inv.report.status("Up to date", locate::display(&output));
            }
            Ok(Some(output))
        }
        Built::Rebuilt { output, bytes, warnings } => {
            for warning in &warnings {
                inv.report.warning(warning);
            }
            if announce {
                let shown = locate::display(&output);
                inv.report.status("Finished", format!("{shown} ({} bytes) in {took:.2}s", grouped(bytes)));
            }
            Ok(Some(output))
        }
        Built::Checked(checked) => {
            for warning in &checked.warnings {
                inv.report.warning(warning);
            }
            if announce && checked.up_to_date {
                inv.report.status("Up to date", format!("kit {name}: {} checked before", modules(checked.modules)));
            } else if announce {
                inv.report.status("Finished", format!("kit {name}: {} checked in {took:.2}s", modules(checked.modules)));
            }
            Ok(None)
        }
    }
}

fn modules(count: usize) -> String {
    if count == 1 { "1 module".to_string() } else { format!("{count} modules") }
}

pub(super) fn run(inv: &Invocation) -> Outcome {
    match target(inv)? {
        Target::File(input) => {
            let result = compile(&file_request(inv, &input, Product::Program)?)?;
            let status = run_built(&input, &result, &inv.passed)?;
            pass_on(status)
        }
        Target::Projects(projects) => {
            refuse_stack_flag(inv)?;
            let project = match projects.as_slice() {
                [only] if !only.package.kind.needs_main() => {
                    let what = if only.package.kind == TargetKind::Kit { "a kit" } else { "a dll" };
                    return Err(Failure::failed(format!("{} is {what}, which has nothing to run", only.package.name)));
                }
                [only] => only,
                // Among the members of a workspace, the one program is the one to run.
                members => {
                    let programs: Vec<&Project> = members.iter().filter(|p| p.package.kind.needs_main()).collect();
                    match programs.as_slice() {
                        [only] => *only,
                        [] => return Err(Failure::failed("no member of this workspace is a program to run")),
                        several => {
                            let names: Vec<&str> = several.iter().map(|p| p.package.name.as_str()).collect();
                            return Err(Failure::failed(format!(
                                "several members can be run: {}; pick one with -p",
                                names.join(", ")
                            )));
                        }
                    }
                }
            };
            // A program is run from where it was built, so it can be found again afterwards.
            let output = build_project(inv, project, false)?.expect("a program has an output");
            let status = Command::new(&output)
                .args(&inv.passed)
                .status()
                .map_err(|e| Failure::failed(format!("failed to execute {}: {e}", locate::display(&output))))?;
            pass_on(status.code().unwrap_or(1))
        }
    }
}

pub(super) fn test(inv: &Invocation) -> Outcome {
    let (target, options) = test_options(inv)?;
    if let Target::Projects(_) = &target {
        refuse_stack_flag(inv)?;
    }
    let mut runs = Vec::new();
    let mut broken = 0;
    for &debug in &options.builds {
        let build = TestBuild { debug, named: options.builds.len() > 1 };
        match &target {
            Target::File(input) => {
                let request = test_request(file_request(inv, input, Product::Tests)?, debug);
                let result = match testcache::test_program(input, &request, options.cache) {
                    Ok(result) => result,
                    Err(failure) if options.json => {
                        print_build_failure_json(input, build, &failure);
                        broken += 1;
                        continue;
                    }
                    Err(failure) => return Err(failure),
                };
                if options.list {
                    print!("{}", listed(input, false, &result.tests, &options));
                    result.done();
                    return Ok(());
                }
                // Printed as it comes, but written out at most every tenth of a second, and
                // whenever the program has been quiet a while: a line a test, written one by one,
                // would cost more than many tests take.
                let out = std::cell::RefCell::new(std::io::BufWriter::new(std::io::stdout().lock()));
                let mut flushed = Instant::now();
                let run = run_test_file(
                    input,
                    &result,
                    &options,
                    build,
                    false,
                    &mut |text| {
                        let mut out = out.borrow_mut();
                        let _ = out.write_all(text.as_bytes());
                        if flushed.elapsed() >= std::time::Duration::from_millis(100) {
                            let _ = out.flush();
                            flushed = Instant::now();
                        }
                    },
                    &mut || {
                        let _ = out.borrow_mut().flush();
                    },
                );
                let _ = out.borrow_mut().flush();
                drop(out);
                runs.push(run?);
            }
            Target::Projects(projects) => {
                // Each file with tests is its own test program. They build and run in parallel, and
                // each one's results are printed together, in the files' order, as soon as the
                // files before it have been: the same output whatever order they finish in.
                let mode = if debug { Mode::Debug } else { Mode::Release };
                let mut jobs = VecDeque::new();
                for project in projects {
                    for file in project.test_files().map_err(Failure::failed)? {
                        let request = project.request(&file, Product::Tests, mode, None).map_err(Failure::failed)?;
                        jobs.push_back((jobs.len(), file, request));
                    }
                }
                if jobs.is_empty() {
                    inv.report.status("No tests", "in any source file here");
                    return Ok(());
                }
                let total = jobs.len();
                let jobs = Mutex::new(jobs);
                let (tx, rx) = mpsc::channel::<(usize, FileOutcome)>();
                let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(total);
                let options = &options;
                std::thread::scope(|scope| {
                    for _ in 0..workers {
                        let tx = tx.clone();
                        let jobs = &jobs;
                        scope.spawn(move || {
                            loop {
                                let Some((slot, file, request)) = jobs.lock().expect("the job list").pop_front() else { break };
                                let mut text = String::new();
                                let outcome = testcache::test_program(&file, &request, options.cache).and_then(|result| {
                                    if options.list {
                                        text = listed(&file, true, &result.tests, options);
                                        result.done();
                                        return Ok(FileTests::default());
                                    }
                                    run_test_file(&file, &result, options, build, true, &mut |part| text.push_str(part), &mut || {})
                                });
                                let _ = tx.send((slot, (file, outcome.map(|run| (text, run)))));
                            }
                        });
                    }
                    drop(tx);
                    let mut waiting: Vec<Option<FileOutcome>> = (0..total).map(|_| None).collect();
                    let mut next = 0;
                    for (slot, done) in rx {
                        waiting[slot] = Some(done);
                        while next < total {
                            let Some((file, outcome)) = waiting[next].take() else { break };
                            next += 1;
                            if !options.json && !options.list {
                                inv.report.status("Testing", locate::display(&file));
                            }
                            match outcome {
                                Ok((text, run)) => {
                                    print!("{text}");
                                    runs.push(run);
                                }
                                Err(failure) => {
                                    broken += 1;
                                    if options.json {
                                        print_build_failure_json(&file, build, &failure);
                                    } else if let Failure::Failed(message) | Failure::Misuse(message) = failure {
                                        eprintln!("{message}");
                                    }
                                }
                            }
                        }
                    }
                });
                if options.list {
                    return if broken == 0 { Ok(()) } else { Err(Failure::Reported) };
                }
            }
        }
    }
    if options.json {
        let failed = runs.iter().any(|run| !run.failures.is_empty());
        return if failed || broken > 0 { Err(Failure::Reported) } else { Ok(()) };
    }
    // A name that picked no test in any file of a project, which then printed nothing, is said.
    let filtered: usize = runs.iter().map(|run| run.filtered).sum();
    let ran = runs.iter().any(|run| run.passed > 0 || !run.failures.is_empty());
    if let Target::Projects(_) = &target
        && !ran
        && filtered > 0
        && broken == 0
    {
        println!("0 test(s) passed, {filtered} filtered out.");
    }
    end_test_run(&runs, broken)
}

/// What `strata test` was asked for besides where: which tests, which builds, how long each may
/// run, and whether to list them or to write JSON.
struct TestOptions {
    /// Only the tests whose name contains this.
    name: Option<String>,
    /// The builds to run, one after the other: `false` release, `true` `--debug`.
    builds: Vec<bool>,
    limit: std::time::Duration,
    list: bool,
    json: bool,
    /// `--update`: `testing.expect_output` writes what it is given instead of comparing.
    update: bool,
    /// Whether the caches are used: not with `--no-cache`, and for results not with `--update`
    /// either, whose tests must run to write their output.
    cache: bool,
    /// `--mutant n`: the mutant the test programs are told to be (`std.testrun.mutant`), or 0 for
    /// the programs as written; passes are kept for each apart (REFERENCE.md §11).
    mutant: u64,
}

/// One build of a run: whether it is `--debug`, and whether the run has more than one, so that
/// each must be named.
#[derive(Clone, Copy)]
struct TestBuild {
    debug: bool,
    named: bool,
}

impl TestBuild {
    fn label(self) -> &'static str {
        if self.debug { "debug" } else { "release" }
    }
}

/// `strata test [file] [name]` and its options. A single argument is the file when it ends in
/// `.str`, is `-`, a folder or a manifest; otherwise it is a name, and the tests are the
/// project's here.
fn test_options(inv: &Invocation) -> Result<(Target, TestOptions), Failure> {
    let is_target = |arg: &str| {
        let path = Path::new(arg);
        arg == "-" || arg.ends_with(".str") || path.is_dir() || path.file_name().is_some_and(|n| n == MANIFEST_NAME)
    };
    let (place, name) = match inv.args.as_slice() {
        [] => (None, None),
        [one] if is_target(one) => (Some(one.as_str()), None),
        [one] => (None, Some(one.clone())),
        [place, name, ..] => (Some(place.as_str()), Some(name.clone())),
    };
    if inv.flag("--both") && inv.flag("--debug") {
        return Err(Failure::misuse("'--both' runs the release build and then the '--debug' one; give one of them"));
    }
    let builds = if inv.flag("--both") { vec![false, true] } else { vec![inv.flag("--debug")] };
    let limit = match inv.value("--timeout") {
        None => testrun::DEFAULT_LIMIT,
        Some(text) => match text.parse::<u64>() {
            Ok(seconds) if seconds > 0 => std::time::Duration::from_secs(seconds),
            _ => return Err(Failure::misuse(format!("--timeout takes a whole number of seconds above 0, not '{text}'"))),
        },
    };
    let mutant = match inv.value("--mutant") {
        None => 0,
        // The program keeps it in an `i64` (`std.testrun.mutant`), BUG 242.
        Some(text) => match text.parse::<u64>() {
            Ok(n) if n <= i64::MAX as u64 => n,
            _ => return Err(Failure::misuse(format!("--mutant takes a whole number from 0 to {}, not '{text}'", i64::MAX))),
        },
    };
    let options = TestOptions {
        name,
        builds,
        limit,
        list: inv.flag("--list"),
        json: inv.flag("--json"),
        update: inv.flag("--update"),
        cache: !inv.flag("--no-cache"),
        mutant,
    };
    Ok((target_at(inv, place)?, options))
}

/// A test program's request in the build asked for: `--debug` turns on the checks and records
/// where the debug information goes.
fn test_request(mut request: BuildRequest, debug: bool) -> BuildRequest {
    request.checks = debug;
    request.debug_info = debug.then(|| {
        request.entry.file_stem().map(|stem| format!("{}.pdb", stem.to_string_lossy())).unwrap_or_else(|| "strata.pdb".to_string())
    });
    request
}

/// The tests that the name chosen picks, by number.
fn chosen_tests(tests: &[driver::TestInfo], options: &TestOptions) -> Vec<usize> {
    let wanted = options.name.as_deref().unwrap_or("");
    tests.iter().enumerate().filter(|(_, t)| t.name.contains(wanted)).map(|(i, _)| i).collect()
}

/// `--list`: the tests chosen, one a line, each with its file in a run of `many` files; with
/// `--json`, a line of JSON each, which always names the file.
fn listed(file: &Path, many: bool, tests: &[driver::TestInfo], options: &TestOptions) -> String {
    let mut text = String::new();
    for i in chosen_tests(tests, options) {
        let test = &tests[i];
        if options.json {
            let shown = locate::display(file).to_string();
            let expects = test.expects.as_deref().map_or("null".to_string(), |e| format!("\"{}\"", crate::ide::escape_json(e)));
            text.push_str(&format!(
                "{{\"name\":\"{}\",\"file\":\"{}\",\"expects\":{expects}}}\n",
                crate::ide::escape_json(&test.name),
                crate::ide::escape_json(&shown)
            ));
        } else if many {
            text.push_str(&format!("{}: {}\n", locate::display(file), test.name));
        } else {
            text.push_str(&format!("{}\n", test.name));
        }
    }
    text
}

/// `--json`'s line for a file whose test program did not build.
fn print_build_failure_json(file: &Path, build: TestBuild, failure: &Failure) {
    let message = match failure {
        Failure::Failed(m) | Failure::Misuse(m) => m.as_str(),
        Failure::Reported => "",
    };
    println!(
        "{{\"file\":\"{}\",\"mode\":\"{}\",\"result\":\"did not build\",\"output\":\"{}\"}}",
        crate::ide::escape_json(&locate::display(file).to_string()),
        build.label(),
        crate::ide::escape_json(message)
    );
}

/// What became of one file of a project's tests: its printed results, or why it did not run.
type FileOutcome = (PathBuf, Result<(String, FileTests), Failure>);

/// What one file's tests did.
#[derive(Default)]
struct FileTests {
    passed: usize,
    /// Each failed test's name, output and reason, to be listed again at the end.
    failures: Vec<String>,
    /// How many tests the name chosen left out.
    filtered: usize,
    /// How many of those that passed did not run, their pass still holding (REFERENCE.md §11).
    cached: usize,
}

/// Run the chosen tests of one built test program, giving `emit` each line to print as it comes
/// and calling `on_quiet` while the program is quiet. With `count_failures`, a file whose tests
/// failed ends with its own count, for a run of many files.
fn run_test_file(
    input: &Path,
    program: &TestProgram,
    options: &TestOptions,
    build: TestBuild,
    count_failures: bool,
    emit: &mut dyn FnMut(&str),
    on_quiet: &mut dyn FnMut(),
) -> Result<FileTests, Failure> {
    let tests = &program.tests;
    let chosen = chosen_tests(tests, options);
    let mut run = FileTests { filtered: tests.len() - chosen.len(), ..FileTests::default() };
    // A run of many files says nothing of one the name leaves empty.
    if chosen.is_empty() && count_failures {
        program.done();
        return Ok(run);
    }
    let exe = program.exe.clone();
    let shown = locate::display(input).to_string();
    let mut on_slow = |index: usize| {
        let seconds = testrun::SLOW.as_secs();
        eprintln!("test {} ({shown}) has run for more than {seconds} s", tests[index].name);
    };
    // What `std.testing` is told: a folder of this run's for the tests' own folders, the file's
    // name for its expected output, and `--update`. A test runs in its project's root.
    let temp = temp_tests_dir();
    let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut env = vec![("STRATA_TEST_TEMP", temp.display().to_string()), ("STRATA_TEST_FILE", stem)];
    if options.update {
        env.push(("STRATA_TEST_UPDATE", "1".to_string()));
    }
    if options.mutant != 0 {
        env.push(("STRATA_TEST_MUTANT", options.mutant.to_string()));
    }
    let dir = locate::identity(input)
        .ok()
        .and_then(|file| file.parent().map(Path::to_path_buf))
        .and_then(|folder| Project::find(&folder).ok().flatten())
        .map(|project| project.root);
    // A test that passed is not run again while the program and the fixtures it read are as
    // they were; its pass is reported first.
    let from = dir.clone().or_else(|| env::current_dir().ok()).unwrap_or_default();
    let use_passes = options.cache && !options.update;
    let mut passes = if use_passes { Passes::read(program, options.mutant) } else { Passes::read_none() };
    let mode = if build.named { format!(" [{}]", build.label()) } else { String::new() };
    let nth = testcache::same_name_before(tests);
    let mut to_run = Vec::with_capacity(chosen.len());
    for &i in &chosen {
        if !use_passes || !passes.holds(&tests[i].name, nth[i], &from) {
            to_run.push(i);
            continue;
        }
        run.passed += 1;
        run.cached += 1;
        let name = &tests[i].name;
        if options.json {
            emit(&format!(
                "{{\"name\":\"{}\",\"file\":\"{}\",\"mode\":\"{}\",\"result\":\"passed\",\"cached\":true}}\n",
                crate::ide::escape_json(name),
                crate::ide::escape_json(&shown),
                build.label()
            ));
        } else {
            emit(&format!("test {name}{mode} ... ok (cached)\n"));
        }
    }
    let mut watch = testrun::Watch { env, dir, limit: options.limit, on_slow: &mut on_slow, on_quiet };
    let outcome = testrun::run_all(&exe, tests, &to_run, &mut watch, &mut |r| {
        let name = &tests[r.index].name;
        // A test declared `expects panic("text")` passes only if the program stopped while it ran,
        // saying the text; running to its end is its failure.
        let failure = match (&tests[r.index].expects, r.ended) {
            (None, _) => r.failure.clone(),
            (Some(text), testrun::Ended::Stopped) if r.output.contains(text.as_str()) => None,
            (Some(text), testrun::Ended::Stopped) => Some(format!(
                "it stopped the program, as expected, but without the text \"{text}\" ({})",
                r.failure.as_deref().unwrap_or("it stopped")
            )),
            (Some(text), testrun::Ended::Passed) => Some(format!("it ran to its end, but it expects the program to stop saying \"{text}\"")),
            (Some(_), _) => r.failure.clone(),
        };
        // A failed test's own folder is kept, and named.
        let kept = temp.join(r.index.to_string());
        let failure = failure.map(|why| if kept.is_dir() { format!("{why}\nits folder is kept: {}", kept.display()) } else { why });
        if failure.is_none() {
            run.passed += 1;
            passes.passed(name, nth[r.index], &r.fixtures, &from);
        } else {
            passes.failed(name, nth[r.index]);
        }
        if options.json {
            let why = failure.as_deref().map_or("null".to_string(), |w| format!("\"{}\"", crate::ide::escape_json(w)));
            let fixtures: Vec<String> = r.fixtures.iter().map(|f| format!("\"{}\"", crate::ide::escape_json(f))).collect();
            let fixtures = fixtures.join(",");
            // The points of the code it reached, when the program records them.
            let reached = match &r.reached {
                Some(points) => format!(",\"reached\":[{}]", points.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",")),
                None => String::new(),
            };
            emit(&format!(
                "{{\"name\":\"{}\",\"file\":\"{}\",\"mode\":\"{}\",\"result\":\"{}\",\"cached\":false,\"time_ms\":{},\"output\":\"{}\",\"failure\":{why},\"fixtures\":[{fixtures}]{reached}}}\n",
                crate::ide::escape_json(name),
                crate::ide::escape_json(&locate::display(input).to_string()),
                build.label(),
                if failure.is_none() { "passed" } else { "failed" },
                r.time.as_millis(),
                crate::ide::escape_json(&r.output)
            ));
            if failure.is_some() {
                run.failures.push(String::new());
            }
            return;
        }
        // What a test printed comes before its result, except the stop an expecting test was
        // declared to make, which is not news when it passes.
        let expected_stop = tests[r.index].expects.is_some() && failure.is_none();
        if !r.output.is_empty() && !expected_stop {
            emit(&r.output);
        }
        match &failure {
            None => emit(&format!("test {name}{mode} ... ok\n")),
            Some(why) => {
                emit(&format!("test {name}{mode} ... FAILED\n"));
                let mut block = format!("---- {name}{mode} ({}) ----\n{}", locate::display(input), r.output);
                if !block.ends_with('\n') {
                    block.push('\n');
                }
                block.push_str(&format!("{why}\n"));
                run.failures.push(block);
            }
        }
    });
    program.done();
    if use_passes {
        passes.write(program, options.mutant);
    }
    // Gone if every folder in it was removed; kept, with the failed tests' folders, otherwise.
    let _ = fs::remove_dir(&temp);
    outcome.map_err(Failure::failed)?;
    if options.json {
        return Ok(run);
    }
    let filtered = if run.filtered > 0 { format!(", {} filtered out", run.filtered) } else { String::new() };
    let cached = if run.cached > 0 { format!(" ({} cached)", run.cached) } else { String::new() };
    if run.failures.is_empty() {
        emit(&format!("{} test(s) passed{cached}{filtered}.\n", run.passed));
    } else if count_failures {
        emit(&format!("{} passed{cached}, {} failed{filtered}.\n", run.passed, run.failures.len()));
    }
    Ok(run)
}

/// The end of `strata test`: each failure again, in full, and how the run ended.
fn end_test_run(runs: &[FileTests], broken: usize) -> Outcome {
    let failures: Vec<&String> = runs.iter().flat_map(|run| &run.failures).collect();
    if failures.is_empty() && broken == 0 {
        return Ok(());
    }
    if !failures.is_empty() {
        println!("\nfailures:\n");
        for block in &failures {
            println!("{block}");
        }
    }
    let passed: usize = runs.iter().map(|run| run.passed).sum();
    let filtered: usize = runs.iter().map(|run| run.filtered).sum();
    let cached: usize = runs.iter().map(|run| run.cached).sum();
    let cached = if cached > 0 { format!(" ({cached} cached)") } else { String::new() };
    let mut summary = format!("{passed} passed{cached}, {} failed", failures.len());
    if filtered > 0 {
        summary.push_str(&format!(", {filtered} filtered out"));
    }
    if broken > 0 {
        summary.push_str(&format!(", {broken} file(s) did not build"));
    }
    println!("{summary}.");
    Err(Failure::Reported)
}

/// Write a built program to a temporary file, run it, and return how it ended. These commands
/// print nothing of their own: what appears is what the program printed.
fn run_built(input: &Path, result: &BuildResult, args: &[String]) -> Result<i32, Failure> {
    let exe_path = temp_exe_path(input);
    let bytes = result.bytes().expect("a program was built");
    fs::write(&exe_path, bytes).map_err(|e| Failure::failed(format!("failed to write {}: {e}", exe_path.display())))?;
    let status = Command::new(&exe_path).args(args).status();
    let _ = fs::remove_file(&exe_path);
    match status {
        Ok(status) => Ok(status.code().unwrap_or(1)),
        Err(e) => Err(Failure::failed(format!("failed to execute {}: {e}", exe_path.display()))),
    }
}

/// End as the program ended. A crash is named, since its status alone says little.
fn pass_on(raw: i32) -> Outcome {
    if raw == 0 {
        return Ok(());
    }
    let code = raw as u32;
    if let Some(label) = testrun::crash_label(code) {
        eprintln!("process crashed with {label} (0x{code:08X})");
    }
    std::process::exit(raw);
}

/// A fresh folder name for one run of a file's tests, where `std.testing` makes each test's own
/// folder; made only when a test asks.
fn temp_tests_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    env::temp_dir().join(format!("strata_tests_{}_{n}", std::process::id()))
}

/// A fresh path for a built program to run from: files with the same name, tested in parallel,
/// each get their own.
fn temp_exe_path(input: &Path) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let stem = input.file_stem().and_then(|s| s.to_str()).filter(|s| *s != "-").unwrap_or("stdin");
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    env::temp_dir().join(format!("{stem}_{}_{n}.exe", std::process::id()))
}

pub(super) fn check(inv: &Invocation) -> Outcome {
    let as_json = inv.flag("--json");
    // Each thing checked, with what it warned about; or the first error in the source.
    let mut checked: Vec<(String, Vec<Diagnostic>)> = Vec::new();
    // Asked for JSON, a caller gets JSON whatever went wrong, including a manifest that
    // cannot be read before anything is checked. A usage mistake is still told as one.
    let target = match target(inv) {
        Ok(target) => target,
        Err(Failure::Failed(message)) if as_json => {
            let e = Diagnostic::new(crate::diag::Span::default(), "", message);
            println!("{}", diagnostics_json(Some(&e), &[]));
            return Err(Failure::Reported);
        }
        Err(failure) => return Err(failure),
    };
    let outcome: Result<(), ProjectError> = match target {
        Target::File(input) => {
            // Only a program needs `main`: require it when the file is the entry of an `exe`
            // or `gui` project. Any other file may be a kit module.
            let (entry, source) = entry_of(&input)?;
            let needs_main = project::entry_project_kind(&entry).is_some_and(|kind| kind.needs_main());
            match project::libraries_for(&entry) {
                Ok(libraries) => {
                    let request = BuildRequest {
                        source,
                        libraries,
                        root: project::import_root_for(&entry),
                        ..BuildRequest::new(&entry, Product::Check { needs_main })
                    };
                    driver::build(&request)
                        .map(|result| checked.push((shown(&input), result.warnings)))
                        .map_err(ProjectError::from)
                }
                Err(message) => Err(ProjectError::from(message)),
            }
        }
        Target::Projects(projects) => projects.iter().try_for_each(|project| {
            let result = project.check(None)?;
            let name = &project.shown_name();
            let what = match project.package.kind {
                TargetKind::Kit => format!("kit {name} ({})", modules(result.modules)),
                _ => name.clone(),
            };
            checked.push((what, result.warnings));
            Ok(())
        }),
    };
    if !as_json {
        for (what, warnings) in &checked {
            for warning in warnings {
                inv.report.warning(warning);
            }
            println!("OK: {what} passed typecheck and bottom-up visibility checks");
        }
    }
    // As JSON the warnings are part of the one object printed, with the error if there is one.
    let warnings: Vec<&Diagnostic> = checked.iter().flat_map(|(_, warnings)| warnings).collect();
    match outcome {
        Ok(()) => {
            if as_json {
                println!("{}", diagnostics_json(None, &warnings));
            }
            Ok(())
        }
        Err(ProjectError::Source(e)) if as_json => {
            println!("{}", diagnostics_json(Some(&e), &warnings));
            Err(Failure::Reported)
        }
        // Asked for JSON, a caller gets JSON whatever went wrong: an error that belongs to
        // no line of source (a manifest, a missing file) is reported with no position.
        Err(e) if as_json => {
            let e = Diagnostic::new(crate::diag::Span::default(), "", e.to_string());
            println!("{}", diagnostics_json(Some(&e), &warnings));
            Err(Failure::Reported)
        }
        Err(e) => Err(Failure::failed(e)),
    }
}
