//! How much memory the compiler takes from Windows, and the most it may.
//!
//! What a build holds grows with the program: some hundreds of bytes for each word and mark of its
//! source. A program large enough, or a mistake in one that is worked out while compiling, would
//! otherwise take the whole machine. A command has a limit (`limit_to`): past it, or when Windows
//! has no more to give, the process says so and ends with status 1, having written nothing it was not
//! already writing. The limit is on the compiler alone, not on the programs it runs. Code that uses the
//! compiler as a library has no limit unless it sets one.

use std::alloc::Layout;
use std::fmt::Write;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const NO_LIMIT: u64 = u64::MAX;

/// The bytes taken from Windows and not given back: pages (`heap`), and larger blocks one by one.
static TAKEN: AtomicU64 = AtomicU64::new(0);
static LIMIT: AtomicU64 = AtomicU64::new(NO_LIMIT);
/// Whether the limit is one that was asked for.
static ASKED: AtomicBool = AtomicBool::new(false);

const COMMIT_AND_RESERVE: u32 = 0x3000;
const READ_WRITE: u32 = 4;
const RELEASE: u32 = 0x8000;
const STDERR: u32 = -12i32 as u32;

#[repr(C)]
#[derive(Default)]
struct MemoryStatus {
    length: u32,
    load: u32,
    total_physical: u64,
    available_physical: u64,
    total_page_file: u64,
    available_page_file: u64,
    total_virtual: u64,
    available_virtual: u64,
    available_extended_virtual: u64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(at: *mut u8, size: usize, how: u32, access: u32) -> *mut u8;
    fn VirtualFree(at: *mut u8, size: usize, how: u32) -> i32;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    fn GetStdHandle(which: u32) -> *mut u8;
    fn WriteFile(file: *mut u8, bytes: *const u8, count: u32, written: *mut u32, overlapped: *mut u8) -> i32;
    fn GetCurrentProcess() -> *mut u8;
    fn TerminateProcess(process: *mut u8, status: u32) -> i32;
}

/// Half the machine's memory, in bytes: the limit of a command that is given none.
pub fn half_the_machine() -> u64 {
    let mut status = MemoryStatus { length: size_of::<MemoryStatus>() as u32, ..Default::default() };
    // SAFETY: `status` is a MEMORYSTATUSEX with its length set, as the call asks.
    if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 { status.total_physical / 2 } else { 4 << 30 }
}

/// The value of `--max-memory` in bytes: `3`, or `3GB`.
pub fn gigabytes(text: &str) -> Result<u64, String> {
    match text.trim_end_matches(['G', 'B', 'g', 'b']).parse::<u64>().ok().and_then(|n| n.checked_mul(1 << 30)) {
        Some(bytes) if bytes > 0 => Ok(bytes),
        _ => Err(format!("--max-memory takes a number of gigabytes, 1 or more, not '{text}'")),
    }
}

/// End the process when it would hold more than `asked` bytes, or half the machine's when none is asked.
pub fn limit_to(asked: Option<u64>) {
    ASKED.store(asked.is_some(), Ordering::Relaxed);
    LIMIT.store(asked.unwrap_or_else(half_the_machine), Ordering::Relaxed);
}

/// `size` bytes in whole pages from Windows, zeroed and aligned to 64 KiB, or null.
pub(crate) fn pages(size: usize) -> *mut u8 {
    // SAFETY: asks for new memory wherever there is room.
    counted(size, || unsafe { VirtualAlloc(null_mut(), size, COMMIT_AND_RESERVE, READ_WRITE) })
}

/// Give back what `pages` gave.
///
/// # Safety
/// `at` came from `pages(size)`, and nothing uses it.
pub(crate) unsafe fn free_pages(at: *mut u8, size: usize) {
    unsafe { VirtualFree(at, 0, RELEASE) };
    gave_back(size);
}

/// A block too large for a page, which `ask` asks Windows for, or null.
pub(crate) fn large(layout: Layout, ask: impl FnOnce() -> *mut u8) -> *mut u8 {
    counted(layout.size(), ask)
}

fn counted(size: usize, ask: impl FnOnce() -> *mut u8) -> *mut u8 {
    let taken = TAKEN.fetch_add(size as u64, Ordering::Relaxed) + size as u64;
    let limit = LIMIT.load(Ordering::Relaxed);
    if taken > limit {
        stop(limit, true);
    }
    let got = ask();
    if got.is_null() {
        gave_back(size);
        if limit != NO_LIMIT {
            stop(limit, false);
        }
    }
    got
}

