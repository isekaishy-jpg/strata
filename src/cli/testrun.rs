//! Running a test program's tests (REFERENCE.md §11). The program announces each test as it starts
//! and as it passes (`std/testrun.str`), so when it stops, with a failed `assert`, a crash or a
//! time limit, the test running then has failed and the program is started again at the next.
//! A test that needs it (`TestInfo::isolated`) runs in a process of its own.

use crate::quick::VecDeque;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::testcache::Times;
use crate::driver::TestInfo;

/// How long one test may run before it has failed, unless `--timeout` says.
pub(super) const DEFAULT_LIMIT: Duration = Duration::from_secs(120);

/// How long a test runs before it is reported as slow, while it still runs.
pub(super) const SLOW: Duration = Duration::from_secs(10);

/// How the tests of a run are watched: the time limit, what to call, once, with a test's number
/// when it has run longer than `SLOW`, and what to call each time a quarter of a second passes
/// with nothing from the program (to write out what is waiting to be printed).
pub(super) struct Watch<'a> {
    /// What the program is told through its environment (`std.testing`'s settings).
    pub env: Vec<(&'static str, String)>,
    /// The folder it runs in, if not this one's.
    pub dir: Option<std::path::PathBuf>,
    pub limit: Duration,
    pub on_slow: &'a mut dyn FnMut(usize),
    pub on_quiet: &'a mut dyn FnMut(),
}

/// What became of one test.
pub(super) struct TestResult {
    pub index: usize,
    /// What it printed, its standard output and error together, in order.
    pub output: String,
    /// How it ended.
    pub ended: Ended,
    /// How long it ran, from its start to its pass or the program's end.
    pub time: Duration,
    /// The fixtures it read (`testing.fixture`), as named.
    pub fixtures: Vec<String>,
    /// The points of the program's code it reached, when the program records them
    /// (`std.testrun.reached`); `None` when it does not.
    pub reached: Option<Vec<u64>>,
    /// What the runs of a `bench` took, when they are timed.
    pub times: Option<Times>,
    /// Why it failed, the way the program ended; `None` when it passed or was skipped.
    pub failure: Option<String>,
    /// Why it was skipped (`testing.skip`).
    pub skipped: Option<String>,
}

/// How a test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
    /// It returned.
    Passed,
    /// The program stopped while it ran: a failed `assert`, a `panic`, a crash.
    Stopped,
    /// An error reached it (`try` in a test), which is no stop that a test may expect.
    Errored,
    /// It ended itself, neither passed nor failed.
    Skipped,
    /// It ran past the time limit and was stopped.
    TimedOut,
    /// The program stopped before it began.
    NotBegun,
}

/// Run the tests of the program at `exe` numbered in `chosen`, in order, calling `report` as each
/// one ends.
pub(super) fn run_all(exe: &Path, tests: &[TestInfo], chosen: &[usize], watch: &mut Watch, report: &mut dyn FnMut(&TestResult)) -> Result<Vec<TestResult>, String> {
    let mut results = Vec::with_capacity(chosen.len());
    // Tests that share a process go together until one that must run alone.
    let mut shared = Vec::new();
    for &index in chosen {
        if tests[index].isolated {
            run_batch(exe, &shared, watch, &mut results, report)?;
            shared.clear();
            run_batch(exe, &[index], watch, &mut results, report)?;
        } else {
            shared.push(index);
        }
    }
    run_batch(exe, &shared, watch, &mut results, report)?;
    Ok(results)
}

/// Run `indices` in one process, starting it again after each test that stops it.
fn run_batch(exe: &Path, indices: &[usize], watch: &mut Watch, results: &mut Vec<TestResult>, report: &mut dyn FnMut(&TestResult)) -> Result<(), String> {
    let mut left: VecDeque<usize> = indices.iter().copied().collect();
    while !left.is_empty() {
        let sent: Vec<usize> = left.iter().copied().collect();
        // Each result is reported as soon as it is known. Tests begin in the order they were
        // sent, so each one that began is the front.
        let run = one_process(exe, &sent, watch, &mut |result| {
            left.pop_front();
            report(&result);
            results.push(result);
        })?;
        if run.began == 0 {
            // The program stopped before its first test began: that test cannot be run.
            let index = left.pop_front().expect("a test was left");
            let result = TestResult {
                index,
                output: run.before,
                ended: Ended::NotBegun,
                time: Duration::ZERO,
                fixtures: Vec::new(),
                reached: None,
                times: None,
                failure: Some(format!("the program stopped before the test began ({})", run.status)),
                skipped: None,
            };
            report(&result);
            results.push(result);
        }
    }
    Ok(())
}

