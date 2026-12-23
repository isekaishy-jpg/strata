//! The world a program sees under rails (REFERENCE.md §12): its environment, its current directory, its
//! files and its clock. They are the host's, the real machine's, unless `--isolate` gives it an
//! empty one, as Miri's default does: no variables, a directory of its own in a file system held
//! in memory that starts empty, and a clock that starts at a fixed time and moves only as the
//! program runs and sleeps, so each run sees the same.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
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
    pub const FILE_EXISTS: u32 = 80;
    pub const INVALID_PARAMETER: u32 = 87;
    pub const INSUFFICIENT_BUFFER: u32 = 122;
    pub const NEGATIVE_SEEK: u32 = 131;
    pub const DIR_NOT_EMPTY: u32 = 145;
    pub const ALREADY_EXISTS: u32 = 183;
    pub const ENVVAR_NOT_FOUND: u32 = 203;
    pub const TIMEOUT: u32 = 1460;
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
}

/// What a handle may do with its file, and what it lets others do meanwhile.
#[derive(Clone, Copy)]
pub struct Opened {
    read: bool,
    write: bool,
    /// Every write goes to the end (`FILE_APPEND_DATA` without `FILE_WRITE_DATA`).
    append: bool,
    delete: bool,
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
            share,
        }
    }

    /// Whether what `other` does is what this one lets others do.
    fn lets(&self, other: &Opened) -> bool {
        !(other.read && self.share & SHARE_READ == 0 || (other.write || other.append) && self.share & SHARE_WRITE == 0 || other.delete && self.share & SHARE_DELETE == 0)
    }
}

impl Contents {
    fn holding(bytes: Vec<u8>) -> Rc<Contents> {
        Rc::new(Contents { bytes: RefCell::new(bytes), opened: RefCell::default() })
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
    vars: Vec<(String, String)>,
    pub cwd: String,
    pub command_line: String,
    pub exe_path: String,
    /// The isolated file system, by lower-case path.
    memory: HashMap<String, Node>,
    start: Instant,
    /// Milliseconds the isolated clock has been moved by sleeping and waiting.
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

/// Taking a file's name away, or giving it another: what has it open must share that.
const TAKING_AWAY: Opened = Opened { read: false, write: false, append: false, delete: true, share: SHARE_READ | SHARE_WRITE | SHARE_DELETE };
/// Putting another file in its place: nothing may have it open.
const REPLACING: Opened = Opened { share: 0, ..TAKING_AWAY };

impl Host {
    /// The world for a program: the host's, or with `isolate` an empty one. `program` is the
    /// path its executable would have, and `args` what follows it on its command line.
    pub fn new(isolate: bool, program: &str, args: &[String]) -> Host {
        let (vars, cwd, exe_path) = if isolate {
            (Vec::new(), ISOLATED_DIR.to_string(), format!("{ISOLATED_DIR}\\{}", program.rsplit(['\\', '/']).next().unwrap_or(program)))
        } else {
            let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_else(|_| "C:\\".into());
            let exe = std::path::absolute(program).map(|p| p.display().to_string()).unwrap_or_else(|_| program.to_string());
            (std::env::vars().collect(), cwd, exe)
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
                host.memory.insert(dir.to_ascii_lowercase(), Node { name: dir.rsplit('\\').next().unwrap_or(dir).to_string(), data: None });
            }
        }
        host
    }

    // ------------------------------------------------------------------ environment

    pub fn var(&self, name: &str) -> Option<&str> {
        self.vars.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn set_var(&mut self, name: &str, value: Option<&str>) {
        self.vars.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        if let Some(v) = value {
            self.vars.push((name.to_string(), v.to_string()));
        }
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
            (self.start.elapsed().as_nanos() / 100) as u64
        }
    }

    /// The time of day as a Windows FILETIME: 100-nanosecond ticks since 1601.
    pub fn filetime(&self, steps: u64) -> u64 {
        if self.isolate {
            ISOLATED_START + self.ticks(steps)
        } else {
            FILETIME_1970 + (SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() / 100) as u64)
        }
    }

    /// Milliseconds for `GetTickCount64`, and for the deadlines of waits.
    pub fn millis(&self, steps: u64) -> u64 {
        // As if the machine had been up an hour when the program started.
        3_600_000 + self.ticks(steps) / 10_000
    }

    /// The clock moved on by `ms`, as a sleep or a wait that ran out moves an isolated one.
    pub fn wait(&mut self, ms: u64) {
        if self.isolate {
            self.waited_ms += ms;
        } else {
            std::thread::sleep(std::time::Duration::from_millis(ms.min(10_000)));
        }
    }

