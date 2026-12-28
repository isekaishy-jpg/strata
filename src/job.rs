//! The programs strata and rails start, held in a job. What a test started is ended with it
//! (BUG 341): a process left running holds the output of the program that started it open, and who
//! reads that would wait for it. And where strata or rails is itself ended from outside, Windows ends
//! what it was running (BUG 691).

use std::ffi::c_void;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::Duration;

/// How long the program's output is read for after the program itself has gone, when a process
/// no job holds still has it open.
pub const LEFT_OPEN: Duration = Duration::from_secs(2);

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *mut c_void, name: *const u16) -> *mut c_void;
    fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
    fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const ExtendedLimits, length: u32) -> i32;
    fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

/// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`, of which only the flags are given, and its number.
#[cfg(windows)]
#[repr(C)]
struct ExtendedLimits {
    times: [i64; 2],
    flags: u32,
    rest: [u64; 15],
}
#[cfg(windows)]
const EXTENDED_LIMIT_INFORMATION: i32 = 9;
/// What is in the job ends as the last handle to it is closed, as it is where this program ends.
#[cfg(windows)]
const LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
/// A program may start one outside the job, if it asks to.
#[cfg(windows)]
const LIMIT_BREAKAWAY_OK: u32 = 0x800;

/// A program and every process it starts, held in one Windows job.
pub struct Job(*mut c_void);

impl Job {
    /// A job holding `child`, or none where Windows gives none. A process the program starts
    /// in the moment before it is put in the job is not held.
    pub fn holding(child: &Child) -> Option<Job> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: no attributes and no name are asked for; the handle is checked.
            let job = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
            if job.is_null() {
                return None;
            }
            let job = Job(job);
            job.limit(LIMIT_KILL_ON_JOB_CLOSE | LIMIT_BREAKAWAY_OK);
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

    #[cfg(windows)]
    fn limit(&self, flags: u32) {
        let limits = ExtendedLimits { times: [0; 2], flags, rest: [0; 15] };
        // SAFETY: the job is open, and `limits` is what this class of information is, with its size.
        // Where Windows refuses it, the job is one without.
        unsafe {
            SetInformationJobObject(self.0, EXTENDED_LIMIT_INFORMATION, &limits, std::mem::size_of::<ExtendedLimits>() as u32);
        }
    }

    /// Let go of what is still in the job, once the program has ended by itself: it may have left
    /// another running on purpose.
    pub fn let_go(self) {
        #[cfg(windows)]
        self.limit(0);
    }

    /// Stop every process in the job.
    pub fn end(&self) {
        #[cfg(windows)]
        // SAFETY: the job's handle is open until this value is dropped.
        unsafe {
            TerminateJobObject(self.0, 1);
        }
    }
}

/// Whatever is still in the job ends with it, however this side came to give it up.
impl Drop for Job {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: the handle was made by `holding` and is closed nowhere else.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Takes Ctrl+C and Ctrl+Break, which go to every program of the console, and does nothing.
#[cfg(windows)]
unsafe extern "system" fn left_to_the_program(event: u32) -> i32 {
    (event <= 1) as i32
}

/// Run `command` to its end, as [`Command::status`]. Ctrl+C is the program's to answer: how it ended is
/// waited for.
pub fn run(command: &mut Command) -> std::io::Result<ExitStatus> {
    #[cfg(windows)]
    // SAFETY: the handler is a function of the kind asked for, and is there as long as the program.
    unsafe {
        SetConsoleCtrlHandler(Some(left_to_the_program), 1);
    }
    let mut child = command.spawn()?;
    let job = Job::holding(&child);
    let ended = child.wait()?;
    if let Some(job) = job {
        job.let_go();
    }
    Ok(ended)
}

/// Run `command` to its end and keep what it writes, as [`Command::output`].
pub fn output(command: &mut Command) -> std::io::Result<Output> {
    let child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let job = Job::holding(&child);
    let output = child.wait_with_output()?;
    if let Some(job) = job {
        job.let_go();
    }
    Ok(output)
}

/// End without a word where nobody reads what is printed any more, as after `strata test | head -1`:
/// `println!` panics there. Called once, as the program starts.
pub fn end_where_nobody_reads() {
    let told = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // `ERROR_BROKEN_PIPE` and `ERROR_NO_DATA`: the other end of the pipe is closed.
        let gone = |m: &String| m.starts_with("failed printing to") && (m.ends_with("(os error 109)") || m.ends_with("(os error 232)"));
        if info.payload().downcast_ref::<String>().is_some_and(gone) {
            std::process::exit(1);
        }
        told(info);
    }));
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_program_ends_with_its_job_unless_it_is_let_go() {
        let start = || Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        // By how soon it ends: its exit code is 0 then too.
        let since = std::time::Instant::now();
        let mut held = start();
        drop(Job::holding(&held).unwrap());
        held.wait().unwrap();
        assert!(since.elapsed().as_secs() < 20);
        let mut left = start();
        Job::holding(&left).unwrap().let_go();
        std::thread::sleep(Duration::from_millis(300));
        assert!(left.try_wait().unwrap().is_none());
        left.kill().unwrap();
        left.wait().unwrap();
    }
}
