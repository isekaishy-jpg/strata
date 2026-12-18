//! The world a program sees under rails (REFERENCE.md §12): its environment, its current directory, its
//! files and its clock. They are the host's, the real machine's, unless `--isolate` gives it an
//! empty one, as Miri's default does: no variables, a directory of its own in a file system held
//! in memory that starts empty, and a clock that starts at a fixed time and moves only as the
//! program runs and sleeps, so each run sees the same.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// The Windows error codes the shims give (`GetLastError`).
pub mod err {
    pub const FILE_NOT_FOUND: u32 = 2;
    pub const PATH_NOT_FOUND: u32 = 3;
    pub const ACCESS_DENIED: u32 = 5;
    pub const INVALID_HANDLE: u32 = 6;
    pub const NO_MORE_FILES: u32 = 18;
    pub const FILE_EXISTS: u32 = 80;
    pub const INVALID_PARAMETER: u32 = 87;
    pub const INSUFFICIENT_BUFFER: u32 = 122;
    pub const DIR_NOT_EMPTY: u32 = 145;
    pub const ALREADY_EXISTS: u32 = 183;
    pub const ENVVAR_NOT_FOUND: u32 = 203;
    pub const TIMEOUT: u32 = 1460;
}

/// 100-nanosecond ticks from 1601 to 1970, and to 2026-01-01, where an isolated clock starts.
const FILETIME_1970: u64 = 116_444_736_000_000_000;
const ISOLATED_START: u64 = FILETIME_1970 + 1_767_225_600 * 10_000_000;
/// Where an isolated program finds itself.
pub const ISOLATED_DIR: &str = "C:\\rails";

/// A file in the file system held in memory: its bytes, or `None` for a folder.
struct Node {
    name: String,
    data: Option<Vec<u8>>,
}

/// A file a program has open.
pub enum OpenFile {
    Real(std::fs::File),
    /// In the isolated file system: the file's key, and where reading and writing are.
    Memory { key: String, pos: u64 },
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
}

/// A path's parts, without `.` and with each `..` taking the part before it away.
fn parts(path: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for p in path.split(['\\', '/']) {
        match p {
            "" | "." => {}
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
            }
            p => out.push(p),
        }
    }
    out
}

fn io_error(e: &std::io::Error) -> u32 {
    match e.kind() {
        std::io::ErrorKind::NotFound => err::FILE_NOT_FOUND,
        std::io::ErrorKind::PermissionDenied => err::ACCESS_DENIED,
        std::io::ErrorKind::AlreadyExists => err::FILE_EXISTS,
        std::io::ErrorKind::DirectoryNotEmpty => err::DIR_NOT_EMPTY,
        _ => e.raw_os_error().map_or(err::ACCESS_DENIED, |n| n as u32),
    }
}

impl Host {
    /// The world for a program: the host's, or with `isolate` an empty one. `program` is the
    /// path its executable would have, and `args` what follows it on its command line.
    pub fn new(isolate: bool, program: &str, args: &[String]) -> Host {
        let quote = |a: &str| if a.is_empty() || a.contains([' ', '\t', '"']) { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.to_string() };
        let (vars, cwd, exe_path) = if isolate {
            (Vec::new(), ISOLATED_DIR.to_string(), format!("{ISOLATED_DIR}\\{}", program.rsplit(['\\', '/']).next().unwrap_or(program)))
        } else {
            let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_else(|_| "C:\\".into());
            let exe = std::path::absolute(program).map(|p| p.display().to_string()).unwrap_or_else(|_| program.to_string());
            (std::env::vars().collect(), cwd, exe)
        };
        let mut line = quote(&exe_path);
        for a in args {
            line.push(' ');
            line.push_str(&quote(a));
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
        let mut b = vec![0; n];
        let got = std::io::stdin().read(&mut b).unwrap_or(0);
        b.truncate(got);
        b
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

    /// `path` made whole against the current directory, with `\\` between its parts.
    pub fn resolve(&self, path: &str) -> String {
        let absolute = path.len() >= 2 && path.as_bytes()[1] == b':' || path.starts_with("\\\\");
        let whole = if absolute { path.to_string() } else { format!("{}\\{}", self.cwd, path) };
        parts(&whole).join("\\")
    }

    fn key(path: &str) -> String {
        path.to_ascii_lowercase()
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
                Some(n) => Ok((n.data.is_none(), n.data.as_ref().map_or(0, |d| d.len() as u64))),
                None if self.memory.contains_key(&Self::key(Self::parent(&path))) => Err(err::FILE_NOT_FOUND),
                None => Err(err::PATH_NOT_FOUND),
            };
        }
        std::fs::metadata(&path).map(|m| (m.is_dir(), m.len())).map_err(|e| io_error(&e))
    }

