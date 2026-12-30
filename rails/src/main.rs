//! `strata-rails`: Strata's checks beyond the compiler (REFERENCE.md §12). It is a program of its own, built
//! on the compiler's library, released with `strata.exe` and locked to its build; `strata rails`
//! starts it.
//!
//! A run reports what it finds; the exit code says only whether rails could run: 0 when it ran,
//! 1 when it could not (a compiler from another build, a program that does not compile, a check
//! this build does not have), 2 for a command line it cannot read. With `--deny-findings` a run
//! that found anything (a finding, a leak, a test that failed) ends with 3, for a build step
//! that is to stop on it.

mod audit;
mod command;
mod compiled;
mod levels;
mod exact;
mod limit;
mod lock;
mod mutate;
mod native;
mod started;
mod stat;
mod report;

use std::cell::RefCell;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use command::{Check, Level, Line, Request};
use exact::race::{self, Order};
use strata::driver::{BuildRequest, Product};

/// The request for building `file` as `product`, `--debug`, as `strata` builds one file given by
/// name: with the libraries and the import root of the project it is in (BUG 261).
pub fn request_for(file: &Path, product: Product) -> Result<BuildRequest, String> {
    Ok(BuildRequest {
        checks: true,
        libraries: strata::project::libraries_for(file)?,
        root: strata::project::import_root_for(file),
        ..BuildRequest::new(file, product)
    })
}

/// What `file` is checked as where nothing runs: its tests, a program, or, for a kit's module or a DLL,
/// neither: they have no `main`.
pub fn checked_as(file: &Path, tests: bool) -> Product {
    match strata::project::entry_project_kind(file) {
        _ if tests => Product::Tests,
        Some(kind) if !kind.needs_main() => Product::Check { needs_main: false, tests: false },
        _ => Product::Program,
    }
}

/// The program, or with `--test` the file's tests, checked as the compiler checks it: what every
/// check starts from.
fn check(file: &Path, tests: bool) -> Result<(), String> {
    strata::driver::check_program(&request_for(file, checked_as(file, tests))?).map_err(|d| d.to_string())?;
    Ok(())
}

/// Output kept in memory: a test's, read for its marks and its messages.
#[derive(Clone, Default)]
struct Capture(Rc<RefCell<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }
}

/// `s` as one word of a command line, as Windows' programs read it: a `\` before a quote is doubled,
/// and so is one before the quote that ends it.
fn quoted(s: &str) -> String {
    if !s.is_empty() && !s.contains([' ', '"', '\t']) {
        return s.to_string();
    }
    let mut out = String::from("\"");
    let mut before = 0;
    for c in s.chars() {
        if c == '"' {
            out.push_str(&"\\".repeat(before + 1));
        }
        before = if c == '\\' { before + 1 } else { 0 };
        out.push(c);
    }
    out + &"\\".repeat(before) + "\""
}

/// The run of a program or a test as the report tells it.
fn report_run(test: Option<&(String, Option<String>)>, index: usize, outcome: &exact::Outcome, out: &str, err: &str, replay: String) -> report::Run {
    let mut run = report::Run {
        test: test.map(|t| t.0.clone()),
        status: report::Status::Ok,
        finding: None,
        stack: Vec::new(),
        leaks: report::group_leaks(&outcome.leaks),
        unchecked: outcome.unchecked.clone(),
        instructions: outcome.steps,
        replay,
        orders: None,
    };
    let said = || report::last_said(out, err);
    let ended = test.and_then(|_| report::ended_itself(out, said));
    run.status = match (&outcome.end, test) {
        (exact::End::Finding(f), _) => {
            run.finding = Some(f.message.clone());
            run.stack = f.stack.clone();
            report::Status::Finding
        }
        (exact::End::Foreign { call, stack }, _) => {
            run.stack = stack.clone();
            report::Status::NotChecked(call.clone())
        }
        (exact::End::Limit { why, stack }, _) => {
            run.stack = stack.clone();
            report::Status::Limit(why.clone())
        }
        (exact::End::Exit(_) | exact::End::Stopped(_), Some(_)) if let Some(ended) = ended => ended,
        (exact::End::Exit(code), None) => report::Status::Exited(*code),
        (exact::End::Stopped(code), None) => report::Status::Stopped(*code),
        // A test passes as the runner says: its pass mark written; one that expects a stop, a stop
        // with its text.
        (exact::End::Exit(_), Some((_, expects))) => {
            let passed = out.contains(&format!("\u{2}T={index}\n"));
            match (passed, expects) {
                (true, None) => report::Status::Ok,
                (true, Some(text)) => report::Status::Failed(format!("it ran to its end, but it expects the program to stop saying \"{text}\"")),
                (false, _) => report::Status::Failed(said()),
            }
        }
        (exact::End::Stopped(_), Some((_, expects))) => match expects {
            Some(text) if out.contains(text.as_str()) || err.contains(text.as_str()) => report::Status::Ok,
            Some(text) => report::Status::Failed(format!("it stopped the program, as expected, but without the text \"{text}\"")),
            None => report::Status::Failed(said()),
        },
    };
    run
}