#[cfg(test)]
pub(crate) fn taken() -> u64 {
    TAKEN.load(Ordering::Relaxed)
}

pub(crate) fn gave_back(size: usize) {
    TAKEN.fetch_sub(size as u64, Ordering::Relaxed);
}

/// Text put together where nothing can be allocated. What does not fit is left out.
struct Line {
    text: [u8; 240],
    len: usize,
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let n = s.len().min(self.text.len() - self.len);
        self.text[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// `bytes` in gigabytes, to a tenth.
struct Gb(u64);

impl std::fmt::Display for Gb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tenths = (self.0 as u128 * 10 + (1 << 29)) >> 30;
        write!(f, "{}.{} GB", tenths / 10, tenths % 10)
    }
}

/// What a process that can have no more memory says.
fn why(limit: u64, taken: u64, past_limit: bool, asked: bool) -> Line {
    let mut line = Line { text: [0; 240], len: 0 };
    let whose = if asked { "" } else { ", half of this machine's" };
    let _ = if past_limit {
        writeln!(line, "the compiler needs more than {} of memory for this{whose} (--max-memory sets the limit)", Gb(limit))
    } else {
        writeln!(line, "Windows has no more memory to give: the compiler has taken {}", Gb(taken))
    };
    line
}

/// Say why there is no more memory and end the process: at once, with no code of any thread run, since
/// all of it may allocate.
#[cold]
fn stop(limit: u64, past_limit: bool) -> ! {
    static STOPPING: AtomicBool = AtomicBool::new(false);
    if !STOPPING.swap(true, Ordering::Relaxed) {
        let line = why(limit, TAKEN.load(Ordering::Relaxed), past_limit, ASKED.load(Ordering::Relaxed));
        // SAFETY: writes `line.len` bytes of `line.text`, and then ends this process. The handle may be
        // none, and the call then does nothing.
        unsafe {
            WriteFile(GetStdHandle(STDERR), line.text.as_ptr(), line.len as u32, &mut 0, null_mut());
            TerminateProcess(GetCurrentProcess(), 1);
        }
    }
    // Another thread is ending the process.
    loop {
        std::thread::yield_now();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Held by a test that looks at what is taken while it takes much more than the others.
    pub(crate) static MUCH: Mutex<()> = Mutex::new(());

    #[test]
    fn a_limit_is_whole_gigabytes() {
        assert_eq!((gigabytes("3"), gigabytes("3GB")), (Ok(3 << 30), Ok(3 << 30)));
        for wrong in ["0", "-1", "1.5", "lots", "", "99999999999999"] {
            assert_eq!(gigabytes(wrong), Err(format!("--max-memory takes a number of gigabytes, 1 or more, not '{wrong}'")));
        }
        assert!(half_the_machine() >= 1 << 28);
    }

    #[test]
    fn what_is_said_fits_its_line() {
        let said = |past, asked| {
            let line = why(u64::MAX, u64::MAX, past, asked);
            String::from_utf8(line.text[..line.len].to_vec()).unwrap()
        };
        assert_eq!(said(true, true), "the compiler needs more than 17179869184.0 GB of memory for this (--max-memory sets the limit)\n");
        assert!(said(true, false).contains("GB of memory for this, half of this machine's (--max-memory") && said(true, false).ends_with('\n'));
        assert!(said(false, false).ends_with(" GB\n"));
        assert_eq!(Gb((3 << 30) / 2).to_string(), "1.5 GB");
    }

    #[test]
    fn a_large_block_is_counted_while_it_is_held() {
        // Far more than the other tests running beside this one hold at once.
        const BIG: usize = 2 << 30;
        let _alone = MUCH.lock().unwrap_or_else(|e| e.into_inner());
        let before = TAKEN.load(Ordering::Relaxed);
        let block: Vec<u8> = Vec::with_capacity(BIG);
        assert!(TAKEN.load(Ordering::Relaxed) > before + (BIG as u64) / 2);
        drop(block);
        assert!(TAKEN.load(Ordering::Relaxed) < before + (BIG as u64) / 2);
    }
}
