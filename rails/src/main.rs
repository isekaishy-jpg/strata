//! `strata-rails`: Strata's checks beyond the compiler (RAILS.md). It is a program of its own, built
//! on the compiler's library, released with `strata.exe` and locked to its build; `strata rails`
//! starts it.
//!
//! A run reports what it finds; the exit code says only whether rails could run: 0 when it ran,
//! 1 when it could not (a compiler from another build, a program that does not compile, a check
//! this build does not have), 2 for a command line it cannot read.

mod command;
mod exact;
mod limit;
mod lock;
mod mutate;
mod native;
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

/// The checks a level runs: its own and every lower level's.
fn checks_of(level: Level) -> Vec<Check> {
    let mut checks = Vec::new();
    for l in Level::ALL.into_iter().filter(|l| *l <= level) {
        checks.extend_from_slice(match l {
            Level::Light => &[Check::Static][..],
            Level::Moderate => &[Check::Native],
            Level::Heavy => &[Check::Memory, Check::Threads, Check::Audit],
            Level::Full => &[Check::Mutate],
        });
    }
    checks
}

/// The program, or with `--test` the file's tests, checked as the compiler checks it: what every
/// check starts from.
fn check(file: &Path, tests: bool) -> Result<(), String> {
    let product = if tests { Product::Tests } else { Product::Program };
    strata::driver::check_program(&BuildRequest { checks: true, ..BuildRequest::new(file, product) }).map_err(|d| d.to_string())?;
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

/// A name or path as a command line needs it: quoted when it holds a space or a quote.
fn quoted(s: &str) -> String {
    if s.is_empty() || s.contains([' ', '"', '\t']) { format!("\"{}\"", s.replace('"', "\\\"")) } else { s.to_string() }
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
    // A test's own words when it fails: the last line it wrote that is not a runner's mark.
    let said = || {
        let all = format!("{out}{err}");
        all.lines().rfind(|l| !l.starts_with('\u{2}') && !l.trim().is_empty()).unwrap_or("it stopped the program").trim().to_string()
    };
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

/// How many thread orders `threads` tries when `--seeds` does not say.
const DEFAULT_SEEDS: u32 = 8;
/// The most orders `--exhaustive` tries before it says there are more.
const MOST_ORDERS: usize = 2000;

/// Whether a run is worth reporting over the others: something found, or a test that failed.
fn noteworthy(r: &report::Run) -> bool {
    r.has_findings() || matches!(r.status, report::Status::Failed(_) | report::Status::NotChecked(_) | report::Status::Limit(_))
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
        max_memory: request.max_memory.unwrap_or_else(limit::default_limit),
    };
    let prepared = exact::prepare(file, &options)?;
    let shown = strata::locate::display(file);
    let check = if threads { "threads" } else { "memory" };
    let mut flags = format!("--{check}");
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
        if request.exhaustive {
            let mut next = Some(Vec::new());
            let mut tried = 0;
            while let Some(f) = next {
                if tried == MOST_ORDERS {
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
            return found(in_turn, first.1, first.2, format!("every order, {tried} of them, all clean"));
        }
        let n = request.seeds.unwrap_or(DEFAULT_SEEDS);
        for seed in 1..=n as u64 {
            let (o, out, err) = run_once(Some((Order::Seed(seed), span)), given);
            let r = make(&o, &out, &err, replay(&format!(" --seed {seed}")));
            if noteworthy(&r) {
                return found(r, out, err, format!("seed {seed}, after {} clean", seed));
            }
        }
        found(in_turn, first.1, first.2, format!("in turn and seeds 1 to {n}, all clean"))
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
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        for (i, t) in prepared.tests.iter().enumerate() {
            if wanted.as_ref().is_some_and(|w| !t.0.contains(w.as_str())) {
                continue;
            }
            let given = exact::Given {
                env: vec![
                    ("STRATA_TEST_RUNNER".into(), "1".into()),
                    ("STRATA_TEST_TEMP".into(), temp.display().to_string()),
                    ("STRATA_TEST_FILE".into(), stem.clone()),
                ],
                stdin: Some(format!("{i}\n").into_bytes()),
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
            "{{\"file\":{},\"checks\":[\"mutate\"],\"mutants\":{},\"noticed\":{},\"survived\":[{}],\"unreached\":[{}],\"failing\":[{}]}}",
            report::json_str(&shown),
            o.mutants,
            o.noticed,
            survived.join(","),
            unreached.join(","),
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

fn run(request: Request) -> ExitCode {
    if request.is_empty() {
        print!("{}", command::choices());
        return ExitCode::SUCCESS;
    }
    let Some(file) = &request.file else {
        eprintln!("strata-rails needs the .str file to check");
        return ExitCode::from(2);
    };
    // Windows refuses rails memory a quarter past its own limit, which it watches itself.
    let most = request.max_memory.unwrap_or_else(limit::default_limit);
    limit::cap(most + most / 4);
    let mut checks = request.level.map(checks_of).unwrap_or_default();
    checks.extend_from_slice(&request.checks);
    checks.sort();
    checks.dedup();
    let (can, cannot): (Vec<Check>, Vec<Check>) = checks.into_iter().partition(|c| matches!(c, Check::Memory | Check::Threads | Check::Native | Check::Static | Check::Mutate));
    // The program's errors first. A check that runs builds the program itself and reports them
    // alike, so the front end runs here only when none will (BUG 251).
    if can.is_empty()
        && let Err(message) = check(file, request.test.is_some())
    {
        eprintln!("{message}");
        return ExitCode::from(1);
    }
    // `threads` is `memory` with threads in many orders: it runs instead, not as well.
    let exact = if can.contains(&Check::Threads) { Some(true) } else { can.contains(&Check::Memory).then_some(false) };
    if let Some(threads) = exact
        && let Err(message) = exact_check(file, &request, threads)
    {
        eprintln!("{message}");
        return ExitCode::from(1);
    }
    if can.contains(&Check::Static) {
        let shown = strata::locate::display(file);
        match stat::check(file, request.test.is_some()) {
            Ok(o) if request.json => println!("{}", static_json(&shown, &o)),
            Ok(o) => {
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
                return ExitCode::from(1);
            }
        }
    }
    if can.contains(&Check::Native) {
        let shown = strata::locate::display(file);
        match native::check(file, request.test.clone(), &request.args, &shown) {
            Ok(runs) if request.json => println!("{}", report::json(&shown, &["native"], &runs)),
            Ok(runs) => report::print("native", &runs),
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        }
    }
    if can.contains(&Check::Mutate)
        && let Err(message) = mutate(file, &request)
    {
        eprintln!("{message}");
        return ExitCode::from(1);
    }
    if cannot.is_empty() {
        return ExitCode::SUCCESS;
    }
    let names: Vec<String> = cannot.iter().map(|c| format!("`{}`", c.name())).collect();
    eprintln!("this build of strata-rails cannot run {} yet", names.join(", "));
    ExitCode::from(1)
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
    let args: Vec<String> = std::env::args().skip(1).collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_level_runs_the_ones_below() {
        assert_eq!(checks_of(Level::Light), vec![Check::Static]);
        assert_eq!(checks_of(Level::Moderate), vec![Check::Static, Check::Native]);
        assert_eq!(checks_of(Level::Full).len(), Check::ALL.len());
    }
}