/// How many thread orders `threads` tries when `--seeds` does not say, and at `full` beyond every
/// order of a small test.
const DEFAULT_SEEDS: u32 = 8;
const FULL_SEEDS: u32 = 100;
/// The most orders `--exhaustive` tries before it says there are more.
const MOST_ORDERS: usize = 2000;

/// Whether a run is worth reporting over the others: something found, a test that failed, or a program
/// that its own `panic`, `assert` or check stopped (BUG 633).
fn noteworthy(r: &report::Run) -> bool {
    r.has_findings() || matches!(r.status, report::Status::Failed(_) | report::Status::Stopped(_) | report::Status::NotChecked(_) | report::Status::Limit(_))
}

/// Run `memory` (R1) or `threads` (R2): the program on the exact engine, or with `--test` each test
/// of the file in a run of its own, through the test runner's protocol. With `threads`, each runs
/// in several thread orders: in turn first, then by seed or every order, and the first order that
/// finds something is the one reported. Then the report, or with `--json` the report for tools.
fn exact_check(file: &Path, request: &Request, threads: bool) -> Result<(), String> {
    let options = exact::Options {
        strict: request.strict,
        isolate: request.isolate,
        args: request.args.clone(),
        tests: request.test.is_some(),
        native_calls: request.native_calls,
        threads: None,
        max_memory: request.max_memory.unwrap_or_else(strata::memory::half_the_machine),
    };
    let prepared = exact::prepare(file, &options)?;
    let shown = strata::locate::display(file);
    let check = if threads { "threads" } else { "memory" };
    // A replay runs on this engine too: `memory` alone is the compiled one, so it says
    // `--exact`; a replay of `threads` names its order, which this engine alone takes.
    let mut flags = if threads { format!("--{check}") } else { format!("--{check} --exact") };
    for (on, flag) in [(request.isolate, " --isolate"), (request.strict, " --strict"), (request.native_calls, " --native-calls")] {
        if on {
            flags.push_str(flag);
        }
    }
    // One run in thread order `order`, its output kept.
    let run_once = |order: Option<(Order, u64)>, given: &exact::Given| {
        let o = exact::Options { threads: order, ..options.clone() };
        let (out, err) = (Capture::default(), Capture::default());
        let outcome = exact::execute(&prepared, file, &o, given, Box::new(out.clone()), Box::new(err.clone()));
        (outcome, out.text(), err.text())
    };
    // Every order asked for of one program or test: the run to report, its output, and which
    // orders were tried. `replay` is the command for a run, given its order's own flags.
    let orders = |given: &exact::Given, make: &dyn Fn(&exact::Outcome, &str, &str, String) -> report::Run, replay: &dyn Fn(&str) -> String| {
        let first = run_once(Some((Order::Turns, 0)), given);
        let span = first.0.sync_steps;
        let in_turn = make(&first.0, &first.1, &first.2, replay(" --seed 0"));
        let found = |r: report::Run, out: String, err: String, note: String| {
            let mut r = r;
            r.orders = Some(note);
            (r, out, err)
        };
        if let Some(seed) = request.seed {
            if seed == 0 {
                return found(in_turn, first.1, first.2, "seed 0, in turn".into());
            }
            let (o, out, err) = run_once(Some((Order::Seed(seed), span)), given);
            let r = make(&o, &out, &err, replay(&format!(" --seed {seed}")));
            return found(r, out, err, format!("seed {seed}"));
        }
        if noteworthy(&in_turn) {
            return found(in_turn, first.1, first.2, "seed 0, in turn, the first tried".into());
        }
        // Every order; when there are more than can be tried and seeds are asked for too (`full`),
        // the seeds go on from there.
        let mut every = false;
        if request.exhaustive {
            let mut next = Some(Vec::new());
            let mut tried = 0;
            while let Some(f) = next {
                if tried == MOST_ORDERS {
                    if request.seeds.is_some() {
                        every = true;
                        break;
                    }
                    return found(in_turn, first.1, first.2, format!("the first {MOST_ORDERS} of every order, all clean; there are more"));
                }
                let (o, out, err) = run_once(Some((Order::Every(f), span)), given);
                tried += 1;
                let r = make(&o, &out, &err, replay(" --exhaustive"));
                if noteworthy(&r) {
                    return found(r, out, err, format!("every order: found in order {tried} of them, which --exhaustive reaches again"));
                }
                next = race::next_order(&o.choices);
            }
            if !every {
                return found(in_turn, first.1, first.2, format!("every order, {tried} of them, all clean"));
            }
        }
        let n = request.seeds.unwrap_or(DEFAULT_SEEDS);
        for seed in 1..=n as u64 {
            let (o, out, err) = run_once(Some((Order::Seed(seed), span)), given);
            let r = make(&o, &out, &err, replay(&format!(" --seed {seed}")));
            if noteworthy(&r) {
                return found(r, out, err, format!("seed {seed}, after {} clean", seed));
            }
        }
        let tried = if every { format!("the first {MOST_ORDERS} of every order and seeds 1 to {n}") } else { format!("in turn and seeds 1 to {n}") };
        found(in_turn, first.1, first.2, format!("{tried}, all clean"))
    };
    let mut runs = Vec::new();
    if request.test.is_some() {
        let wanted = request.test.clone().flatten();
        // As the test runner runs them: in the project's root (or here), told the file and a folder
        // of their own, each test's number on standard input.
        let here = std::env::current_dir().unwrap_or_default();
        let folder = file.parent().map(Path::to_path_buf).unwrap_or_else(|| here.clone());
        let root = strata::project::Project::find(&folder).ok().flatten().map(|p| p.root).unwrap_or(here);
        let temp = std::env::temp_dir().join(format!("strata_rails_tests_{}", std::process::id()));
        for (i, t) in prepared.tests.iter().enumerate() {
            if wanted.as_ref().is_some_and(|w| !t.0.contains(w.as_str())) {
                continue;
            }
            let given = exact::Given {
                env: vec![
                    ("STRATA_TEST_RUNNER".into(), "1".into()),
                    ("STRATA_TEST_TEMP".into(), temp.display().to_string()),
                ],
                stdin: Some(format!("{i}\n").into_bytes()),
                heard: Rc::default(),
                cwd: Some(root.display().to_string()),
            };
            let replay = |order: &str| format!("strata rails {flags}{order} --test {} {}", quoted(&t.0), quoted(&shown));
            let make = |o: &exact::Outcome, out: &str, err: &str, replay: String| report_run(Some(t), i, o, out, err, replay);
            if threads {
                runs.push(orders(&given, &make, &replay).0);
            } else {
                let (outcome, out, err) = run_once(None, &given);
                runs.push(make(&outcome, &out, &err, replay("")));
            }
        }
        let _ = std::fs::remove_dir_all(&temp);
        if runs.is_empty() {
            return Err(format!("{shown} has no test whose name holds \"{}\"", wanted.unwrap_or_default()));
        }
    } else {
        let args: String = request.args.iter().map(|a| format!(" {}", quoted(a))).collect();
        let replay = |order: &str| format!("strata rails {flags}{order} {}{}", quoted(&shown), if args.is_empty() { String::new() } else { format!(" --{args}") });
        let make = |o: &exact::Outcome, out: &str, err: &str, replay: String| report_run(None, 0, o, out, err, replay);
        if threads {
            // The reported order's output, as the program wrote it.
            let (run, out, err) = orders(&exact::Given::default(), &make, &replay);
            if !request.json {
                print!("{out}");
                eprint!("{err}");
            }
            runs.push(run);
        } else {
            // A program's output is its own: passed through, unless the report is for tools.
            let (out, err) = (Capture::default(), Capture::default());
            let (o, e): (Box<dyn Write>, Box<dyn Write>) =
                if request.json { (Box::new(out.clone()), Box::new(err.clone())) } else { (Box::new(std::io::stdout()), Box::new(std::io::stderr())) };
            let outcome = exact::execute(&prepared, file, &options, &exact::Given::default(), o, e);
            runs.push(make(&outcome, &out.text(), &err.text(), replay("")));
        }
    }
    if request.json {
        println!("{}", report::json(&shown, &[check], &runs));
    } else {
        report::print(check, &runs);
    }
    Ok(())
}

