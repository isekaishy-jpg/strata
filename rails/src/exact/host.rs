//! The world a program sees under rails (REFERENCE.md §12): its environment, its current directory, its
//! files and its clock. They are the host's, the real machine's, unless `--isolate` gives it an
//! empty one, as Miri's default does: no variables, a directory of its own in a file system held
//! in memory that starts empty, and a clock that starts at a fixed time and moves only as the
//! program runs and sleeps, so each run sees the same.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::rc::{Rc, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// The Windows error codes the shims give (`GetLastError`).
pub mod err {
    pub const FILE_NOT_FOUND: u32 = 2;
    pub const PATH_NOT_FOUND: u32 = 3;
    pub const ACCESS_DENIED: u32 = 5;
    pub const INVALID_HANDLE: u32 = 6;
    pub const NO_MORE_FILES: u32 = 18;
    pub const SHARING_VIOLATION: u32 = 32;
    pub const HANDLE_EOF: u32 = 38;
    pub const FILE_EXISTS: u32 = 80;
    pub const INVALID_PARAMETER: u32 = 87;
    pub const DISK_FULL: u32 = 112;
    pub const BUFFER_OVERFLOW: u32 = 111;
    pub const INSUFFICIENT_BUFFER: u32 = 122;
    pub const INVALID_NAME: u32 = 123;
    pub const NEGATIVE_SEEK: u32 = 131;
    pub const NOT_ENOUGH_MEMORY: u32 = 8;
    pub const GEN_FAILURE: u32 = 31;
    pub const TOO_MANY_POSTS: u32 = 298;
    pub const INVALID_ADDRESS: u32 = 487;
    pub const DIR_NOT_EMPTY: u32 = 145;
    pub const ALREADY_EXISTS: u32 = 183;
    pub const ENVVAR_NOT_FOUND: u32 = 203;
    pub const NOT_A_FOLDER: u32 = 267;
    pub const PRIVILEGE_NOT_HELD: u32 = 1314;
    pub const TIMEOUT: u32 = 1460;
    pub const NOT_A_REPARSE_POINT: u32 = 4390;
}

/// The real Windows, for what only it knows.
mod win {
    #[link(name = "bcryptprimitives", kind = "raw-dylib")]
    unsafe extern "system" {
        pub fn ProcessPrng(buf: *mut u8, len: usize) -> i32;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn SHGetKnownFolderPath(id: *const u8, flags: u32, user: *mut u8, path: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        pub fn CoTaskMemFree(p: *mut u16);
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetFullPathNameW(path: *const u16, room: u32, whole: *mut u16, name: *mut *mut u16) -> u32;
        pub fn GetFileAttributesExW(path: *const u16, level: i32, about: *mut [u32; 9]) -> i32;
        pub fn SetFileAttributesW(path: *const u16, marks: u32) -> i32;
        pub fn CreateFileW(path: *const u16, access: u32, share: u32, safe: *const u8, how: u32, flags: u32, like: isize) -> isize;
        pub fn DeleteFileW(path: *const u16) -> i32;
        pub fn CreateDirectoryW(path: *const u16, safe: *const u8) -> i32;
        pub fn RemoveDirectoryW(path: *const u16) -> i32;
        pub fn MoveFileExW(from: *const u16, to: *const u16, how: u32) -> i32;
        pub fn CopyFileW(from: *const u16, to: *const u16, only_new: i32) -> i32;
        pub fn GetLastError() -> u32;
        pub fn CreateSymbolicLinkW(at: *const u16, to: *const u16, flags: u32) -> u8;
        pub fn GetFileInformationByHandle(file: isize, about: *mut [u32; 13]) -> i32;
        pub fn GetFileInformationByHandleEx(file: isize, class: i32, about: *mut u8, room: u32) -> i32;
        pub fn DeviceIoControl(file: isize, code: u32, given: *const u8, n: u32, out: *mut u8, room: u32, got: *mut u32, later: *mut u8) -> i32;
        pub fn GetComputerNameW(name: *mut u16, room: *mut u32) -> i32;
    }
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    safe fn RtlUpcaseUnicodeChar(unit: u16) -> u16;
}

/// `name` as Windows compares names, by its own table of letters: the UTF-16 units of its capitals.
pub fn capitals(name: &str) -> Vec<u16> {
    name.encode_utf16().map(|unit| RtlUpcaseUnicodeChar(unit)).collect()
}

/// 100-nanosecond ticks from 1601 to 1970, and to 2026-01-01, where an isolated clock starts.
const FILETIME_1970: u64 = 116_444_736_000_000_000;
const ISOLATED_START: u64 = FILETIME_1970 + 1_767_225_600 * 10_000_000;
/// Where an isolated program finds itself.
pub const ISOLATED_DIR: &str = "C:\\rails";

/// In the file system held in memory, a file, or `None` for a folder.
struct Node {
    name: String,
    data: Option<Rc<Contents>>,
}

/// What a file held in memory has in it. A program that has it open keeps it when its name is
/// changed or taken away, as on Windows.
#[derive(Default)]
pub struct Contents {
    bytes: RefCell<Vec<u8>>,
    /// What each handle open to it may do: gone once the handle is closed.
    opened: RefCell<Vec<Weak<Opened>>>,
    /// Taken away or replaced: it has no name any more.
    gone: Cell<bool>,
}

/// What a handle may do with its file, and what it lets others do meanwhile.
#[derive(Clone, Copy)]
pub struct Opened {
    read: bool,
    write: bool,
    /// Every write goes to the end (`FILE_APPEND_DATA` without `FILE_WRITE_DATA`).
    append: bool,
    delete: bool,
    /// Nothing is run from an isolated file, but others must let it be read all the same.
    execute: bool,
    share: u32,
}

const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;
const SHARE_DELETE: u32 = 4;

impl Opened {
    /// From `CreateFile`'s access and share mode.
    fn new(access: u32, share: u32) -> Opened {
        const ALL: u32 = 0x1000_0000;
        let write = access & (0x4000_0000 | ALL | 0x2) != 0;
        Opened {
            read: access & (0x8000_0000 | ALL | 0x1) != 0,
            write,
            append: !write && access & 0x4 != 0,
            delete: access & (ALL | 0x1_0000) != 0,
            execute: access & (0x2000_0000 | ALL | 0x20) != 0,
            share,
        }
    }

    /// Whether what `other` does is what this one lets others do. One that only asks about the file has no say.
    fn lets(&self, other: &Opened) -> bool {
        let asks = !(self.read || self.execute || self.write || self.append || self.delete);
        asks || !((other.read || other.execute) && self.share & SHARE_READ == 0 || (other.write || other.append) && self.share & SHARE_WRITE == 0 || other.delete && self.share & SHARE_DELETE == 0)
    }
}

impl Contents {
    fn holding(bytes: Vec<u8>) -> Rc<Contents> {
        Rc::new(Contents { bytes: RefCell::new(bytes), opened: RefCell::default(), gone: Cell::new(false) })
    }