    // ------------------------------------------------------------------ paths

    /// `path` made whole against the current directory, as Windows makes it, and with no `\` after it
    /// but a drive's.
    pub fn resolve(&self, path: &str) -> String {
        if path.is_empty() {
            return String::new();
        }
        let whole = std::path::absolute(std::path::Path::new(&self.cwd).join(path)).map_or_else(|_| path.to_string(), |p| p.display().to_string());
        let bare = whole.trim_end_matches('\\');
        if bare.ends_with(':') { format!("{bare}\\") } else { bare.to_string() }
    }

    /// Whether `path` is a drive's own folder, which is in no other.
    pub fn is_root(&self, path: &str) -> bool {
        self.resolve(path).ends_with(":\\")
    }

    fn key(path: &str) -> String {
        path.trim_end_matches('\\').to_ascii_lowercase()
    }

    /// Why nothing isolated is at `path`: it is not in its folder, or the folder is not there.
    fn missing(&self, path: &str) -> u32 {
        if self.memory.contains_key(&Self::key(Self::parent(path))) { err::FILE_NOT_FOUND } else { err::PATH_NOT_FOUND }
    }

    fn parent(path: &str) -> &str {
        path.rsplit_once('\\').map_or("", |(p, _)| p)
    }

    // ------------------------------------------------------------------ files

    /// Whether `path` names a folder, and a file's size: or why it cannot be read.
    pub fn attributes(&self, path: &str) -> Result<(bool, u64), u32> {
        let path = self.resolve(path);
        if self.isolate {
            return match self.memory.get(&Self::key(&path)) {
                Some(n) => Ok((n.data.is_none(), n.size())),
                None => Err(self.missing(&path)),
            };
        }
        std::fs::metadata(&path).map(|m| (m.is_dir(), m.len())).map_err(|e| io_error(&e))
    }

