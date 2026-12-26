//! A program started and followed to its end, by every check that runs one for real.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use strata::job::{Job, LEFT_OPEN};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetProcessTimes(process: *mut std::ffi::c_void, made: *mut u64, ended: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
}

/// What to say of a file or folder at `path` that could not be made.
pub fn not_made(path: &Path) -> impl FnOnce(std::io::Error) -> String + '_ {
    move |e| format!("failed to write {}: {e}", strata::locate::plain(path).display())
}

/// Start `cmd`. That Windows does not (its file is gone, or something keeps it closed) says nothing of the
/// program: it is an error of the check's, and no result of a run (BUG 750).
pub fn start(cmd: &mut Command) -> Result<Child, String> {
    cmd.spawn().map_err(|e| format!("could not start {}: {e}", cmd.get_program().to_string_lossy()))
}

/// A check's own folder among the temporary ones, gone when the check is done.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(check: &str) -> Result<Folder, String> {
        let path = std::env::temp_dir().join(format!("strata_rails_{check}_{}", std::process::id()));
        std::fs::create_dir_all(&path).map_err(not_made(&path))?;
        Ok(Folder(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Write `bytes` to the file `name` in it. Gives the file.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).map_err(not_made(&path))?;
        Ok(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How long `child` has worked: the time processors spent on it, which other programs do not add to.
fn worked(child: &Child) -> Duration {
    use std::os::windows::io::AsRawHandle;
    let (mut made, mut ended, mut kernel, mut user) = (0, 0, 0, 0);
    // SAFETY: the handle is open as long as `child`; each of the others takes a time, 8 bytes.
    let told = unsafe { GetProcessTimes(child.as_raw_handle().cast(), &mut made, &mut ended, &mut kernel, &mut user) };
    if told == 0 { Duration::ZERO } else { Duration::from_nanos(kernel.saturating_add(user).saturating_mul(100)) }
}

/// How a program ended.
pub struct Ended {
    /// Its exit code, or `None` when its time ran out and it was stopped.
    pub code: Option<i32>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub time: Duration,
}

/// Give what `from` gives, as it comes, to `to`, saying whether it is the errors and when it came.
fn read(from: Option<impl Read + Send + 'static>, errors: bool, to: &Sender<(bool, Instant, Vec<u8>)>) {
    let (Some(mut from), to) = (from, to.clone()) else { return };
    std::thread::spawn(move || {
        let mut b = [0; 64 * 1024];
        while let Ok(n @ 1..) = from.read(&mut b) {
            if to.send((errors, Instant::now(), b[..n].to_vec())).is_err() {
                break;
            }
        }
    });
}

/// Follow `child` until it ends, or stop it after `limit`, or once it has
/// worked for `work`. It is given `input`, and what it writes
/// where it is piped is kept, and passed on to `out` and `err` as it comes. What it started ends with
/// it when `alone`, as with a test, and goes on otherwise; neither is waited for (BUG 607).
pub fn follow(mut child: Child, input: Option<String>, alone: bool, (limit, work): (Duration, Duration), mut out: impl Write, mut err: impl Write) -> Ended {
    let started = Instant::now();
    let mut job = Job::holding(&child);
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        // From a thread of its own: a full pipe must not stop the reading of what it prints.
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let (tx, rx) = mpsc::channel();
    read(child.stdout.take(), false, &tx);
    read(child.stderr.take(), true, &tx);
    drop(tx);
    let mut ended = Ended { code: None, out: Vec::new(), err: Vec::new(), time: Duration::ZERO };
    let mut gone: Option<Instant> = None;
    let mut closed = false;
    loop {
        if gone.is_none() {
            let over = started.elapsed() > limit || work < Duration::MAX && worked(&child) > work;
            if let Ok(Some(status)) = child.try_wait() {
                ended.code = status.code();
                gone = Some(Instant::now());
            } else if over {
                let _ = child.kill();
                let _ = child.wait();
                gone = Some(Instant::now());
            }
            if gone.is_some() {
                ended.time = started.elapsed();
                match job.take() {
                    Some(job) if alone => job.end(),
                    job => _ = job.map(Job::let_go),
                }
            }
        }
        let nap = Duration::from_millis(2);
        if closed {
            if gone.is_some() {
                return ended;
            }
            std::thread::sleep(nap);
            continue;
        }
        match rx.recv_timeout(nap) {
            Ok((_, came, _)) if gone.is_some_and(|at| came > at + LEFT_OPEN) => return ended,
            Ok((errors, _, b)) => {
                let _ = if errors { err.write_all(&b).and_then(|()| err.flush()) } else { out.write_all(&b).and_then(|()| out.flush()) };
                if errors { &mut ended.err } else { &mut ended.out }.extend_from_slice(&b);
            }
            Err(RecvTimeoutError::Timeout) if gone.is_some_and(|at| at.elapsed() > LEFT_OPEN) => return ended,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => closed = true,
        }
    }
}