    /// Whether any handle is open to it, if only to ask: nothing is put in its place then.
    fn is_open(&self) -> bool {
        self.opened.borrow().iter().any(|o| o.strong_count() > 0)
    }

    /// Whether the handles open to it now let it be opened as `new` too, and `new` lets them be.
    fn may(&self, new: &Opened) -> Result<(), u32> {
        self.opened.borrow_mut().retain(|o| o.strong_count() > 0);
        let fits = self.opened.borrow().iter().filter_map(Weak::upgrade).all(|o| o.lets(new) && new.lets(&o));
        if fits { Ok(()) } else { Err(err::SHARING_VIOLATION) }
    }
}

/// A file a program has open.
pub enum OpenFile {
    Real(std::fs::File),
    /// In the isolated file system: the file, where reading and writing are, and what they may do.
    Memory { file: Rc<Contents>, pos: Cell<u64>, how: Rc<Opened> },
}

pub struct Host {
    pub isolate: bool,
    pub vars: Vec<(String, String)>,
    pub cwd: String,
    pub command_line: String,
    pub exe_path: String,
    /// The isolated file system, by lower-case path.
    memory: HashMap<String, Node>,
    start: Instant,
    /// Milliseconds the clock has been moved by sleeping and waiting that rails did not do.
    waited_ms: u64,
    /// What the program reads from standard input, when rails gives it (a test's number, as the
    /// test runner sends it), and how much it has read.
    pub stdin: Option<Vec<u8>>,
    stdin_at: usize,
    /// What has been read of rails' own standard input, for each run of the program to read it from its
    /// start.
    pub heard: Rc<RefCell<Vec<u8>>>,
    /// Random bytes given so far, for an isolated program's, which are the same on every run.
    drawn: u64,
}

fn io_error(e: &std::io::Error) -> u32 {
    // Windows' own number where there is one.
    if let Some(n) = e.raw_os_error() {
        return n as u32;
    }
    match e.kind() {
        std::io::ErrorKind::NotFound => err::FILE_NOT_FOUND,
        std::io::ErrorKind::PermissionDenied => err::ACCESS_DENIED,
        std::io::ErrorKind::AlreadyExists => err::FILE_EXISTS,
        std::io::ErrorKind::DirectoryNotEmpty => err::DIR_NOT_EMPTY,
        _ => err::ACCESS_DENIED,
    }
}

impl Node {
    fn size(&self) -> u64 {
        self.data.as_ref().map_or(0, |d| d.bytes.borrow().len() as u64)
    }
}

/// How long a file of the isolated file system, which is in rails' memory, may be.
const ISOLATED_MOST: usize = 1 << 31;

/// Taking a file's name away, or giving it another: what has it open must share that.
const TAKING_AWAY: Opened = Opened { read: false, write: false, append: false, delete: true, execute: false, share: SHARE_READ | SHARE_WRITE | SHARE_DELETE };
/// Opening the folder a file is moved into, which may turn out to be no folder.
const MOVING_INTO: Opened = Opened { write: true, delete: false, share: SHARE_READ | SHARE_WRITE, ..TAKING_AWAY };

/// `FSCTL_GET_REPARSE_POINT`.
pub const LEADS: u32 = 0x0009_00A8;

/// `s` as Windows' `W` calls take it.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// What a call to Windows came to, by whether it did it.
fn did(done: i32) -> Result<(), u32> {
    if done != 0 { Ok(()) } else { Err(unsafe { win::GetLastError() }) }
}

/// What is at a path, a link itself, as `GetFileAttributesEx` tells it: its attributes, when it was
/// made, last read and last written, and its size. Of what is isolated, those times are now.
#[derive(Clone, Copy)]
pub struct About {
    pub marks: u32,
    pub times: [u64; 3],
    pub size: u64,
    /// Of one a listing found, what kind of link it is, 0 for none.
    pub tag: u32,
}

impl About {
    pub fn dir(&self) -> bool {
        self.marks & 0x10 != 0
    }
}

/// The attributes of a folder, or of a file as it is made: to be archived.
fn marks_of(dir: bool) -> u32 {
    if dir { 0x10 } else { 0x20 }
}

impl Host {
    /// The world for a program: the host's, or with `isolate` an empty one. `program` is the
    /// path its executable would have, and `args` what follows it on its command line.
    pub fn new(isolate: bool, program: &str, args: &[String]) -> Host {
        let (vars, cwd, exe_path) = if isolate {
            (Vec::new(), ISOLATED_DIR.to_string(), format!("{ISOLATED_DIR}\\{}", program.rsplit(['\\', '/']).next().unwrap_or(program)))
        } else {
            let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_else(|_| "C:\\".into());
            let exe = std::path::absolute(program).map(|p| p.display().to_string()).unwrap_or_else(|_| program.to_string());
            // One that is no text is as near to it as text comes.
            let vars = std::env::vars_os().map(|(n, v)| (n.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()));
            (vars.collect(), cwd, exe)
        };
        // A program's own name is read up to the next quote, whatever is in it.
        let mut line = if exe_path.contains([' ', '\t']) { format!("\"{exe_path}\"") } else { exe_path.clone() };
        for a in args {
            line.push(' ');
            line.push_str(&crate::quoted(a));
        }
        let mut host = Host {
            isolate,
            vars,
            cwd,
            command_line: line,
            exe_path,
            memory: HashMap::new(),
            start: Instant::now(),
            waited_ms: 0,
            stdin: None,
            stdin_at: 0,
            heard: Rc::default(),
            drawn: 0,
        };
        if isolate {
            for dir in ["C:", ISOLATED_DIR, &format!("{ISOLATED_DIR}\\temp")] {
                host.memory.insert(Self::key(dir), Node { name: dir.rsplit('\\').next().unwrap_or(dir).to_string(), data: None });
            }
        }
        host
    }

    // ------------------------------------------------------------------ environment

    pub fn var(&self, name: &str) -> Option<&str> {
        let name = capitals(name);
        self.vars.iter().find(|(n, _)| capitals(n) == name).map(|(_, v)| v.as_str())
    }

    pub fn set_var(&mut self, name: &str, value: Option<&str>) -> Result<(), u32> {
        // A name may begin with `=`, as Windows' own `=C:` does, and has no other.
        if name.is_empty() || name.chars().skip(1).any(|c| c == '=') {
            return Err(err::INVALID_PARAMETER);
        }
        let as_compared = capitals(name);
        let at = self.vars.iter().position(|(n, _)| capitals(n) == as_compared);
        match (at, value) {
            // One that is there stays written as it was, whatever letters it is set by.
            (Some(at), Some(v)) => self.vars[at].1 = v.to_string(),
            (Some(at), None) => drop(self.vars.remove(at)),
            (None, Some(v)) => self.vars.push((name.to_string(), v.to_string())),
            (None, None) => {}
        }
        Ok(())
    }