/// Run `mutate` (R6) over the file's tests, then report the mutants no test noticed.
fn mutate(file: &Path, request: &Request) -> Result<(), String> {
    let only = request.test.clone().flatten();
    let o = mutate::run(file, only.as_deref())?;
    // A mutant no test noticed, and a test that fails as written, are what mutate finds.
    report::found(o.survived.len() + o.failing.len());
    let shown = strata::locate::display(file);
    if request.json {
        let point = |p: &mutate::Point| {
            format!(
                "{{\"file\":{},\"line\":{},\"function\":{},\"change\":{}",
                report::json_str(&p.file),
                p.line,
                report::json_str(&p.function),
                report::json_str(&p.change)
            )
        };
        let names = |v: &[String]| v.iter().map(|n| report::json_str(n)).collect::<Vec<_>>().join(",");
        let survived: Vec<String> = o.survived.iter().map(|(p, t)| format!("{},\"tests\":[{}]}}", point(p), names(t))).collect();
        let unreached: Vec<String> = o.unreached.iter().map(|p| format!("{}}}", point(p))).collect();
        println!(
            "{{\"file\":{},\"checks\":[\"mutate\"],\"mutants\":{},\"noticed\":{},\"survived\":[{}],\"unreached\":[{}],\"unused\":[{}],\"failing\":[{}]}}",
            report::json_str(&shown),
            o.mutants,
            o.noticed,
            survived.join(","),
            unreached.join(","),
            names(&o.unused),
            names(&o.failing)
        );
        return Ok(());
    }
    for (p, tests) in &o.survived {
        eprintln!(
            "rails mutate: not noticed: {}:{}, in {}: {}; the test{} reaching it passed: {}",
            p.file,
            p.line,
            p.function,
            p.change,
            if tests.len() == 1 { "" } else { "s" },
            tests.join(", ")
        );
    }
    for p in &o.unreached {
        eprintln!("rails mutate: reached by no test: {}:{}, in {}: {}", p.file, p.line, p.function, p.change);
    }
    if !o.unused.is_empty() {
        eprintln!("rails mutate: used by no test, and not changed: {}", o.unused.join(", "));
    }
    if !o.failing.is_empty() {
        eprintln!("rails mutate: left out, failing as the file is written: {}", o.failing.join(", "));
    }
    eprintln!(
        "rails mutate: {} mutant{}: {} noticed by the tests, {} not noticed, {} reached by no test",
        o.mutants,
        if o.mutants == 1 { "" } else { "s" },
        o.noticed,
        o.survived.len(),
        o.unreached.len()
    );
    Ok(())
}