    /// Open `path` as `CreateFile` does, with its access and share mode: `disposition` 1 to 5
    /// (create new, create always, open existing, open always, truncate existing).
    pub fn open(&mut self, path: &str, access: u32, share: u32, disposition: u32) -> Result<OpenFile, u32> {
        let path = self.resolve(path);
        if !(1..=5).contains(&disposition) {
            return Err(err::INVALID_PARAMETER);
        }
        if self.isolate {
            let key = Self::key(&path);
            if self.memory.get(&Self::key(Self::parent(&path))).is_none_or(|n| n.data.is_some()) {
                return Err(err::PATH_NOT_FOUND);
            }
            let how = Rc::new(Opened::new(access, share));
            let file = match (disposition, self.memory.get(&key)) {
                (1, Some(_)) => return Err(err::FILE_EXISTS),
                (3 | 5, None) => return Err(err::FILE_NOT_FOUND),
                (_, Some(n)) => {
                    let file = n.data.clone().ok_or(err::ACCESS_DENIED)?;
                    file.may(&how)?;
                    if matches!(disposition, 2 | 5) {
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
            return Ok(OpenFile::Memory { file, pos: Cell::new(0), how });
        }
        let mut o = std::fs::OpenOptions::new();
        // `write` for std, which will not make a file without it; what Windows is asked for is
        // `access`.
        o.write(true).access_mode(access).share_mode(share);
        match disposition {
            1 => o.create_new(true),
            2 => o.create(true).truncate(true),
            4 => o.create(true),
            5 => o.truncate(true),
            _ => &mut o,
        };
        o.open(&path).map(OpenFile::Real).map_err(|e| io_error(&e))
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
            OpenFile::Real(file) => file.write_all(bytes).map_err(|e| io_error(&e)),
            OpenFile::Memory { file, pos, how } => {
                if !how.write && !how.append {
                    return Err(err::ACCESS_DENIED);
                }
                let mut data = file.bytes.borrow_mut();
                let at = if how.append { data.len() } else { pos.get() as usize };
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

    /// End `f` where it reads and writes, as `SetEndOfFile`: cut off there, or zeros added.
    pub fn end_here(&mut self, f: &mut OpenFile) -> Result<(), u32> {
        match f {
            OpenFile::Real(file) => file.stream_position().and_then(|at| file.set_len(at)).map_err(|e| io_error(&e)),
            OpenFile::Memory { file, pos, how } => {
                if !how.write {
                    return Err(err::ACCESS_DENIED);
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

    pub fn delete(&mut self, path: &str) -> Result<(), u32> {
        let path = self.resolve(path);
        if self.isolate {
            let key = Self::key(&path);
            self.memory.get(&key).ok_or_else(|| self.missing(&path))?.data.as_ref().ok_or(err::ACCESS_DENIED)?.may(&TAKING_AWAY)?;
            self.memory.remove(&key);
            return Ok(());
        }
        std::fs::remove_file(&path).map_err(|e| io_error(&e))
    }

    pub fn make_dir(&mut self, path: &str) -> Result<(), u32> {
        let path = self.resolve(path);
        if self.isolate {
            let key = Self::key(&path);
            if self.memory.contains_key(&key) {
                return Err(err::ALREADY_EXISTS);
            }
            if self.memory.get(&Self::key(Self::parent(&path))).is_none_or(|n| n.data.is_some()) {
                return Err(err::PATH_NOT_FOUND);
            }
            let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
            self.memory.insert(key, Node { name, data: None });
            return Ok(());
        }
        std::fs::create_dir(&path).map_err(|e| match io_error(&e) {
            err::FILE_EXISTS => err::ALREADY_EXISTS,
            n => n,
        })
    }

    pub fn remove_dir(&mut self, path: &str) -> Result<(), u32> {
        let path = self.resolve(path);
        if self.isolate {
            let key = Self::key(&path);
            match self.memory.get(&key) {
                Some(n) if n.data.is_none() => {}
                Some(_) => return Err(err::ACCESS_DENIED),
                None => return Err(self.missing(&path)),
            }
            let inside = format!("{key}\\");
            if self.memory.keys().any(|k| k.starts_with(&inside)) {
                return Err(err::DIR_NOT_EMPTY);
            }
            self.memory.remove(&key);
            return Ok(());
        }
        std::fs::remove_dir(&path).map_err(|e| io_error(&e))
    }

    /// What is in folder `dir`: each name, whether it is a folder, and a file's size.
    pub fn list(&self, dir: &str) -> Result<Vec<(String, bool, u64)>, u32> {
        let dir = self.resolve(dir);
        if self.isolate {
            if self.memory.get(&Self::key(&dir)).is_none_or(|n| n.data.is_some()) {
                return Err(err::PATH_NOT_FOUND);
            }
            let inside = format!("{}\\", Self::key(&dir));
            let mut out: Vec<(String, bool, u64)> = self
                .memory
                .iter()
                .filter(|(k, _)| k.starts_with(&inside) && !k[inside.len()..].contains('\\'))
                .map(|(_, n)| (n.name.clone(), n.data.is_none(), n.size()))
                .collect();
            out.sort();
            return Ok(out);
        }
        let mut out = Vec::new();
        for e in std::fs::read_dir(&dir).map_err(|e| io_error(&e))?.flatten() {
            let m = e.metadata().ok();
            out.push((e.file_name().to_string_lossy().into_owned(), m.as_ref().is_some_and(|m| m.is_dir()), m.map_or(0, |m| m.len())));
        }
        out.sort();
        Ok(out)
    }

    pub fn rename(&mut self, from: &str, to: &str, replace: bool) -> Result<(), u32> {
        let (from, to) = (self.resolve(from), self.resolve(to));
        if self.isolate {
            let (fk, tk) = (Self::key(&from), Self::key(&to));
            let inside = format!("{fk}\\");
            match &self.memory.get(&fk).ok_or_else(|| self.missing(&from))?.data {
                Some(file) => file.may(&TAKING_AWAY)?,
                // A folder with a file open in it stays where it is, and none goes into itself.
                None if tk.starts_with(&inside) => return Err(err::SHARING_VIOLATION),
                None => {
                    let open = |(k, n): (&String, &Node)| k.starts_with(&inside) && n.data.as_ref().is_some_and(|f| f.may(&REPLACING).is_err());
                    if self.memory.iter().any(open) {
                        return Err(err::ACCESS_DENIED);
                    }
                }
            }
            if self.memory.get(&Self::key(Self::parent(&to))).is_none_or(|n| n.data.is_some()) {
                return Err(err::PATH_NOT_FOUND);
            }
            if fk != tk && let Some(there) = self.memory.get(&tk) {
                match &there.data {
                    Some(file) if replace => file.may(&REPLACING).map_err(|_| err::ACCESS_DENIED)?,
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
        if !replace && std::path::Path::new(&to).exists() {
            return Err(err::ALREADY_EXISTS);
        }
        std::fs::rename(&from, &to).map_err(|e| io_error(&e))
    }

    pub fn copy(&mut self, from: &str, to: &str, fail_if_exists: bool) -> Result<(), u32> {
        let (from, to) = (self.resolve(from), self.resolve(to));
        if self.isolate {
            let mut source = self.open(&from, 0x8000_0000, SHARE_READ | SHARE_WRITE | SHARE_DELETE, 3)?;
            let len = self.size(&source)? as usize;
            let bytes = self.read(&mut source, len)?;
            let mut made = self.open(&to, 0x4000_0000, 0, if fail_if_exists { 1 } else { 2 })?;
            return self.write(&mut made, &bytes);
        }
        if fail_if_exists && std::path::Path::new(&to).exists() {
            return Err(err::FILE_EXISTS);
        }
        std::fs::copy(&from, &to).map(|_| ()).map_err(|e| io_error(&e))
    }

    /// Set the current directory, which must be a folder.
    pub fn set_cwd(&mut self, path: &str) -> Result<(), u32> {
        match self.attributes(path)? {
            (true, _) => {
                self.cwd = self.resolve(path);
                Ok(())
            }
            (false, _) => Err(err::PATH_NOT_FOUND),
        }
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
        assert_eq!(h.attributes("\\"), Ok((true, 0)));
        assert_eq!(h.attributes("y.txt"), Err(err::FILE_NOT_FOUND));
        const RW: u32 = 0xC000_0000;
        let mut f = h.open("y.txt", RW, 7, 2).ok().unwrap();
        h.write(&mut f, b"hello").unwrap();
        assert_eq!(h.seek(&mut f, 1, 0), Ok(1));
        assert_eq!(h.read(&mut f, 3), Ok(b"ell".to_vec()));
        assert_eq!(h.attributes("Y.TXT"), Ok((false, 5)));
        h.make_dir("sub").unwrap();
        assert_eq!(h.list(".").unwrap().iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec!["sub", "temp", "y.txt"]);
        assert_eq!(h.remove_dir("."), Err(err::DIR_NOT_EMPTY));
        h.rename("y.txt", "sub\\z.txt", false).unwrap();
        // Open still, whatever its name.
        assert_eq!(h.seek(&mut f, -1, 0), Err(err::NEGATIVE_SEEK));
        assert_eq!(h.read(&mut f, 9), Ok(b"o".to_vec()));
        h.seek(&mut f, 4, 0).unwrap();
        h.end_here(&mut f).unwrap();
        let mut end = h.open("sub\\z.txt", 0x4, 7, 4).ok().unwrap();
        h.write(&mut end, b"!").unwrap();
        assert_eq!(h.read(&mut f, 9), Ok(b"!".to_vec()));
        assert_eq!(h.read(&mut end, 1), Err(err::ACCESS_DENIED));
        // Each handle must let the others do what they do.
        assert_eq!(h.open("sub\\z.txt", 0x8000_0000, 1, 3).err(), Some(err::SHARING_VIOLATION));
        drop((f, end));
        let alone = h.open("sub\\z.txt", 0x8000_0000, 1, 3).ok().unwrap();
        assert_eq!(h.open("sub\\z.txt", RW, 7, 3).err(), Some(err::SHARING_VIOLATION));
        assert_eq!(h.delete("sub\\z.txt"), Err(err::SHARING_VIOLATION));
        drop(alone);
        assert_eq!(h.open("y.txt", 0x8000_0000, 1, 3).err(), Some(err::FILE_NOT_FOUND));
        // What is in a folder goes with it, unless it is open.
        assert_eq!(h.rename("sub", "nowhere\\sub", false), Err(err::PATH_NOT_FOUND));
        assert_eq!(h.rename("sub", "sub\\sub", false), Err(err::SHARING_VIOLATION));
        let inside = h.open("sub\\z.txt", 0x8000_0000, 7, 3).ok().unwrap();
        assert_eq!(h.rename("sub", "other", false), Err(err::ACCESS_DENIED));
        drop(inside);
        h.rename("sub", "other", false).unwrap();
        assert_eq!(h.attributes("sub\\z.txt"), Err(err::PATH_NOT_FOUND));
        h.set_cwd("other").unwrap();
        assert_eq!(h.attributes("z.txt"), Ok((false, 5)));
        assert_eq!(h.open("missing\\q.txt", RW, 0, 2).err(), Some(err::PATH_NOT_FOUND));
        // The clock moves with the program and its waits only.
        assert_eq!(h.ticks(1000), 100);
        h.wait(5);
        assert_eq!(h.millis(0), 3_600_005);
        assert_eq!(h.filetime(0), ISOLATED_START + 50_000);
    }
}