    /// Open `path` as `CreateFile` does: `disposition` 1 to 5 (create new, create always, open
    /// existing, open always, truncate existing).
    pub fn open(&mut self, path: &str, write: bool, disposition: u32) -> Result<OpenFile, u32> {
        let path = self.resolve(path);
        if !(1..=5).contains(&disposition) {
            return Err(err::INVALID_PARAMETER);
        }
        if self.isolate {
            let key = Self::key(&path);
            if self.memory.get(&Self::key(Self::parent(&path))).is_none_or(|n| n.data.is_some()) {
                return Err(err::PATH_NOT_FOUND);
            }
            let exists = self.memory.get(&key);
            if exists.is_some_and(|n| n.data.is_none()) {
                return Err(err::ACCESS_DENIED);
            }
            match (disposition, exists.is_some()) {
                (1, true) => return Err(err::FILE_EXISTS),
                (3 | 5, false) => return Err(err::FILE_NOT_FOUND),
                (2 | 5, true) | (1 | 2 | 4, false) => {
                    let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
                    self.memory.insert(key.clone(), Node { name, data: Some(Vec::new()) });
                }
                _ => {}
            }
            return Ok(OpenFile::Memory { key, pos: 0 });
        }
        let mut o = std::fs::OpenOptions::new();
        o.read(true);
        if write || matches!(disposition, 1 | 2 | 4 | 5) {
            o.write(true);
        }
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
            OpenFile::Memory { key, pos } => {
                let data = self.memory.get(key).and_then(|n| n.data.as_ref()).ok_or(err::INVALID_HANDLE)?;
                let from = (*pos as usize).min(data.len());
                let to = (from + n).min(data.len());
                *pos = to as u64;
                Ok(data[from..to].to_vec())
            }
        }
    }

    pub fn write(&mut self, f: &mut OpenFile, bytes: &[u8]) -> Result<(), u32> {
        match f {
            OpenFile::Real(file) => file.write_all(bytes).map_err(|e| io_error(&e)),
            OpenFile::Memory { key, pos } => {
                let data = self.memory.get_mut(key).and_then(|n| n.data.as_mut()).ok_or(err::INVALID_HANDLE)?;
                let at = *pos as usize;
                if data.len() < at + bytes.len() {
                    data.resize(at + bytes.len(), 0);
                }
                data[at..at + bytes.len()].copy_from_slice(bytes);
                *pos += bytes.len() as u64;
                Ok(())
            }
        }
    }

    /// Move where `f` reads and writes, as `SetFilePointerEx`: from the start, here or the end.
    pub fn seek(&mut self, f: &mut OpenFile, dist: i64, method: u32) -> Result<u64, u32> {
        match f {
            OpenFile::Real(file) => {
                let to = match method {
                    0 => SeekFrom::Start(dist.max(0) as u64),
                    1 => SeekFrom::Current(dist),
                    2 => SeekFrom::End(dist),
                    _ => return Err(err::INVALID_PARAMETER),
                };
                file.seek(to).map_err(|e| io_error(&e))
            }
            OpenFile::Memory { key, pos } => {
                let len = self.memory.get(key).and_then(|n| n.data.as_ref()).map_or(0, |d| d.len()) as i64;
                let base = match method {
                    0 => 0,
                    1 => *pos as i64,
                    2 => len,
                    _ => return Err(err::INVALID_PARAMETER),
                };
                if base + dist < 0 {
                    return Err(err::INVALID_PARAMETER);
                }
                *pos = (base + dist) as u64;
                Ok(*pos)
            }
        }
    }

    pub fn size(&self, f: &OpenFile) -> Result<u64, u32> {
        match f {
            OpenFile::Real(file) => file.metadata().map(|m| m.len()).map_err(|e| io_error(&e)),
            OpenFile::Memory { key, .. } => Ok(self.memory.get(key).and_then(|n| n.data.as_ref()).map_or(0, |d| d.len() as u64)),
        }
    }

    pub fn delete(&mut self, path: &str) -> Result<(), u32> {
        let path = self.resolve(path);
        if self.isolate {
            let key = Self::key(&path);
            return match self.memory.get(&key) {
                Some(n) if n.data.is_some() => {
                    self.memory.remove(&key);
                    Ok(())
                }
                Some(_) => Err(err::ACCESS_DENIED),
                None => Err(err::FILE_NOT_FOUND),
            };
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
                None => return Err(err::FILE_NOT_FOUND),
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
                .map(|(_, n)| (n.name.clone(), n.data.is_none(), n.data.as_ref().map_or(0, |d| d.len() as u64)))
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
            if !self.memory.contains_key(&fk) {
                return Err(err::FILE_NOT_FOUND);
            }
            if self.memory.contains_key(&tk) && (!replace || self.memory[&tk].data.is_none()) {
                return Err(err::ALREADY_EXISTS);
            }
            let mut node = self.memory.remove(&fk).unwrap();
            node.name = to.rsplit('\\').next().unwrap_or(&to).to_string();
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
            let data = self.memory.get(&Self::key(&from)).and_then(|n| n.data.clone()).ok_or(err::FILE_NOT_FOUND)?;
            let tk = Self::key(&to);
            if fail_if_exists && self.memory.contains_key(&tk) {
                return Err(err::FILE_EXISTS);
            }
            let name = to.rsplit('\\').next().unwrap_or(&to).to_string();
            self.memory.insert(tk, Node { name, data: Some(data) });
            return Ok(());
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
        assert_eq!(h.attributes("y.txt"), Err(err::FILE_NOT_FOUND));
        let mut f = h.open("y.txt", true, 2).ok().unwrap();
        h.write(&mut f, b"hello").unwrap();
        assert_eq!(h.seek(&mut f, 1, 0), Ok(1));
        assert_eq!(h.read(&mut f, 3), Ok(b"ell".to_vec()));
        assert_eq!(h.attributes("Y.TXT"), Ok((false, 5)));
        h.make_dir("sub").unwrap();
        assert_eq!(h.list(".").unwrap().iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec!["sub", "temp", "y.txt"]);
        assert_eq!(h.remove_dir("."), Err(err::DIR_NOT_EMPTY));
        h.rename("y.txt", "sub\\z.txt", false).unwrap();
        assert_eq!(h.open("y.txt", false, 3).err(), Some(err::FILE_NOT_FOUND));
        h.set_cwd("sub").unwrap();
        assert_eq!(h.attributes("z.txt"), Ok((false, 5)));
        assert_eq!(h.open("missing\\q.txt", true, 2).err(), Some(err::PATH_NOT_FOUND));
        // The clock moves with the program and its waits only.
        assert_eq!(h.ticks(1000), 100);
        h.wait(5);
        assert_eq!(h.millis(0), 3_600_005);
        assert_eq!(h.filetime(0), ISOLATED_START + 50_000);
    }
}