/// The checks `can` over one file: the program, or with `--test` its tests.
fn run_file(file: &Path, request: &Request, can: &[Check]) -> Result<(), ()> {
    // The program's errors first. A check that runs builds the program itself and reports them
    // alike, so the front end runs here only when none will (BUG 251).
    if can.is_empty()
        && let Err(message) = check(file, request.test.is_some())
    {
        eprintln!("{message}");
        return Err(());
    }
    // `threads` is `memory` with threads: it runs instead, not as well. Both run on the compiled
    // engine (M334, M339) unless the exact one is asked for: `--exact`, `full`, or by what only the
    // exact engine has: an order of threads to replay or try (`--seed`, `--exhaustive`), an empty host
    // (`--isolate`), casts refused (`--strict`) and foreign calls made for real (`--native-calls`).
    let only_exact = request.seed.is_some() || request.exhaustive || request.isolate || request.strict || request.native_calls;
    let on_exact = request.exact || request.level == Some(Level::Full) || only_exact;
    let threads = can.contains(&Check::Threads);
    let exact = if !on_exact { None } else if threads { Some(true) } else { can.contains(&Check::Memory).then_some(false) };
    if !on_exact && (threads || can.contains(&Check::Memory)) {
        let shown = strata::locate::display(file);
        let (engine, name) = if threads { (native::Engine::Threads, "threads") } else { (native::Engine::Memory, "memory") };
        match native::check(file, request.test.clone(), &request.args, &shown, engine, request.json) {
            Ok(runs) if request.json => println!("{}", report::json(&shown, &[name], &runs)),
            Ok(runs) => report::print(name, &runs),
            Err(message) => {
                eprintln!("{message}");
                return Err(());
            }
        }
    }
    if let Some(threads) = exact
        && let Err(message) = exact_check(file, request, threads)
    {
        eprintln!("{message}");
        return Err(());
    }
    if can.contains(&Check::Static) {
        let shown = strata::locate::display(file);
        match stat::check(file, request.test.is_some()) {
            Ok(o) if request.json => {
                report::found(o.findings.len());
                println!("{}", static_json(&shown, &o));
            }
            Ok(o) => {
                report::found(o.findings.len());
                for f in &o.findings {
                    eprintln!("rails static: finding: {}:{}: the program {}", f.file, f.line, f.text);
                }
                for h in &o.hints {
                    eprintln!("rails static: hint: {}:{}: {}", h.file, h.line, h.text);
                }
                for (file, s) in &o.surface {
                    if s.int_to_ptr + s.foreign_calls > 0 {
                        eprintln!(
                            "rails static: unchecked in {file}: {} integer-to-pointer cast{} ({} of them arithmetic), {} foreign call{}",
                            s.int_to_ptr,
                            if s.int_to_ptr == 1 { "" } else { "s" },
                            s.arithmetic,
                            s.foreign_calls,
                            if s.foreign_calls == 1 { "" } else { "s" }
                        );
                    }
                }
                eprintln!("rails static: {} finding{}, {} hint{}", o.findings.len(), if o.findings.len() == 1 { "" } else { "s" }, o.hints.len(), if o.hints.len() == 1 { "" } else { "s" });
            }
            Err(message) => {
                eprintln!("{message}");
                return Err(());
            }
        }
    }
    if can.contains(&Check::Native) {
        let shown = strata::locate::display(file);
        match native::check(file, request.test.clone(), &request.args, &shown, native::Engine::Native, request.json) {
            Ok(runs) if request.json => println!("{}", report::json(&shown, &["native"], &runs)),
            Ok(runs) => report::print("native", &runs),
            Err(message) => {
                eprintln!("{message}");
                return Err(());
            }
        }
    }
    if can.contains(&Check::Mutate)
        && let Err(message) = mutate(file, request)
    {
        eprintln!("{message}");
        return Err(());
    }
    Ok(())
}