    /// Up to `n` bytes of standard input: what rails gives the program, the host's own, or
    /// (isolated) nothing.
    pub fn read_stdin(&mut self, n: usize) -> Vec<u8> {
        if let Some(given) = &self.stdin {
            let from = self.stdin_at.min(given.len());
            let to = (from + n).min(given.len());
            self.stdin_at = to;
            return given[from..to].to_vec();
        }
        if self.isolate {
            return Vec::new();
        }
        let mut heard = self.heard.borrow_mut();
        if self.stdin_at >= heard.len() {
            let mut b = vec![0; n];
            let got = std::io::stdin().read(&mut b).unwrap_or(0);
            heard.extend_from_slice(&b[..got]);
        }
        let from = self.stdin_at;
        self.stdin_at = (from + n).min(heard.len());
        heard[from..self.stdin_at].to_vec()
    }

    /// `n` random bytes: the system's, or (isolated) fixed ones.
    pub fn random(&mut self, n: usize) -> Vec<u8> {
        let mut b = vec![0; n];
        if self.isolate {
            for x in &mut b {
                // splitmix64 of how many came before.
                let mut z = (self.drawn + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                *x = (z >> 32) as u8;
                self.drawn += 1;
            }
        } else {
            // SAFETY: `b` has `n` bytes.
            unsafe { win::ProcessPrng(b.as_mut_ptr(), n) };
        }
        b
    }

    /// The user's folder with this GUID, if there is one: the user's own, or (isolated) one of the four
    /// `std.env` asks for, made where it is asked for.
    pub fn known_folder(&mut self, id: [u8; 16]) -> Option<String> {
        if self.isolate {
            let under = match u32::from_le_bytes([id[0], id[1], id[2], id[3]]) {
                0x5E6C_858F => "",
                0x3EB6_85DB => "\\AppData\\Roaming",
                0xF1B3_2785 => "\\AppData\\Local",
                0x4C5C_32FF => "\\Saved Games",
                _ => return None,
            };
            let home = format!("{ISOLATED_DIR}\\home");
            for dir in ["", "\\AppData", under] {
                let _ = self.make_dir(&format!("{home}{dir}"));
            }
            return Some(format!("{home}{under}"));
        }
        let mut at: *mut u16 = std::ptr::null_mut();
        // SAFETY: `id` is a GUID and `at` a place for the text, which is given back whatever comes.
        unsafe {
            let found = win::SHGetKnownFolderPath(id.as_ptr(), 0, std::ptr::null_mut(), &mut at) == 0 && !at.is_null();
            let text = found.then(|| {
                let len = (0..).take_while(|&i| *at.add(i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(at, len))
            });
            win::CoTaskMemFree(at);
            text
        }
    }

    pub fn temp_dir(&self) -> String {
        if self.isolate {
            format!("{ISOLATED_DIR}\\temp\\")
        } else {
            let t = std::env::temp_dir().display().to_string();
            if t.ends_with('\\') { t } else { t + "\\" }
        }
    }

    // ------------------------------------------------------------------ the clock

    /// Ticks of 100 nanoseconds since the run started.
    pub fn ticks(&self, steps: u64) -> u64 {
        if self.isolate {
            // An instruction is 10 ns of an isolated program's time.
            steps / 10 + self.waited_ms * 10_000
        } else {
            (self.start.elapsed().as_nanos() / 100) as u64 + self.waited_ms * 10_000
        }
    }

    /// The time of day as a Windows FILETIME: 100-nanosecond ticks since 1601.
    pub fn filetime(&self, steps: u64) -> u64 {
        if self.isolate {
            ISOLATED_START + self.ticks(steps)
        } else {
            FILETIME_1970 + (SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() / 100) as u64) + self.waited_ms * 10_000
        }
    }

    /// Milliseconds for `GetTickCount64`, and for the deadlines of waits.
    pub fn millis(&self, steps: u64) -> u64 {
        // As if the machine had been up an hour when the program started.
        3_600_000 + self.ticks(steps) / 10_000
    }

    /// The clock moved on by `ms`, as a sleep or a wait that ran out moves it: an isolated one at once, and
    /// the host's by waiting, though no longer than ten seconds.
    pub fn wait(&mut self, ms: u64) {
        if self.isolate {
            self.waited_ms += ms;
        } else {
            let slept = ms.min(10_000);
            std::thread::sleep(std::time::Duration::from_millis(slept));
            self.waited_ms += ms - slept;
        }
    }

    // ------------------------------------------------------------------ paths

    /// `path` made whole against the current directory, as Windows makes it, and with no `\` after it
    /// but a drive's.
    pub fn resolve(&self, path: &str) -> String {
        if path.is_empty() {
            return String::new();
        }
        let whole = if path.starts_with("\\\\?\\") { path.to_string() } else { self.full(path) };
        let bare = whole.trim_end_matches('\\');
        if bare.ends_with(':') { format!("{bare}\\") } else { bare.to_string() }
    }

    /// `path` made whole against the current directory, as `GetFullPathName` gives it.
    pub fn full(&self, path: &str) -> String {
        self.full_and_room(path).0
    }

    /// `path` whole, and the room Windows asks for to give it: for what it was before `..` took a folder away.
    pub fn full_and_room(&self, path: &str) -> (String, u64) {
        // Windows would take the folder rails is in for the program's, so it is put before what is not whole.
        let units: Vec<u16> = path.encode_utf16().take(3).collect();
        let slash = |i: usize| units.get(i).is_some_and(|&u| u == 0x5C || u == 0x2F);
        let root = if self.cwd.starts_with("\\\\") {
            // `\\server\share`.
            self.cwd.match_indices('\\').nth(3).map_or(self.cwd.as_str(), |(i, _)| &self.cwd[..i])
        } else {
            self.cwd.get(..2).unwrap_or("")
        };
        let joined = if slash(0) && slash(1) || units.get(1) == Some(&0x3A) && (slash(2) || !path.get(..2).is_some_and(|d| d.eq_ignore_ascii_case(root))) {
            path.to_string()
        } else if slash(0) {
            format!("{root}{path}")
        } else if units.get(1) == Some(&0x3A) {
            format!("{}\\{}", self.cwd.trim_end_matches('\\'), &path[2..])
        } else {
            format!("{}\\{path}", self.cwd.trim_end_matches('\\'))
        };
        // `c:` alone is the folder itself.
        let joined = if path.len() == 2 && path.ends_with(':') && joined.len() > 3 { joined.trim_end_matches('\\').to_string() } else { joined };
        let from = wide(&joined);
        // SAFETY: `from` ends with a NUL, and there is no room to write to.
        let room = unsafe { win::GetFullPathNameW(from.as_ptr(), 0, std::ptr::null_mut(), std::ptr::null_mut()) } as u64;
        // The folder itself is not asked for with its dot.
        let room = if path == "." { room - 2 } else { room };
        let mut whole = vec![0u16; 300];
        loop {
            // SAFETY: `from` ends with a NUL, and `whole` has the room said.
            let n = unsafe { win::GetFullPathNameW(from.as_ptr(), whole.len() as u32, whole.as_mut_ptr(), std::ptr::null_mut()) } as usize;
            if n == 0 {
                return (path.to_string(), path.encode_utf16().count() as u64 + 1);
            }
            if n < whole.len() {
                return (String::from_utf16_lossy(&whole[..n]), room);
            }
            whole.resize(n + 1, 0);
        }
    }

    /// `path` for a call to Windows of its own: whole, and otherwise as the program gives it.
    fn real(&self, path: &str) -> Vec<u16> {
        if path.is_empty() || path.starts_with("\\\\?\\") {
            return wide(path);
        }
        // A folder's name that ends with `/` is opened with another error than one that ends with `\`.
        let mut whole = self.full(path);
        if path.ends_with('/') && whole.ends_with('\\') {
            whole.pop();
            whole.push('/');
        }
        wide(&whole)
    }

    /// The folder the program is in stays: Windows keeps it for the program, which only rails knows is there.
    fn not_here(&self, path: &str) -> Result<(), u32> {
        if Self::key(path) == Self::key(&self.cwd) { Err(err::SHARING_VIOLATION) } else { Ok(()) }
    }

    /// Whether `path` can name what is there, or `new` what is to be made: with none of the letters a
    /// name may not have, and not ended as a folder's is where it is a file's.
    fn nameable(&self, path: &str, new: bool) -> Result<(), u32> {
        let whole = self.resolve(path);
        let there = self.memory.get(&Self::key(&whole));
        let ended = path.ends_with(['\\', '/']) && there.map_or(new, |n| n.data.is_some());
        let odd = |&(i, c): &(usize, char)| matches!(c, '<' | '>' | '"' | '|' | '?' | '*' | '\0'..='\x1F') || c == ':' && i != 1;
        let at = whole.char_indices().find(odd).filter(|_| !whole.starts_with("\\\\"));
        // The folders before such a name are looked for first.
        if let Some((at, _)) = at
            && self.memory.get(&Self::key(Self::parent(&whole[..at]))).is_none_or(|n| n.data.is_some())
        {
            return Err(err::PATH_NOT_FOUND);
        }
        if ended || at.is_some() { Err(err::INVALID_NAME) } else { Ok(()) }
    }

    /// Whether `path` is a drive's own folder, which is in no other.
    pub fn is_root(&self, path: &str) -> bool {
        self.resolve(path).ends_with(":\\")
    }

    /// The folder that folder `path` is in, or a drive's own again.
    pub fn above(&self, path: &str) -> String {
        let path = self.resolve(path);
        format!("{}\\", Self::parent(path.trim_end_matches('\\')))
    }

    /// What the file at `path`, a whole path, goes by: `\\?\C:\x`, as `std` writes a long path, is `C:\x`.
    fn key(path: &str) -> String {
        let plain = path.strip_prefix("\\\\?\\").filter(|rest| rest.as_bytes().get(1) == Some(&b':')).unwrap_or(path);
        String::from_utf16_lossy(&capitals(plain.trim_end_matches('\\')))
    }

    /// Why nothing isolated is at `path`: it is not in its folder, or the folder is not there.
    fn missing(&self, path: &str) -> u32 {
        if self.memory.get(&Self::key(Self::parent(path))).is_some_and(|n| n.data.is_none()) { err::FILE_NOT_FOUND } else { err::PATH_NOT_FOUND }
    }

    fn parent(path: &str) -> &str {
        path.rsplit_once('\\').map_or("", |(p, _)| p)
    }

    // ------------------------------------------------------------------ files

    /// What is at `path`, or why it cannot be told.
    pub fn about(&self, path: &str, steps: u64) -> Result<About, u32> {
        if self.isolate {
            let whole = self.resolve(path);
            self.nameable(path, false)?;
            let n = self.memory.get(&Self::key(&whole)).ok_or_else(|| self.missing(&whole))?;
            return Ok(About { marks: marks_of(n.data.is_none()), times: [self.filetime(steps); 3], size: n.size(), tag: 0 });
        }
        let mut a = [0u32; 9];
        // SAFETY: the path ends with a NUL, and `a` has the 36 bytes of a WIN32_FILE_ATTRIBUTE_DATA.
        did(unsafe { win::GetFileAttributesExW(self.real(path).as_ptr(), 0, &mut a) })?;
        let long = |high: usize, low: usize| (a[high] as u64) << 32 | a[low] as u64;
        Ok(About { marks: a[0], times: [long(2, 1), long(4, 3), long(6, 5)], size: long(7, 8), tag: 0 })
    }

    /// Give what is at `path` these attributes; `None` for those an isolated file does not keep.
    pub fn mark(&mut self, path: &str, marks: u32) -> Option<Result<(), u32>> {
        if self.isolate {
            return match self.about(path, 0) {
                Ok(_) if marks & !0xB0 != 0 => None,
                there => Some(there.map(|_| ())),
            };
        }
        // SAFETY: the path ends with a NUL.
        Some(did(unsafe { win::SetFileAttributesW(self.real(path).as_ptr(), marks) }))
    }

    /// The computer's name, or an isolated one's.
    pub fn computer(&self) -> String {
        let (mut name, mut room) = ([0; 256], 256);
        // SAFETY: `name` has `room` units.
        if self.isolate || unsafe { win::GetComputerNameW(name.as_mut_ptr(), &mut room) } == 0 {
            return "RAILS".to_string();
        }
        String::from_utf16_lossy(&name[..room as usize])
    }

    /// Open `path` as `CreateFile` does, with its access, share mode and flags: `disposition` 1 to 5
    /// (create new, create always, open existing, open always, truncate existing). With the file, what
    /// `GetLastError` then says: that it was there, where it need not have been.
    pub fn open(&mut self, name: &str, access: u32, share: u32, disposition: u32, flags: u32) -> Result<(OpenFile, u32), u32> {
        let path = self.resolve(name);
        // One cut off as it is opened is opened with `GENERIC_WRITE`, and by no other word for it.
        if !(1..=5).contains(&disposition) || disposition == 5 && access & 0x4000_0000 == 0 {
            return Err(err::INVALID_PARAMETER);
        }
        if self.isolate {
            let key = Self::key(&path);
            if self.memory.get(&Self::key(Self::parent(&path))).is_none_or(|n| n.data.is_some()) {
                return Err(err::PATH_NOT_FOUND);
            }
            if self.memory.get(&key).is_some_and(|n| n.data.is_none()) {
                return Err(if name.ends_with('\\') { err::PATH_NOT_FOUND } else { err::ACCESS_DENIED });
            }
            self.nameable(name, matches!(disposition, 1 | 2 | 4))?;
            let how = Rc::new(Opened::new(access, share));
            let was = if matches!(disposition, 2 | 4) && self.memory.contains_key(&key) { err::ALREADY_EXISTS } else { 0 };
            let file = match (disposition, self.memory.get(&key)) {
                (1, Some(_)) => return Err(err::FILE_EXISTS),
                (3 | 5, None) => return Err(err::FILE_NOT_FOUND),
                (_, Some(n)) => {
                    let file = n.data.clone().ok_or(err::ACCESS_DENIED)?;
                    // To empty it is to write to it, whatever is asked for besides.
                    let empties = matches!(disposition, 2 | 5);
                    file.may(&Opened { write: how.write || empties, ..*how })?;
                    if empties {
                        file.bytes.borrow_mut().clear();
                    }
                    file
                }
                (_, None) => {
                    let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
                    let file = Contents::holding(Vec::new());
                    self.memory.insert(key, Node { name, data: Some(file.clone()) });
                    file
                }
            };
            file.opened.borrow_mut().push(Rc::downgrade(&how));
            return Ok((OpenFile::Memory { file, pos: Cell::new(0), how }, was));
        }
        // SAFETY: the path ends with a NUL; the handle is this file's alone.
        unsafe {
            let h = win::CreateFileW(self.real(name).as_ptr(), access, share, std::ptr::null(), disposition, flags, 0);
            let said = win::GetLastError();
            if h == -1 { Err(said) } else { Ok((OpenFile::Real(std::fs::File::from_raw_handle(h as _)), said)) }
        }
    }

    pub fn read(&mut self, f: &mut OpenFile, n: usize) -> Result<Vec<u8>, u32> {
        match f {
            OpenFile::Real(file) => {
                let mut buf = vec![0; n];
                let got = file.read(&mut buf).map_err(|e| io_error(&e))?;
                buf.truncate(got);
                Ok(buf)
            }
            OpenFile::Memory { file, pos, how } => {
                if !how.read {
                    return Err(err::ACCESS_DENIED);
                }
                let data = file.bytes.borrow();
                let from = (pos.get() as usize).min(data.len());
                let to = (from + n).min(data.len());
                pos.set(pos.get() + (to - from) as u64);
                Ok(data[from..to].to_vec())
            }
        }
    }

    pub fn write(&mut self, f: &mut OpenFile, bytes: &[u8]) -> Result<(), u32> {
        match f {
            // Windows is asked even of nothing, which a file not opened to write refuses.
            OpenFile::Real(file) if bytes.is_empty() => file.write(bytes).map(|_| ()).map_err(|e| io_error(&e)),
            OpenFile::Real(file) => file.write_all(bytes).map_err(|e| io_error(&e)),
            OpenFile::Memory { file, pos, how } => {
                if !how.write && !how.append {
                    return Err(err::ACCESS_DENIED);
                }
                let mut data = file.bytes.borrow_mut();
                let at = if how.append && !bytes.is_empty() { data.len() } else { pos.get() as usize };
                if at + bytes.len() > ISOLATED_MOST {
                    return Err(err::DISK_FULL);
                }
                if !bytes.is_empty() && data.len() < at + bytes.len() {
                    data.resize(at + bytes.len(), 0);
                }
                if !bytes.is_empty() {
                    data[at..at + bytes.len()].copy_from_slice(bytes);
                }
                pos.set((at + bytes.len()) as u64);
                Ok(())
            }
        }
    }

    /// As `read`, from `at` bytes after the start, as an `OVERLAPPED` asks it of a file opened to be waited for:
    /// the file is then where that ended, at `at` if that is past its end, and where it was if asked for nothing.
    pub fn read_at(&mut self, f: &mut OpenFile, n: usize, at: u64) -> Result<Vec<u8>, u32> {
        let got = if let OpenFile::Real(file) = f {
            let mut buf = vec![0; n];
            let got = file.seek_read(&mut buf, at).map_err(|e| io_error(&e))?;
            buf.truncate(got);
            buf
        } else {
            let was = self.seek(f, 0, 1)?;
            self.seek(f, at as i64, 0).map_err(|_| err::INVALID_PARAMETER)?;
            let got = self.read(f, n);
            if got.is_err() || n == 0 {
                self.seek(f, was as i64, 0)?;
            }
            got?
        };
        if got.is_empty() && n > 0 { Err(err::HANDLE_EOF) } else { Ok(got) }
    }

    /// As `write`, at `at` as `read_at` reads there: `u64::MAX` is the file's end, and the number before it where
    /// the file is.
    pub fn write_at(&mut self, f: &mut OpenFile, bytes: &[u8], at: u64) -> Result<usize, u32> {
        if let OpenFile::Real(file) = f {
            return file.seek_write(bytes, at).map_err(|e| io_error(&e));
        }
        let was = self.seek(f, 0, 1)?;
        match at {
            u64::MAX => self.seek(f, 0, 2)?,
            0xFFFF_FFFF_FFFF_FFFE => was,
            _ => self.seek(f, at as i64, 0).map_err(|_| err::INVALID_PARAMETER)?,
        };
        let done = self.write(f, bytes);
        if done.is_err() || bytes.is_empty() {
            self.seek(f, was as i64, 0)?;
        }
        done.map(|()| bytes.len())
    }

    /// What was written to `f` put on the disk, as `FlushFileBuffers`: only one opened to write.
    pub fn flush(&self, f: &OpenFile) -> Result<(), u32> {
        match f {
            OpenFile::Real(file) => file.sync_all().map_err(|e| io_error(&e)),
            OpenFile::Memory { how, .. } if !how.write && !how.append => Err(err::ACCESS_DENIED),
            OpenFile::Memory { .. } => Ok(()),
        }
    }

    /// End `f` where it reads and writes, as `SetEndOfFile`: cut off there, or zeros added.
    pub fn end_here(&mut self, f: &mut OpenFile) -> Result<(), u32> {
        match f {
            OpenFile::Real(file) => file.stream_position().and_then(|at| file.set_len(at)).map_err(|e| io_error(&e)),
            OpenFile::Memory { file, pos, how } => {
                if !how.write {
                    return Err(err::ACCESS_DENIED);
                }
                if pos.get() as usize > ISOLATED_MOST {
                    return Err(err::DISK_FULL);
                }
                file.bytes.borrow_mut().resize(pos.get() as usize, 0);
                Ok(())
            }
        }
    }

    /// Move where `f` reads and writes, as `SetFilePointerEx`: from the start, here or the end.
    pub fn seek(&mut self, f: &mut OpenFile, dist: i64, method: u32) -> Result<u64, u32> {
        match f {
            OpenFile::Real(file) => {
                let to = match method {
                    0 if dist < 0 => return Err(err::NEGATIVE_SEEK),
                    0 => SeekFrom::Start(dist as u64),
                    1 => SeekFrom::Current(dist),
                    2 => SeekFrom::End(dist),
                    _ => return Err(err::INVALID_PARAMETER),
                };
                file.seek(to).map_err(|e| io_error(&e))
            }
            OpenFile::Memory { file, pos, .. } => {
                let len = file.bytes.borrow().len() as i64;
                let base = match method {
                    0 => 0,
                    1 => pos.get() as i64,
                    2 => len,
                    _ => return Err(err::INVALID_PARAMETER),
                };
                if base + dist < 0 {
                    return Err(err::NEGATIVE_SEEK);
                }
                pos.set((base + dist) as u64);
                Ok(pos.get())
            }
        }
    }

    pub fn size(&self, f: &OpenFile) -> Result<u64, u32> {
        match f {
            OpenFile::Real(file) => file.metadata().map(|m| m.len()).map_err(|e| io_error(&e)),
            OpenFile::Memory { file, .. } => Ok(file.bytes.borrow().len() as u64),
        }
    }

    /// When a file was made, last read and last written, as `GetFileTime` gives them; of an isolated
    /// one, which keeps none, the time it is.
    pub fn times(&self, f: &OpenFile, steps: u64) -> Result<[u64; 3], u32> {
        match f {
            OpenFile::Real(file) => file.metadata().map(|m| [m.creation_time(), m.last_access_time(), m.last_write_time()]).map_err(|e| io_error(&e)),
            OpenFile::Memory { .. } => Ok([self.filetime(steps); 3]),
        }
    }

    /// What `GetFileInformationByHandle` tells of an open file. An isolated one is on disk 0, by one name.
    pub fn info(&self, f: &OpenFile, steps: u64) -> Result<[u32; 13], u32> {
        match f {
            OpenFile::Real(file) => {
                let mut all = [0; 13];
                // SAFETY: the file is open, and `all` has the 52 bytes of a BY_HANDLE_FILE_INFORMATION.
                did(unsafe { win::GetFileInformationByHandle(file.as_raw_handle() as isize, &mut all) }).map(|()| all)
            }
            OpenFile::Memory { file, .. } => {
                let (now, size) = (self.filetime(steps), file.bytes.borrow().len() as u64);
                let (low, high) = (now as u32, (now >> 32) as u32);
                let which = Rc::as_ptr(file) as u64;
                Ok([marks_of(false), low, high, low, high, low, high, 0, (size >> 32) as u32, size as u32, !file.gone.get() as u32, (which >> 32) as u32, which as u32])
            }
        }
    }

    /// An open file's attributes and the tag that says what kind of link it is, 0 for none.
    pub fn tag(&self, f: &OpenFile) -> Result<[u32; 2], u32> {
        let OpenFile::Real(file) = f else { return Ok([marks_of(false), 0]) };
        let mut both = [0u32; 2];
        // SAFETY: the file is open, and `both` has the 8 bytes of a FILE_ATTRIBUTE_TAG_INFO.
        did(unsafe { win::GetFileInformationByHandleEx(file.as_raw_handle() as isize, 9, both.as_mut_ptr().cast(), 8) }).map(|()| both)
    }

    /// Where an open link leads, as `FSCTL_GET_REPARSE_POINT` gives it in at most `room` bytes.
    pub fn leads(&self, f: &OpenFile, room: usize) -> Result<Vec<u8>, u32> {
        let OpenFile::Real(file) = f else { return Err(err::NOT_A_REPARSE_POINT) };
        let (mut data, mut got) = (vec![0; room], 0);
        // SAFETY: the file is open, and `data` has `room` bytes.
        did(unsafe { win::DeviceIoControl(file.as_raw_handle() as isize, LEADS, std::ptr::null(), 0, data.as_mut_ptr(), room as u32, &mut got, std::ptr::null_mut()) })?;
        data.truncate(got as usize);
        Ok(data)
    }

    /// A link at `at` that leads to `to`. The isolated file system has none, and says what Windows does to
    /// a user who may not make one.
    pub fn link(&mut self, at: &str, to: &str, flags: u32) -> Result<(), u32> {
        if self.isolate {
            return Err(err::PRIVILEGE_NOT_HELD);
        }
        // SAFETY: both end with a NUL.
        did(unsafe { win::CreateSymbolicLinkW(self.real(at).as_ptr(), wide(to).as_ptr(), flags) } as i32)
    }

    /// Take isolated file `key` away: a program that has it open keeps what is in it.
    fn forget(&mut self, key: &str) {
        if let Some(Node { data: Some(file), .. }) = self.memory.remove(key) {
            file.gone.set(true);
        }
    }

    pub fn delete(&mut self, name: &str) -> Result<(), u32> {
        let path = self.resolve(name);
        if self.isolate {
            self.nameable(name, false)?;
            let key = Self::key(&path);
            self.memory.get(&key).ok_or_else(|| self.missing(&path))?.data.as_ref().ok_or(err::ACCESS_DENIED)?.may(&TAKING_AWAY)?;
            self.forget(&key);
            return Ok(());
        }
        // SAFETY: the path ends with a NUL.
        did(unsafe { win::DeleteFileW(self.real(name).as_ptr()) })
    }

    pub fn make_dir(&mut self, name: &str) -> Result<(), u32> {
        let path = self.resolve(name);
        if self.isolate {
            let key = Self::key(&path);
            if self.memory.contains_key(&key) {
                return Err(err::ALREADY_EXISTS);
            }
            self.nameable(name, false)?;
            if self.memory.get(&Self::key(Self::parent(&path))).is_none_or(|n| n.data.is_some()) {
                return Err(err::PATH_NOT_FOUND);
            }
            let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
            self.memory.insert(key, Node { name, data: None });
            return Ok(());
        }
        // SAFETY: the path ends with a NUL.
        did(unsafe { win::CreateDirectoryW(self.real(name).as_ptr(), std::ptr::null()) })
    }

    pub fn remove_dir(&mut self, name: &str) -> Result<(), u32> {
        let path = self.resolve(name);
        if self.isolate {
            let key = Self::key(&path);
            if let Err(e) = self.nameable(name, false)
                && !self.memory.contains_key(&key)
            {
                return Err(e);
            }
            match self.memory.get(&key) {
                Some(n) if n.data.is_none() => {}
                Some(_) => return Err(err::NOT_A_FOLDER),
                None => return Err(self.missing(&path)),
            }
            let inside = format!("{key}\\");
            self.not_here(&path)?;
            if self.memory.keys().any(|k| k.starts_with(&inside)) {
                return Err(err::DIR_NOT_EMPTY);
            }
            self.memory.remove(&key);
            return Ok(());
        }
        self.not_here(&path)?;
        // SAFETY: the path ends with a NUL.
        did(unsafe { win::RemoveDirectoryW(self.real(name).as_ptr()) })
    }

    /// What is in folder `dir`: each name, and what is there.
    pub fn list(&self, dir: &str, steps: u64) -> Result<Vec<(String, About)>, u32> {
        let dir = self.resolve(dir);
        if self.isolate {
            let there = self.memory.get(&Self::key(&dir)).ok_or(err::PATH_NOT_FOUND)?;
            if there.data.is_some() {
                return Err(err::NOT_A_FOLDER);
            }
            let inside = format!("{}\\", Self::key(&dir));
            let mut out: Vec<(String, About)> = self
                .memory
                .iter()
                .filter(|(k, _)| k.starts_with(&inside) && !k[inside.len()..].contains('\\'))
                .map(|(_, n)| (n.name.clone(), About { marks: marks_of(n.data.is_none()), times: [self.filetime(steps); 3], size: n.size(), tag: 0 }))
                .collect();
            // As NTFS keeps them.
            out.sort_by_key(|(name, _)| capitals(name));
            return Ok(out);
        }
        let mut out = Vec::new();
        for e in std::fs::read_dir(&dir).map_err(|e| io_error(&e))?.flatten() {
            let Ok(m) = e.metadata() else { continue };
            // The link itself, opened to be asked and no more.
            let link = (m.file_attributes() & 0x400 != 0).then(|| std::fs::OpenOptions::new().access_mode(0).custom_flags(0x0220_0000).open(e.path()));
            let tag = link.and_then(|f| self.tag(&OpenFile::Real(f.ok()?)).ok()).map_or(0, |both| both[1]);
            let about = About { marks: m.file_attributes(), tag, times: [m.creation_time(), m.last_access_time(), m.last_write_time()], size: m.file_size() };
            out.push((e.file_name().to_string_lossy().into_owned(), about));
        }
        Ok(out)
    }

    /// Give `old` the name `new`, as `MoveFileEx` does with `how` (1: in place of a file there).
    pub fn rename(&mut self, old: &str, new: &str, how: u32) -> Result<(), u32> {
        let replace = how & 1 != 0;
        let (from, to) = (self.resolve(old), self.resolve(new));
        if self.isolate {
            let (fk, tk) = (Self::key(&from), Self::key(&to));
            let inside = format!("{fk}\\");
            self.nameable(old, false)?;
            let there = self.memory.get(&fk).ok_or_else(|| self.missing(&from))?;
            if there.data.is_none() && Self::key(&self.cwd).starts_with(&inside) {
                return Err(err::ACCESS_DENIED);
            }
            // The old name is opened before the new one is looked at.
            self.not_here(&from)?;
            if let Some(file) = &there.data {
                file.may(&TAKING_AWAY)?;
            }
            let above = Self::key(Self::parent(&to));
            let into = self.memory.get(&above).ok_or(err::PATH_NOT_FOUND)?;
            // None goes into itself.
            if above == fk || tk.starts_with(&inside) {
                return Err(if above == fk { err::SHARING_VIOLATION } else { err::ACCESS_DENIED });
            }
            if into.data.is_some() && new.ends_with(['\\', '/']) {
                return Err(err::INVALID_NAME);
            }
            into.data.as_ref().map_or(Ok(()), |file| file.may(&MOVING_INTO))?;
            // A folder with a file open in it stays where it is.
            let open = |(k, n): (&String, &Node)| k.starts_with(&inside) && n.data.as_ref().is_some_and(|f| f.is_open());
            if there.data.is_none() && self.memory.iter().any(open) {
                return Err(err::ACCESS_DENIED);
            }
            if into.data.is_some() {
                return Err(err::INVALID_PARAMETER);
            }
            self.nameable(new, false).or_else(|e| if self.memory.contains_key(&tk) { Ok(()) } else { Err(e) })?;
            if fk != tk && let Some(there) = self.memory.get(&tk) {
                match &there.data {
                    Some(file) if replace && !file.is_open() => file.gone.set(true),
                    _ if replace => return Err(err::ACCESS_DENIED),
                    _ => return Err(err::ALREADY_EXISTS),
                }
            }
            let mut node = self.memory.remove(&fk).unwrap();
            node.name = to.rsplit('\\').next().unwrap_or(&to).to_string();
            // What is in a folder goes with it.
            let within: Vec<String> = self.memory.keys().filter(|k| k.starts_with(&inside)).cloned().collect();
            for k in within {
                let there = self.memory.remove(&k).unwrap();
                self.memory.insert(format!("{tk}\\{}", &k[inside.len()..]), there);
            }
            self.memory.insert(tk, node);
            return Ok(());
        }
        self.not_here(&from)?;
        // SAFETY: both paths end with a NUL.
        did(unsafe { win::MoveFileExW(self.real(old).as_ptr(), self.real(new).as_ptr(), how) })
    }

    /// A file `CopyFile` opens: with nobody to write to it, and where somebody has it open to write, with them.
    fn open_to_copy(&mut self, name: &str, access: u32, share: u32, disposition: u32) -> Result<OpenFile, u32> {
        let opened = match self.open(name, access, share, disposition, 0) {
            Err(err::SHARING_VIOLATION) => self.open(name, access, share | SHARE_READ | SHARE_WRITE, disposition, 0),
            opened => opened,
        };
        opened.map(|(file, _)| file)
    }

    pub fn copy(&mut self, old: &str, new: &str, fail_if_exists: bool) -> Result<(), u32> {
        if self.isolate {
            let mut source = self.open_to_copy(old, 0x8000_0000, SHARE_READ | SHARE_DELETE, 3)?;
            let len = self.size(&source)? as usize;
            let mut made = self.open_to_copy(new, 0x4000_0000, 0, if fail_if_exists { 1 } else { 2 })?;
            let mut bytes = self.read(&mut source, len)?;
            // One copied onto itself was emptied just now, and comes out as so many zeros.
            bytes.resize(len, 0);
            return self.write(&mut made, &bytes);
        }
        // SAFETY: both paths end with a NUL.
        did(unsafe { win::CopyFileW(self.real(old).as_ptr(), self.real(new).as_ptr(), fail_if_exists as i32) })
    }

    /// Set the current directory, which must be a folder.
    pub fn set_cwd(&mut self, path: &str) -> Result<(), u32> {
        if !self.about(path, 0)?.dir() {
            return Err(err::NOT_A_FOLDER);
        }
        self.cwd = self.resolve(path);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_isolated_host_starts_empty_and_keeps_what_the_program_makes() {
        let mut h = Host::new(true, "p.exe", &["a b".to_string(), "c".to_string()]);
        assert_eq!(h.command_line, "C:\\rails\\p.exe \"a b\" c");
        assert!(h.var("PATH").is_none());
        assert_eq!(h.resolve("x\\..\\y.txt"), "C:\\rails\\y.txt");
        assert_eq!(h.resolve("sub\\"), "C:\\rails\\sub");
        assert_eq!(h.resolve("/top"), "C:\\top");
        assert_eq!(h.resolve("d:/"), "d:\\");
        assert_eq!(h.resolve("\\\\host\\share\\x\\..\\y"), "\\\\host\\share\\y");
        assert_eq!(h.resolve("\\\\?\\C:\\x"), "\\\\?\\C:\\x");
        assert_eq!(h.about("\\", 0).map(|a| (a.dir(), a.size)), Ok((true, 0)));
        assert_eq!(h.about("y.txt", 0).map(|a| (a.dir(), a.size)), Err(err::FILE_NOT_FOUND));
        const RW: u32 = 0xC000_0000;
        let mut f = h.open("y.txt", RW, 7, 2, 0).ok().unwrap().0;
        h.write(&mut f, b"hello").unwrap();
        // One file by both its whole names (BUG 638).
        assert_eq!(h.about("\\\\?\\C:\\rails\\y.txt", 0).map(|a| (a.dir(), a.size)), Ok((false, 5)));
        assert_eq!(h.seek(&mut f, 1, 0), Ok(1));
        assert_eq!(h.read(&mut f, 3), Ok(b"ell".to_vec()));
        assert_eq!(h.about("Y.TXT", 0).map(|a| (a.dir(), a.size)), Ok((false, 5)));
        h.make_dir("sub").unwrap();
        assert_eq!(h.list(".", 0).unwrap().iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec!["sub", "temp", "y.txt"]);
        // The program is in it.
        assert_eq!(h.remove_dir("."), Err(err::SHARING_VIOLATION));
        h.rename("y.txt", "sub\\z.txt", 0).unwrap();
        assert_eq!(h.remove_dir("sub"), Err(err::DIR_NOT_EMPTY));
        // Open still, whatever its name.
        assert_eq!(h.seek(&mut f, -1, 0), Err(err::NEGATIVE_SEEK));
        assert_eq!(h.read(&mut f, 9), Ok(b"o".to_vec()));
        // BUG 616: written far past its end, it was made as long as that, and rails ended.
        h.seek(&mut f, 1 << 62, 0).unwrap();
        assert_eq!((h.write(&mut f, b"x"), h.end_here(&mut f)), (Err(err::DISK_FULL), Err(err::DISK_FULL)));
        h.seek(&mut f, 4, 0).unwrap();
        h.end_here(&mut f).unwrap();
        let mut end = h.open("sub\\z.txt", 0x4, 7, 4, 0).ok().unwrap().0;
        h.write(&mut end, b"!").unwrap();
        assert_eq!(h.read(&mut f, 9), Ok(b"!".to_vec()));
        assert_eq!(h.read(&mut end, 1), Err(err::ACCESS_DENIED));
        // Each handle must let the others do what they do.
        assert_eq!(h.open("sub\\z.txt", 0x8000_0000, 1, 3, 0).err(), Some(err::SHARING_VIOLATION));
        drop((f, end));
        let alone = h.open("sub\\z.txt", 0x8000_0000, 1, 3, 0).ok().unwrap().0;
        assert_eq!(h.open("sub\\z.txt", RW, 7, 3, 0).err(), Some(err::SHARING_VIOLATION));
        assert_eq!(h.delete("sub\\z.txt"), Err(err::SHARING_VIOLATION));
        drop(alone);
        assert_eq!(h.open("y.txt", 0x8000_0000, 1, 3, 0).err(), Some(err::FILE_NOT_FOUND));
        // What is in a folder goes with it, unless it is open.
        assert_eq!(h.rename("sub", "nowhere\\sub", 0), Err(err::PATH_NOT_FOUND));
        assert_eq!(h.rename("sub", "sub\\sub", 0), Err(err::SHARING_VIOLATION));
        let inside = h.open("sub\\z.txt", 0x8000_0000, 7, 3, 0).ok().unwrap().0;
        assert_eq!(h.rename("sub", "other", 0), Err(err::ACCESS_DENIED));
        drop(inside);
        h.rename("sub", "other", 0).unwrap();
        assert_eq!(h.about("sub\\z.txt", 0).map(|a| (a.dir(), a.size)), Err(err::PATH_NOT_FOUND));
        assert_eq!(h.set_cwd("other\\z.txt"), Err(err::NOT_A_FOLDER));
        h.set_cwd("other").unwrap();
        assert_eq!(h.about("z.txt", 0).map(|a| (a.dir(), a.size)), Ok((false, 5)));
        assert_eq!(h.open("missing\\q.txt", RW, 0, 2, 0).err(), Some(err::PATH_NOT_FOUND));
        // The clock moves with the program and its waits only.
        assert_eq!(h.ticks(1000), 100);
        h.wait(5);
        assert_eq!(h.millis(0), 3_600_005);
        assert_eq!(h.filetime(0), ISOLATED_START + 50_000);
    }

    // BUG 935: each as Windows answers it, found by random calls made of both.
    #[test]
    fn isolated_files_are_shared_moved_and_read_as_windows_has_it() {
        const READ: u32 = 0x8000_0000;
        const WRITE: u32 = 0x4000_0000;
        let mut h = Host::new(true, "p.exe", &[]);
        // One that only asks has no say in sharing, but nothing is put in its place.
        let asks = h.open("a", 0, 0, 2, 0).ok().unwrap().0;
        let mut f = h.open("a", READ | WRITE, 7, 3, 0).ok().unwrap().0;
        h.write(&mut f, b"123456789").unwrap();
        drop(f);
        drop(h.open("b", WRITE, 0, 2, 0));
        assert_eq!(h.rename("b", "a", 1), Err(err::ACCESS_DENIED));
        // Taken away while it is open, it has no name left.
        assert_eq!(h.info(&asks, 0).unwrap()[10], 1);
        h.delete("a").unwrap();
        assert_eq!(h.info(&asks, 0).unwrap()[10], 0);
        // To empty a file is to write to it; to run it is to read it.
        let held = h.open("b", WRITE, 1, 3, 0).ok().unwrap().0;
        assert_eq!(h.open("b", 0, 7, 2, 0).err(), Some(err::SHARING_VIOLATION));
        assert_eq!(h.open("b", 0x2000_0000, 1, 3, 0).err(), Some(err::SHARING_VIOLATION));
        drop(held);
        // A read past the end leaves the file there, one of nothing where it was.
        let mut f = h.open("b", READ | WRITE, 7, 3, 0).ok().unwrap().0;
        assert_eq!(h.read_at(&mut f, 3, 100), Err(err::HANDLE_EOF));
        assert_eq!(h.seek(&mut f, 0, 1), Ok(100));
        assert_eq!((h.read_at(&mut f, 0, 5), h.write_at(&mut f, b"", 7)), (Ok(Vec::new()), Ok(0)));
        assert_eq!(h.seek(&mut f, 0, 1), Ok(100));
        // Folders before the letters no name has; the old name before the new one; and a file is no folder.
        assert_eq!((h.delete("x\\y*"), h.delete("y*")), (Err(err::PATH_NOT_FOUND), Err(err::INVALID_NAME)));
        assert_eq!(h.rename(".", "b?", 0), Err(err::SHARING_VIOLATION));
        h.make_dir("d").unwrap();
        drop(f);
        assert_eq!((h.rename("d", "b\\d", 0), h.rename("d", "b\\d\\", 0)), (Err(err::INVALID_PARAMETER), Err(err::INVALID_NAME)));
    }
}