/// What one run of the program did.
struct ProcessRun {
    /// How many tests began: each passed, or was the one running when the program stopped.
    began: usize,
    /// What the program printed before its first test began.
    before: String,
    /// How the program ended.
    status: String,
}

/// The marks `std/testrun.str` writes: `\x02T+n\n` as test `n` starts, `\x02T=n\n` as it passes,
/// `\x02T.\n` at the end, and `\x02R<p>,<p>...\n` with the points of the code the test reached when
/// the program records them; `\x02F<path>\n`, written for each file a test reads (by `std.fs`,
/// `std.mmap` and `testing.fixture`); `\x02V<name>\n` for each environment variable it reads;
/// `\x02S<why>\n` when the test skips itself; `\x02B<fastest> <quarter> <middle> <three quarters>
/// <rounds>\n`, what a timed bench's runs took, in nanoseconds for all their rounds; and `\x02T!\n` when an error has reached it.
enum Mark {
    Start(usize),
    Pass(usize),
    End,
    Fixture(String),
    Variable(String),
    Reached(Vec<u64>),
    Skip(String),
    Times(Times),
    Error,
}

fn mark(line: &[u8]) -> Option<Mark> {
    if let Some(path) = line.strip_prefix(&[2, b'F']) {
        return Some(Mark::Fixture(String::from_utf8_lossy(path).into_owned()));
    }
    if let Some(name) = line.strip_prefix(&[2, b'V']) {
        return Some(Mark::Variable(String::from_utf8_lossy(name).into_owned()));
    }
    if let Some(why) = line.strip_prefix(&[2, b'S']) {
        return Some(Mark::Skip(String::from_utf8_lossy(why).into_owned()));
    }
    if let Some(list) = line.strip_prefix(&[2, b'B']) {
        let took = std::str::from_utf8(list).ok()?.split(' ').map(|n| n.parse::<f64>().ok()).collect::<Option<Vec<f64>>>()?;
        let &[fastest, quarter, middle, three_quarters, rounds] = took.as_slice() else { return None };
        return (rounds > 0.0).then(|| {
            Mark::Times(Times { fastest: fastest / rounds, quarter: quarter / rounds, middle: middle / rounds, three_quarters: three_quarters / rounds })
        });
    }
    if let Some(list) = line.strip_prefix(&[2, b'R']) {
        let text = std::str::from_utf8(list).ok()?;
        if text.is_empty() {
            return Some(Mark::Reached(Vec::new()));
        }
        return text.split(',').map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<u64>>>().map(Mark::Reached);
    }
    let rest = line.strip_prefix(&[2, b'T'])?;
    let (&kind, digits) = rest.split_first()?;
    let number = || std::str::from_utf8(digits).ok()?.parse::<usize>().ok();
    match kind {
        b'+' => number().map(Mark::Start),
        b'=' => number().map(Mark::Pass),
        b'.' if digits.is_empty() => Some(Mark::End),
        b'!' if digits.is_empty() => Some(Mark::Error),
        _ => None,
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *mut std::ffi::c_void, name: *const u16) -> *mut std::ffi::c_void;
    fn AssignProcessToJobObject(job: *mut std::ffi::c_void, process: *mut std::ffi::c_void) -> i32;
    fn TerminateJobObject(job: *mut std::ffi::c_void, exit_code: u32) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

/// The test program and every process it starts, held in one Windows job, so that what a test
/// started ends when the program does or is stopped (BUG 341): a process left running holds the
/// program's output open, and the run would wait for it.
struct Job(*mut std::ffi::c_void);

impl Job {
    /// A job holding `child`, or none where Windows gives none. A process the program starts
    /// in the moment before it is put in the job is not held.
    fn holding(child: &std::process::Child) -> Option<Job> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: no attributes and no name are asked for; the handle is checked.
            let job = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
            if job.is_null() {
                return None;
            }
            let job = Job(job);
            // SAFETY: both handles are open: the job's just made, the child's owned by `child`.
            if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle().cast()) } == 0 {
                return None;
            }
            Some(job)
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            None
        }
    }

    /// Stop every process in the job.
    fn end(&self) {
        #[cfg(windows)]
        // SAFETY: the job's handle is open until this value is dropped.
        unsafe {
            TerminateJobObject(self.0, 1);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: the handle was made by `holding` and is closed nowhere else.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// How long the program's output is read for after the program itself has gone, when a process
/// no job holds still has it open.
const LEFT_OPEN: Duration = Duration::from_secs(2);

/// Start the program once with `indices` to run, and follow it until it ends or a test passes
/// the time limit, giving `deliver` each test's result as it ends.
fn one_process(exe: &Path, indices: &[usize], watch: &mut Watch, deliver: &mut dyn FnMut(TestResult)) -> Result<ProcessRun, String> {
    let limit = watch.limit;
    let (reader, writer) = std::io::pipe().map_err(|e| format!("failed to make a pipe: {e}"))?;
    let errors = writer.try_clone().map_err(|e| format!("failed to make a pipe: {e}"))?;
    let mut command = Command::new(exe);
    command.env("STRATA_TEST_RUNNER", "1").envs(watch.env.iter().map(|(k, v)| (*k, v.as_str())));
    if let Some(dir) = &watch.dir {
        command.current_dir(dir);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(writer)
        .stderr(errors)
        .spawn()
        .map_err(|e| format!("failed to run {}: {e}", exe.display()))?;
    // The command holds this side's copies of the pipe's writing end: dropped, the pipe closes
    // when the program ends, and the reading below sees its end.
    drop(command);
    let job = Job::holding(&child);
    // When the program was seen to have ended, its output perhaps still open.
    let mut gone: Option<Instant> = None;
    // The numbers go in from a thread of their own: the program reads them as it goes, and a
    // full pipe must not stop the reading of what it prints.
    let mut input = child.stdin.take().expect("stdin was piped");
    let list: String = indices.iter().map(|i| format!("{i}\n")).collect();
    let feeder = std::thread::spawn(move || {
        let _ = input.write_all(list.as_bytes());
    });
    // Each piece of output with when it came: this thread may be held up printing results, as by a pager
    // somebody is reading, and what happens in time is judged by the program's own.
    let (tx, rx) = mpsc::channel::<(Instant, Vec<u8>)>();
    let pump = std::thread::spawn(move || {
        let mut reader = reader;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send((Instant::now(), buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut began = 0;
    let mut before = Vec::new();
    let mut current: Option<(usize, Vec<u8>, Instant)> = None;
    // The fixtures the test running now has read, and the points it reached.
    let mut fixtures: Vec<String> = Vec::new();
    let mut reached: Option<Vec<u64>> = None;
    let mut times: Option<Times> = None;
    let mut pending: Vec<u8> = Vec::new();
    let mut timed_out = false;
    // Whether an error has reached the test running now.
    let mut errored = false;
    // Whether the test running now has been reported as slow.
    let mut told_slow = false;
    let output_to = |current: &mut Option<(usize, Vec<u8>, Instant)>, bytes: &[u8], before: &mut Vec<u8>| match current {
        Some((_, out, _)) => out.extend_from_slice(bytes),
        None => before.extend_from_slice(bytes),
    };
    // Up to when what the program did is known: all it wrote before that has been read.
    let mut now = Instant::now();
    loop {
        // The program's end and the time limit are looked at whether or not anything is being
        // written: a process the program started may write for as long as it likes.
        match gone {
            None => {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    // What it started ends with it, and the output with them.
                    if let Some(job) = &job {
                        job.end();
                    }
                    gone = Some(Instant::now());
                }
            }
            Some(since) if now.saturating_duration_since(since) >= LEFT_OPEN => break,
            Some(_) => {}
        }
        if gone.is_none()
            && let Some((_, _, started)) = &current
            && now.saturating_duration_since(*started) >= limit
        {
            let _ = child.kill();
            if let Some(job) = &job {
                job.end();
            }
            timed_out = true;
            break;
        }
        let wait = match &current {
            Some((_, _, started)) => limit.saturating_sub(started.elapsed()).min(Duration::from_millis(250)),
            None => Duration::from_millis(250),
        };
        match rx.recv_timeout(wait) {
            Ok((came, chunk)) => {
                now = came;
                pending.extend_from_slice(&chunk);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                now = Instant::now();
                (watch.on_quiet)();
                if let Some((index, _, started)) = &current
                    && !told_slow
                    && started.elapsed() >= SLOW
                {
                    told_slow = true;
                    (watch.on_slow)(*index);
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        // Everything before a mark is output; a mark is read once its line is whole. The chunk is
        // read with a cursor and what was read dropped once, so a burst of marks costs its length.
        let mut at = 0;
        loop {
            let Some(found) = pending[at..].iter().position(|&b| b == 2) else {
                output_to(&mut current, &pending[at..], &mut before);
                at = pending.len();
                break;
            };
            let start = at + found;
            output_to(&mut current, &pending[at..start], &mut before);
            at = start;
            let Some(len) = pending[at..].iter().position(|&b| b == b'\n') else {
                // A fixture's path, a list of points, a bench's times and why a test was skipped may be long, and
                // arrive in pieces: they are waited for whole. Any other mark is short.
                let long = matches!(pending.get(at + 1), Some(b'F' | b'R' | b'V' | b'S' | b'B'));
                if !long && pending.len() - at > 32 {
                    // Too long for a mark: it was the program's own byte.
                    output_to(&mut current, &pending[at..at + 1], &mut before);
                    at += 1;
                    continue;
                }
                break;
            };
            let end = at + len;
            match mark(&pending[at..end]) {
                Some(Mark::Start(index)) => {
                    current = Some((index, Vec::new(), now));
                    told_slow = false;
                    errored = false;
                    fixtures.clear();
                    reached = None;
                    times = None;
                }
                Some(Mark::Times(took)) => times = Some(took),
                Some(Mark::Reached(points)) => reached.get_or_insert_with(Vec::new).extend(points),
                Some(Mark::Fixture(path)) => {
                    if !fixtures.contains(&path) {
                        fixtures.push(path);
                    }
                }
                // Kept with the files, under a name no file has. The runner's own variables,
                // which it sets anew for each run, are not what a test depends on.
                Some(Mark::Variable(name)) => {
                    let kept = format!("{}{name}", super::testcache::VARIABLE);
                    if !name.starts_with("STRATA_") && !fixtures.contains(&kept) {
                        fixtures.push(kept);
                    }
                }
                Some(Mark::Pass(index)) => {
                    if let Some((_, out, started)) = current.take() {
                        let time = now.saturating_duration_since(started);
                        began += 1;
                        let fixtures = std::mem::take(&mut fixtures);
                        let reached = reached.take();
                        deliver(TestResult { index, output: String::from_utf8_lossy(&out).into_owned(), ended: Ended::Passed, time, fixtures, reached, times: times.take(), failure: None, skipped: None });
                    }
                }
                // The program ends with the test it skips, and is started again for the next.
                Some(Mark::Skip(why)) => {
                    if let Some((index, out, started)) = current.take() {
                        began += 1;
                        deliver(TestResult {
                            index,
                            output: String::from_utf8_lossy(&out).into_owned(),
                            ended: Ended::Skipped,
                            time: now.saturating_duration_since(started),
                            fixtures: std::mem::take(&mut fixtures),
                            reached: reached.take(),
                            times: None,
                            failure: None,
                            skipped: Some(why),
                        });
                    }
                }
                Some(Mark::Error) => errored = true,
                Some(Mark::End) => {}
                None => output_to(&mut current, &pending[at..=end], &mut before),
            }
            at = end + 1;
        }
        pending.drain(..at);
    }
    let _ = feeder.join();
    let status = child.wait().map_err(|e| format!("failed to wait for the test program: {e}"))?;
    // The reading ends when the output does. Should a process no job holds still have it open,
    // the reader is left to end with it: the run does not wait.
    let until = Instant::now() + LEFT_OPEN;
    loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = pump.join();
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
        }
    }
    output_to(&mut current, &pending, &mut before);
    let status = if timed_out {
        // A profile may give a limit that is no whole number of seconds.
        let shown = if limit.subsec_millis() == 0 { format!("{} s", limit.as_secs()) } else { format!("{} ms", limit.as_millis()) };
        format!("it did not finish within {shown}")
    } else {
        describe(status.code())
    };
    if let Some((index, out, started)) = current {
        let ended = match (timed_out, errored) {
            (true, _) => Ended::TimedOut,
            (_, true) => Ended::Errored,
            _ => Ended::Stopped,
        };
        let time = started.elapsed();
        began += 1;
        deliver(TestResult { index, output: String::from_utf8_lossy(&out).into_owned(), ended, time, fixtures, reached, times: None, failure: Some(status.clone()), skipped: None });
    }
    Ok(ProcessRun { began, before: String::from_utf8_lossy(&before).into_owned(), status })
}

/// How a program ended, from its exit code: a crash is named.
pub(super) fn describe(code: Option<i32>) -> String {
    let Some(code) = code else { return "the program was stopped".to_string() };
    let raw = code as u32;
    match crash_label(raw) {
        Some(label) => format!("the program crashed with {label} (0x{raw:08X})"),
        None => format!("the program ended with exit code {code}"),
    }
}

/// The name of a Windows status a crashed program ends with.
pub(super) fn crash_label(code: u32) -> Option<&'static str> {
    if code < 0x8000_0000 {
        return None;
    }
    Some(match code {
        0xC000_0005 => "STATUS_ACCESS_VIOLATION",
        0xC000_00FD => "STATUS_STACK_OVERFLOW",
        0xC000_0094 => "STATUS_INTEGER_DIVIDE_BY_ZERO",
        0xC000_0095 => "STATUS_INTEGER_OVERFLOW",
        0xC000_001D => "STATUS_ILLEGAL_INSTRUCTION",
        0xC000_0006 => "STATUS_IN_PAGE_ERROR",
        0xC000_0374 => "STATUS_HEAP_CORRUPTION",
        0x8000_0003 => "STATUS_BREAKPOINT",
        _ => "an NTSTATUS exception",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_past_the_time_limit_fails_and_the_next_runs() {
        let std_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("std");
        let src = "test \"first\" { }\ntest \"forever\" {\n    var n: i64 = 0\n    loop { n +%= 1 }\n}\ntest \"after\" { }\n";
        let request = crate::driver::BuildRequest {
            source: Some(src.to_string()),
            libraries: Some(crate::locate::Libraries::beside(&std_dir)),
            ..crate::driver::BuildRequest::new(std::env::temp_dir().join("strata_runner_limit").join("main.str"), crate::driver::Product::Tests)
        };
        let result = crate::driver::build(&request).unwrap_or_else(|e| panic!("{e}"));
        let exe = std::env::temp_dir().join(format!("strata_runner_limit_{}.exe", std::process::id()));
        std::fs::write(&exe, result.bytes().unwrap()).unwrap();
        let started = Instant::now();
        let all: Vec<usize> = (0..result.tests.len()).collect();
        let mut watch = Watch { env: Vec::new(), dir: None, limit: Duration::from_secs(1), on_slow: &mut |_| {}, on_quiet: &mut || {} };
        let results = run_all(&exe, &result.tests, &all, &mut watch, &mut |_| {}).unwrap();
        let _ = std::fs::remove_file(&exe);
        let outcomes: Vec<(usize, Option<String>)> = results.into_iter().map(|r| (r.index, r.failure)).collect();
        assert_eq!(outcomes, vec![(0, None), (1, Some("it did not finish within 1 s".to_string())), (2, None)]);
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