/// The project `here` is in. A workspace's own folder is several, and rails checks one.
fn one_project(here: &Path) -> Result<Option<strata::project::Project>, String> {
    use strata::project::{Project, TargetKind};
    if let Some(found) = Project::find_all(here)?
        && found.workspace
        && Project::of_file_in(here)?.is_none_or(|p| p.package.kind == TargetKind::Megakit)
    {
        let members: Vec<String> = found.projects.iter().map(|p| strata::locate::display(&p.root)).collect();
        return Err(match members.is_empty() {
            true => "this workspace has no members to check".to_string(),
            false => format!("this is a workspace, and rails checks one project at a time: run it in the folder of one ({})", members.join(", ")),
        });
    }
    Project::find(here)
}

fn run(request: Request) -> ExitCode {
    if request.is_empty() {
        print!("{}", command::choices());
        return ExitCode::SUCCESS;
    }
    // The project the file is in, or with no file the one here.
    let here = std::env::current_dir().unwrap_or_default();
    let found = match request.file.as_ref().and_then(|f| f.parent()) {
        Some(folder) => strata::project::Project::of_file_in(&here.join(folder)),
        None => one_project(&here),
    };
    let project = match found {
        Ok(p) => p,
        Err(message) => {
            // Of a file in a folder that is not there, it is the file that was asked for.
            match request.file.as_ref().map(|f| (f, std::fs::metadata(f))) {
                Some((file, Err(e))) => eprintln!("{}: error: failed to open source file: {e}", file.display()),
                _ => eprintln!("{message}"),
            }
            return ExitCode::from(1);
        }
    };
    let settings = match &project {
        Some(p) => match levels::settings(&p.root.join(strata::project::MANIFEST_NAME)) {
            Ok(s) => s,
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        },
        None => levels::Settings::default(),
    };
    // One file, or every file of the project here with tests (its entry when none has).
    let files: Vec<std::path::PathBuf> = match (&request.file, &project) {
        (Some(f), _) => vec![f.clone()],
        (None, Some(p)) => match p.test_files() {
            Ok(t) if !t.is_empty() => t,
            Ok(_) => p.entry().into_iter().collect(),
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        },
        (None, None) => {
            eprintln!("strata-rails needs the .str file to check, or to be run in a project's folder");
            return ExitCode::from(2);
        }
    };
    if files.is_empty() {
        eprintln!("the project has neither tests nor an entry file for rails to check");
        return ExitCode::from(1);
    }
    // Windows refuses rails memory a quarter past its own limit, which it watches itself.
    let most = request.max_memory.unwrap_or_else(strata::memory::half_the_machine);
    limit::cap(most + most / 4);
    let mut checks = request.level.map(|l| levels::checks_of(l, &settings)).unwrap_or_default();
    checks.extend_from_slice(&request.checks);
    checks.sort();
    checks.dedup();
    // A level gives `threads` its seeds: a few at `heavy`, every order for a small test and many
    // seeds for the rest at `full`; flags given say otherwise.
    let mut request = request;
    if let Some(level) = request.level {
        if request.seeds.is_none() {
            request.seeds = match level {
                Level::Full => Some(settings.full_seeds.unwrap_or(FULL_SEEDS)),
                _ => settings.seeds,
            };
        }
        if level == Level::Full && request.seed.is_none() {
            request.exhaustive = true;
        }
    }
    let per_file: Vec<Check> = checks.iter().copied().filter(|c| *c != Check::Audit).collect();
    for file in &files {
        let mut r = request.clone();
        r.file = Some(file.clone());
        // A level runs its checks over the tests, where there are tests; and of a project's files, only a
        // program's entry is run as one.
        let program = strata::project::entry_project_kind(file).is_some_and(|k| k.needs_main());
        if (r.level.is_some() || request.file.is_none() && !program) && r.test.is_none() && levels::has_tests(file) {
            r.test = Some(None);
        }
        let mut can = per_file.clone();
        // A DLL with no tests has nothing to run.
        if request.file.is_none() && !program && r.test.is_none() {
            can.retain(|c| *c == Check::Static);
            if can.len() < per_file.len() {
                eprintln!("{} has no tests and is no program: only what needs nothing run is checked", strata::locate::display(file));
            }
            // Asked only for what must run something, rails could not.
            if can.is_empty() && request.level.is_none() && checks == per_file {
                return ExitCode::from(1);
            }
        }
        // The audit and a level's steps build what they need themselves.
        if !can.is_empty() && run_file(file, &r, &can).is_err() {
            return ExitCode::from(1);
        }
    }
    if checks.contains(&Check::Audit) {
        let file = &files[0];
        let shown = strata::locate::display(file);
        let audited = audit::run(file, request.against.as_deref());
        if let Ok(said) = &audited {
            report::found(said.iter().filter(|s| s.finding).count());
        }
        match audited {
            Ok(said) if request.json => {
                let lines: Vec<String> = said.iter().map(|s| format!("{{\"finding\":{},\"text\":{}}}", s.finding, report::json_str(&s.text))).collect();
                println!("{{\"file\":{},\"check\":\"audit\",\"lines\":[{}],\"findings\":{}}}", report::json_str(&shown), lines.join(","), said.iter().filter(|s| s.finding).count());
            }
            Ok(said) => {
                for s in &said {
                    eprintln!("rails audit: {}{}", if s.finding { "finding: " } else { "" }, s.text);
                }
                let n = said.iter().filter(|s| s.finding).count();
                eprintln!("rails audit: {n} finding{}", if n == 1 { "" } else { "s" });
            }
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        }
    }
    // What the level runs beyond the checks, each step said under the level it belongs to.
    if let Some(level) = request.level {
        let root = project.as_ref().map(|p| p.root.clone()).unwrap_or(here);
        let mut findings = 0;
        let mut lines: Vec<String> = Vec::new();
        for step in levels::steps_of(level) {
            let at = if matches!(step, levels::Step::ReleaseTests | levels::Step::Reproducible) { "moderate" } else { "light" };
            match levels::run_step(step, &files, project.as_ref(), &root) {
                Ok(said) => {
                    for s in said {
                        findings += s.finding as usize;
                        if request.json {
                            lines.push(format!("{{\"level\":\"{at}\",\"finding\":{},\"text\":{}}}", s.finding, report::json_str(&s.text)));
                        } else {
                            eprintln!("rails {at}: {}{}", if s.finding { "finding: " } else { "" }, s.text);
                        }
                    }
                }
                Err(message) => {
                    eprintln!("{message}");
                    return ExitCode::from(1);
                }
            }
        }
        report::found(findings);
        if request.json {
            println!("{{\"level\":\"{}\",\"steps\":[{}],\"findings\":{findings}}}", level.name(), lines.join(","));
        } else {
            eprintln!("rails {}: {findings} finding{} beyond the checks", level.name(), if findings == 1 { "" } else { "s" });
        }
    }
    if request.deny_findings && report::any_found() {
        return ExitCode::from(3);
    }
    ExitCode::SUCCESS
}

