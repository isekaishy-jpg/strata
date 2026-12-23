//! `strata bench`: the `bench "name" { }` blocks of a file or a project, timed (REFERENCE.md §11).
//!
//! They are in the file's test program, built in release, and run one at a time, so that nothing of
//! the run's own is timed beside them. `std.testing` times the runs of each and says what they took;
//! this gives the fastest and the middle one, beside what they took the last time on this machine.

use std::path::Path;

use super::build::{self, LeftOut, Target};
use super::testcache::{self, TestProgram, Times};
use super::testrun;
use super::{Failure, Invocation, Outcome};
use crate::driver::Product;
use crate::locate;
use crate::project::profile::Group;
use crate::project::{self, Mode};

/// How wide a bench's name is made at least, so that the times stand under each other.
const NAME: usize = 36;

/// A time in nanoseconds, in the unit that shows it best.
fn shown(ns: f64) -> String {
    let (value, unit) = match ns {
        n if n < 1e3 => (n, "ns"),
        n if n < 1e6 => (n / 1e3, "us"),
        n if n < 1e9 => (n / 1e6, "ms"),
        n => (n / 1e9, "s "),
    };
    format!("{value:.2} {unit}")
}

/// What a bench took beside the last time: a change only where the middle halves of the two lots of
/// runs do not meet.
fn change(now: &Times, before: Option<&Times>) -> String {
    let Some(before) = before else { return "first time here".to_string() };
    let share = |a: f64, b: f64| if b > 0.0 { format!("{:.1}%", (a / b - 1.0) * 100.0) } else { "much".to_string() };
    if now.three_quarters < before.quarter {
        format!("{} faster, middle was {}", share(before.middle, now.middle), shown(before.middle))
    } else if now.quarter > before.three_quarters {
        format!("{} slower, middle was {}", share(now.middle, before.middle), shown(before.middle))
    } else {
        "no change".to_string()
    }
}

/// Which benches are asked for, and what became of them.
struct Asked {
    /// Those whose names contain this.
    wanted: String,
    /// Those of this group: by the files, and by the time each took when `strata test` last worked it.
    group: Option<Group>,
    limit: std::time::Duration,
    timed: usize,
    failed: usize,
    left_out: LeftOut,
}

/// Time the benches of one built test program that are asked for.
fn time_file(input: &Path, program: &TestProgram, asked: &mut Asked, head: &mut dyn FnMut()) -> Result<(), Failure> {
    let tests = &program.tests;
    let named: Vec<usize> = (0..tests.len()).filter(|&i| tests[i].bench && tests[i].name.contains(&asked.wanted)).collect();
    let count = named.len();
    let chosen = build::quick_enough(named, input, false, tests, asked.group.as_ref().and_then(|group| group.profile.under));
    asked.left_out.tests += count - chosen.len();
    if chosen.is_empty() {
        program.done();
        return Ok(());
    }
    head();
    let wide = chosen.iter().map(|&i| tests[i].name.chars().count()).fold(NAME, usize::max);
    let temp = build::temp_tests_dir();
    let env = vec![("STRATA_TEST_TEMP", temp.display().to_string()), ("STRATA_BENCH", "1".to_string()), (crate::project::files::TOLD, program.files.clone())];
    let nth = testcache::same_name_before(tests);
    let mut last = testcache::read_times(input);
    let mut failed = 0;
    let mut watch = testrun::Watch { env, dir: build::project_root(input), limit: asked.limit, on_slow: &mut |_| {}, on_quiet: &mut || {} };
    let outcome = testrun::run_all(&program.exe, tests, &chosen, &mut watch, &mut |r| {
        let name = &tests[r.index].name;
        print!("{}", r.output);
        if let Some(why) = &r.skipped {
            println!("{name:<wide$} skipped: {why}");
        } else if let Some(why) = &r.failure {
            failed += 1;
            println!("{name:<wide$} FAILED: {why}");
        } else if let Some(times) = r.times {
            let key = (name.clone(), nth[r.index]);
            let change = change(&times, last.get(&key));
            println!("{name:<wide$} {:>10}   middle {:>10}   {change}", shown(times.fastest), shown(times.middle));
            last.insert(key, times);
        } else {
            println!("{name:<wide$} not timed: it ended before its rounds");
        }
    });
    program.done();
    let _ = std::fs::remove_dir(&temp);
    outcome.map_err(Failure::failed)?;
    testcache::write_times(input, &last);
    asked.timed += chosen.len();
    asked.failed += failed;
    Ok(())
}

pub(super) fn bench(inv: &Invocation) -> Outcome {
    if inv.value("--runs").is_some() {
        if inv.value("--profile").is_some() {
            return Err(Failure::misuse("'--runs' times a whole program, and '--profile' picks among benches; give one of them"));
        }
        return super::tools::bench_program(inv);
    }
    let (place, name) = build::place_and_name(inv);
    let target = build::target_at(inv, place.as_deref())?;
    let group = build::group(inv, place.as_deref())?;
    let limit = build::time_limit(inv, group.as_ref())?;
    let mut asked = Asked { wanted: name.unwrap_or_default(), group, limit, timed: 0, failed: 0, left_out: LeftOut::default() };
    let outside = |asked: &Asked, file: &Path| asked.group.as_ref().is_some_and(|group| !group.takes(file));
    let mut broken = 0;
    match target {
        Target::File(input) if outside(&asked, &input) => asked.left_out.add(project::tests_in(&input, true)),
        Target::File(input) => {
            let request = build::test_request(build::file_request(inv, &input, Product::Tests)?, false);
            let program = testcache::test_program(&input, &request, true)?;
            time_file(&input, &program, &mut asked, &mut || {})?;
        }
        Target::Projects(projects) => {
            build::refuse_stack_flag(inv)?;
            for project in &projects {
                for (file, count) in project.counted_files(true).map_err(Failure::failed)? {
                    if outside(&asked, &file) {
                        asked.left_out.add(count);
                        continue;
                    }
                    let request = project.request(&file, Product::Tests, Mode::Release, None).map_err(Failure::failed)?;
                    let program = match testcache::test_program(&file, &request, true) {
                        Ok(program) => program,
                        Err(Failure::Failed(message) | Failure::Misuse(message)) => {
                            eprintln!("{message}");
                            broken += 1;
                            continue;
                        }
                        Err(reported) => return Err(reported),
                    };
                    let head = || inv.report.status("Timing", locate::display(&file));
                    time_file(&file, &program, &mut asked, &mut { head })?;
                }
            }
        }
    }
    if let Some(group) = &asked.group {
        println!("{}", asked.left_out.text("bench(es)", &group.profile.name));
    }
    if asked.failed + broken > 0 {
        return Err(Failure::Reported);
    }
    if asked.timed == 0 {
        let wanted = &asked.wanted;
        let named = if wanted.is_empty() { String::new() } else { format!(" with '{wanted}' in its name") };
        inv.report.status("No benches", format!("here{named}"));
    }
    Ok(())
}