/// `static`'s report for tools.
fn static_json(file: &str, o: &stat::Outcome) -> String {
    let said = |v: &[stat::Said]| v.iter().map(|s| format!("{{\"file\":{},\"line\":{},\"text\":{}}}", report::json_str(&s.file), s.line, report::json_str(&s.text))).collect::<Vec<_>>().join(",");
    let surface: Vec<String> = o
        .surface
        .iter()
        .map(|(f, s)| format!("{{\"file\":{},\"int_to_ptr\":{},\"arithmetic\":{},\"foreign_calls\":{}}}", report::json_str(f), s.int_to_ptr, s.arithmetic, s.foreign_calls))
        .collect();
    format!(
        "{{\"file\":{},\"checks\":[\"static\"],\"findings\":[{}],\"hints\":[{}],\"surface\":[{}]}}",
        report::json_str(file),
        said(&o.findings),
        said(&o.hints),
        surface.join(",")
    )
}

fn main() -> ExitCode {
    strata::job::end_where_nobody_reads();
    // `args` panics at one that is no text, as a file's name may be; this names no file.
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    // Rails as the compiler, for the tests a level runs (`levels::AS_COMPILER`).
    if args.first().is_some_and(|a| a == levels::AS_COMPILER) {
        let rest: Vec<String> = args[1..].to_vec();
        return strata::stack::with_room(move || strata::cli::run(rest));
    }
    let line = match command::read(&args) {
        Ok(line) => line,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match line {
        Line::Help => {
            print!("{}", command::choices());
            ExitCode::SUCCESS
        }
        Line::Version => {
            println!("strata-rails {} (compiler build {})", env!("CARGO_PKG_VERSION"), strata::BUILD);
            ExitCode::SUCCESS
        }
        Line::Run(request) => {
            if let Err(message) = lock::check() {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
            strata::stack::with_room(move || run(request))
        }
    }
}

// Which checks each level runs is `levels`' to test.
