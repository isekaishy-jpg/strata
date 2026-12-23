//! Foreign calls rails makes itself, checking how each is used (REFERENCE.md §12): what `std` calls for
//! memory (the heap, `VirtualAlloc`, `LocalAlloc`, `GlobalAlloc`, `CoTaskMemAlloc`), text (UTF-8 and
//! UTF-16), time, the environment, files, the console, and threads and their synchronisation
//! (`threads.rs`). Files, the environment and the clock are the host's, or with `--isolate` an
//! empty one (`host.rs`). Any other call ends the run, naming it.

use std::io::Write;

use strata::ir::VReg;

use super::host::{OpenFile, err};
use super::machine::{End, Machine, Stop};
use super::memory::{HANDLE_TAG, Kind, Source};

/// `HEAP_ZERO_MEMORY` and `HEAP_REALLOC_IN_PLACE_ONLY`; `LMEM_ZEROINIT` and `GMEM_ZEROINIT`;
/// `LMEM_MOVEABLE`.
const HEAP_ZERO: u64 = 0x08;
const IN_PLACE: u64 = 0x10;
const ZEROINIT: u64 = 0x40;
const MOVEABLE: u64 = 0x02;
/// A block larger than this the allocators refuse.
const LARGEST: u64 = 1 << 31;
/// `INVALID_HANDLE_VALUE`, `INVALID_FILE_ATTRIBUTES`.
const INVALID: u64 = u64::MAX;
const NO_ATTRIBUTES: u64 = 0xFFFF_FFFF;
const UTF8: u64 = 65001;

/// The handles rails gives out that are fixed: the process heap and the standard streams.
pub const HEAP: u64 = HANDLE_TAG | 0x10;
const STDIN: u64 = HANDLE_TAG | 0x20;
const STDOUT: u64 = HANDLE_TAG | 0x24;
const STDERR: u64 = HANDLE_TAG | 0x28;

/// What a handle rails gave out stands for.
pub enum Handle {
    File(OpenFile),
    /// A `FindFirstFile` search: what it found, and how many it has given.
    Find(Vec<(String, bool, u64)>, usize),
    Thread(usize),
    Event,
    Semaphore,
    Timer,
}

/// Calls to the real Windows, for what only the machine knows: rails' own memory, never the
/// program's.
mod win {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetLocalTime(st: *mut u16);
        pub fn FileTimeToSystemTime(ft: *const u64, st: *mut u16) -> i32;
        pub fn SystemTimeToFileTime(st: *const u16, ft: *mut u64) -> i32;
        pub fn GlobalMemoryStatusEx(status: *mut u8) -> i32;
    }
}

impl Machine<'_> {
    fn set_error(&mut self, code: u32) {
        self.threads[self.cur].last_error = code;
    }

    /// A failed call: the error for `GetLastError`, and the call's answer.
    fn fail(&mut self, code: u32, answer: u64) -> Option<u64> {
        self.set_error(code);
        Some(answer)
    }

    /// The UTF-16 text at `addr`, up to its NUL.
    fn wide(&self, addr: u64) -> Result<String, Stop> {
        let mut units = Vec::new();
        loop {
            let u = self.mem.load_written(addr + 2 * units.len() as u64, 2)? as u16;
            if u == 0 {
                return Ok(String::from_utf16_lossy(&units));
            }
            units.push(u);
        }
    }

    /// The bytes at `addr`, up to their NUL, as text.
    fn narrow(&self, addr: u64) -> Result<String, Stop> {
        let mut bytes = Vec::new();
        loop {
            let b = self.mem.load_written(addr + bytes.len() as u64, 1)? as u8;
            if b == 0 {
                return Ok(String::from_utf8_lossy(&bytes).into_owned());
            }
            bytes.push(b);
        }
    }

    /// `s` into a buffer of `cap` characters at `buf`, as the `Get...W` calls fill one: with its
    /// NUL and giving its length if it fits; otherwise nothing written, and the length it needs.
    fn give_wide(&mut self, buf: u64, cap: u64, s: &str) -> Result<u64, Stop> {
        let mut units: Vec<u16> = s.encode_utf16().collect();
        let len = units.len() as u64;
        if cap <= len {
            return Ok(len + 1);
        }
        units.push(0);
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        self.mem.write_bytes(buf, &bytes, &vec![1; bytes.len()])?;
        Ok(len)
    }

    fn give_narrow(&mut self, buf: u64, cap: u64, s: &str) -> Result<u64, Stop> {
        let len = s.len() as u64;
        if cap <= len {
            return Ok(len + 1);
        }
        let mut bytes = s.as_bytes().to_vec();
        bytes.push(0);
        self.mem.write_bytes(buf, &bytes, &vec![1; bytes.len()])?;
        Ok(len)
    }

    fn put_u32(&mut self, at: u64, v: u64) -> Result<(), Stop> {
        if at != 0 {
            self.mem.store(at, 4, v, 0xFF)?;
        }
        Ok(())
    }

    fn put_u64(&mut self, at: u64, v: u64) -> Result<(), Stop> {
        if at != 0 {
            self.mem.store(at, 8, v, 0xFF)?;
        }
        Ok(())
    }

    fn write_all(&mut self, at: u64, bytes: &[u8]) -> Result<(), Stop> {
        Ok(self.mem.write_bytes(at, bytes, &vec![1; bytes.len()])?)
    }

    /// Make foreign call `name` from `dll` (lower case): its result, `Some(None)` for one with
    /// none, or `None` when rails cannot make it. `dst` is where a call that waits puts its result.
    pub(super) fn shim(&mut self, dll: &str, name: &str, args: &[(u64, u8)], dst: Option<VReg>) -> Result<Option<Option<u64>>, Stop> {
        match dll {
            "kernel32.dll" => {}
            "ole32.dll" => return self.cotask(name, args),
            "shell32.dll" if name == "SHGetKnownFolderPath" => return self.known_folder(args),
            "bcryptprimitives.dll" if name == "ProcessPrng" => {
                let bytes = self.host.random(args[1].0 as usize);
                self.write_all(args[0].0, &bytes)?;
                return Ok(Some(Some(1)));
            }
            _ => return Ok(None),
        }
        if let Some(r) = self.thread_shim(name, args, dst)? {
            return Ok(Some(r));
        }
        let arg = |i: usize| args.get(i).map_or(0, |a| a.0);
        let r = match name {
            // ------------------------------------------------------------ memory
            "GetProcessHeap" => Some(HEAP),
            "HeapAlloc" => {
                self.heap_handle(arg(0), name)?;
                Some(self.alloc(Source::Heap, arg(2), arg(1) & HEAP_ZERO != 0)?)
            }
            "HeapFree" => {
                self.heap_handle(arg(0), name)?;
                self.free(Source::Heap, arg(2))?;
                Some(1)
            }
            "HeapReAlloc" => {
                self.heap_handle(arg(0), name)?;
                let (flags, p, size) = (arg(1), arg(2), arg(3));
                Some(self.realloc(Source::Heap, p, size, flags & HEAP_ZERO != 0, flags & IN_PLACE == 0)?)
            }
            "HeapSize" => {
                self.heap_handle(arg(0), name)?;
                Some(self.mem.size_at_start(arg(2)).map_or(u64::MAX, |n| n as u64))
            }
            "VirtualAlloc" => {
                let (at, size) = (arg(0), arg(1));
                if at != 0 {
                    // Committing what is already there: VirtualAlloc's blocks are committed whole.
                    match self.mem.block(at) {
                        Some(b) if b.kind == Kind::Heap(Source::Virtual) => Some(at),
                        _ => self.fail(err::INVALID_PARAMETER, 0),
                    }
                } else {
                    // Its pages come zeroed.
                    Some(self.alloc(Source::Virtual, size, true)?)
                }
            }
            "VirtualFree" => {
                let (at, size, kind) = (arg(0), arg(1), arg(2) & 0xFFFF_FFFF);
                match kind {
                    0x8000 if size == 0 => {
                        self.free(Source::Virtual, at)?;
                        Some(1)
                    }
                    0x8000 => return Err(Stop::Finding("releases memory with VirtualFree giving a size, which must be 0 with MEM_RELEASE".to_string())),
                    // Decommitting leaves the block as it is.
                    _ => Some(1),
                }
            }
            "LocalAlloc" => Some(self.alloc(Source::Local, arg(1), arg(0) & ZEROINIT != 0)?),
            "LocalFree" => {
                self.free(Source::Local, arg(0))?;
                Some(0)
            }
            "LocalReAlloc" => {
                let (p, size, flags) = (arg(0), arg(1), arg(2));
                Some(self.realloc(Source::Local, p, size, flags & ZEROINIT != 0, flags & MOVEABLE != 0)?)
            }
            "GlobalAlloc" => Some(self.alloc(Source::Global, arg(1), arg(0) & ZEROINIT != 0)?),
            "GlobalFree" => {
                self.free(Source::Global, arg(0))?;
                Some(0)
            }
            // A movable block's handle is its address, locked or not.
            "GlobalLock" => Some(arg(0)),
            "GlobalUnlock" => self.fail(0, 0),
            "GlobalSize" => Some(self.mem.size_at_start(arg(0)).map_or(0, |n| n as u64)),
            "RtlMoveMemory" => {
                if arg(2) > 0 {
                    self.mem.copy(arg(0), arg(1), arg(2) as usize)?;
                }
                None
            }
            // ------------------------------------------------------------ text
            "MultiByteToWideChar" => {
                let (cp, src, len, dst_at, cap) = (arg(0), arg(2), arg(3) as u32 as i32, arg(4), arg(5) as u32 as i32);
                if cp != UTF8 {
                    return Ok(None);
                }
                let bytes = if len < 0 {
                    let mut b = self.narrow(src)?.into_bytes();
                    b.push(0);
                    b
                } else {
                    self.mem.read_written(src, len as usize)?
                };
                if arg(1) & 0x8 != 0 && std::str::from_utf8(&bytes).is_err() {
                    return Ok(Some(self.fail(1113, 0)));
                }
                let units: Vec<u16> = String::from_utf8_lossy(&bytes).encode_utf16().collect();
                if cap == 0 {
                    Some(units.len() as u64)
                } else if (cap as usize) < units.len() {
                    self.fail(err::INSUFFICIENT_BUFFER, 0)
                } else {
                    let b: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
                    self.write_all(dst_at, &b)?;
                    Some(units.len() as u64)
                }
            }
            "WideCharToMultiByte" => {
                let (cp, src, len, dst_at, cap) = (arg(0), arg(2), arg(3) as u32 as i32, arg(4), arg(5) as u32 as i32);
                if cp != UTF8 {
                    return Ok(None);
                }
                let text = if len < 0 {
                    self.wide(src)? + "\0"
                } else {
                    let raw = self.mem.read_written(src, 2 * len as usize)?;
                    String::from_utf16_lossy(&raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>())
                };
                if cap == 0 {
                    Some(text.len() as u64)
                } else if (cap as usize) < text.len() {
                    self.fail(err::INSUFFICIENT_BUFFER, 0)
                } else {
                    self.write_all(dst_at, text.as_bytes())?;
                    Some(text.len() as u64)
                }
            }
            // ------------------------------------------------------------ time
            "QueryPerformanceFrequency" => {
                self.put_u64(arg(0), 10_000_000)?;
                Some(1)
            }
            "QueryPerformanceCounter" => {
                let t = self.host.ticks(self.steps);
                self.put_u64(arg(0), t)?;
                Some(1)
            }
            "GetTickCount64" => Some(self.host.millis(self.steps)),
            "GetSystemTimeAsFileTime" => {
                let t = self.host.filetime(self.steps);
                self.put_u64(arg(0), t)?;
                None
            }
            "GetSystemTime" | "GetLocalTime" => {
                let mut st = [0u16; 8];
                if name == "GetLocalTime" && !self.host.isolate {
                    // SAFETY: `st` is the eight words a SYSTEMTIME is.
                    unsafe { win::GetLocalTime(st.as_mut_ptr()) };
                } else {
                    let ft = self.host.filetime(self.steps);
                    // SAFETY: both point at values of the sizes the call takes.
                    unsafe { win::FileTimeToSystemTime(&ft, st.as_mut_ptr()) };
                }
                let bytes: Vec<u8> = st.iter().flat_map(|w| w.to_le_bytes()).collect();
                self.write_all(arg(0), &bytes)?;
                None
            }
            "FileTimeToSystemTime" => {
                let ft = self.mem.load_written(arg(0), 8)?;
                let mut st = [0u16; 8];
                // SAFETY: both point at values of the sizes the call takes.
                let ok = unsafe { win::FileTimeToSystemTime(&ft, st.as_mut_ptr()) };
                let bytes: Vec<u8> = st.iter().flat_map(|w| w.to_le_bytes()).collect();
                self.write_all(arg(1), &bytes)?;
                Some(ok as u64)
            }
            "SystemTimeToFileTime" => {
                let raw = self.mem.read_written(arg(0), 16)?;
                let st: Vec<u16> = raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let mut ft = 0u64;
                // SAFETY: both point at values of the sizes the call takes.
                let ok = unsafe { win::SystemTimeToFileTime(st.as_ptr(), &mut ft) };
                self.put_u64(arg(1), ft)?;
                Some(ok as u64)
            }
            // ------------------------------------------------------------ the environment
            "GetCommandLineW" | "GetCommandLineA" => Some(self.command_line(name == "GetCommandLineW")),
            "GetEnvironmentVariableW" | "GetEnvironmentVariableA" => {
                let w = name.ends_with('W');
                let key = if w { self.wide(arg(0))? } else { self.narrow(arg(0))? };
                match self.host.var(&key).map(str::to_string) {
                    Some(v) => Some(if w { self.give_wide(arg(1), arg(2), &v)? } else { self.give_narrow(arg(1), arg(2), &v)? }),
                    None => self.fail(err::ENVVAR_NOT_FOUND, 0),
                }
            }
            "SetEnvironmentVariableW" => {
                let key = self.wide(arg(0))?;
                let value = if arg(1) == 0 { None } else { Some(self.wide(arg(1))?) };
                self.host.set_var(&key, value.as_deref());
                Some(1)
            }
            "GetCurrentDirectoryW" | "GetCurrentDirectoryA" => {
                let cwd = self.host.cwd.clone();
                Some(if name.ends_with('W') { self.give_wide(arg(1), arg(0), &cwd)? } else { self.give_narrow(arg(1), arg(0), &cwd)? })
            }
            "SetCurrentDirectoryW" => {
                let path = self.wide(arg(0))?;
                match self.host.set_cwd(&path) {
                    Ok(()) => Some(1),
                    Err(e) => self.fail(e, 0),
                }
            }
            "GetTempPathW" => {
                let t = self.host.temp_dir();
                Some(self.give_wide(arg(1), arg(0), &t)?)
            }
            "GetModuleFileNameW" => {
                if arg(0) != 0 {
                    return Ok(None);
                }
                let (buf, cap) = (arg(1), arg(2));
                let path = self.host.exe_path.clone();
                let units: Vec<u16> = path.encode_utf16().collect();
                // Cut short to fit, with its NUL, as Windows does when the buffer is too small.
                let n = units.len().min(cap.saturating_sub(1) as usize);
                let mut b: Vec<u8> = units[..n].iter().flat_map(|u| u.to_le_bytes()).collect();
                if cap > 0 {
                    b.extend_from_slice(&[0, 0]);
                    self.write_all(buf, &b)?;
                }
                if n < units.len() { self.fail(err::INSUFFICIENT_BUFFER, cap) } else { Some(n as u64) }
            }
            "GetLastError" => Some(self.threads[self.cur].last_error as u64),
            "SetLastError" => {
                self.set_error(arg(0) as u32);
                None
            }
            "GetCurrentProcessId" => Some(if self.host.isolate { 1000 } else { std::process::id() as u64 }),
            "GetComputerNameA" => {
                let host_name = if self.host.isolate { "RAILS".to_string() } else { self.host.var("COMPUTERNAME").unwrap_or("RAILS").to_string() };
                let cap = self.mem.load_written(arg(1), 4)?;
                let n = self.give_narrow(arg(0), cap, &host_name)?;
                if n > host_name.len() as u64 {
                    self.put_u32(arg(1), n)?;
                    self.fail(111, 0)
                } else {
                    self.put_u32(arg(1), n)?;
                    Some(1)
                }
            }
            "GetCurrentProcess" => Some(u64::MAX),
            "GetProcessHandleCount" => {
                self.put_u32(arg(1), self.handles.len() as u64)?;
                Some(1)
            }
            // Nobody presses Ctrl-C here.
            "SetConsoleCtrlHandler" => Some(1),
            "GetSystemInfo" => {
                let cpus = if self.host.isolate { 4 } else { std::thread::available_parallelism().map_or(1, |n| n.get()) as u64 };
                let mut info = [0u8; 48];
                info[0..2].copy_from_slice(&9u16.to_le_bytes());
                info[4..8].copy_from_slice(&4096u32.to_le_bytes());
                info[8..16].copy_from_slice(&0x10000u64.to_le_bytes());
                info[16..24].copy_from_slice(&0x7FFF_FFFE_FFFFu64.to_le_bytes());
                info[24..32].copy_from_slice(&((1u64 << cpus.min(63)) - 1).to_le_bytes());
                info[32..36].copy_from_slice(&(cpus as u32).to_le_bytes());
                info[36..40].copy_from_slice(&8664u32.to_le_bytes());
                info[40..44].copy_from_slice(&65536u32.to_le_bytes());
                info[44..46].copy_from_slice(&6u16.to_le_bytes());
                self.write_all(arg(0), &info)?;
                None
            }
            "GlobalMemoryStatusEx" => {
                let length = self.mem.load_written(arg(0), 4)?;
                if length != 64 {
                    return Ok(Some(self.fail(err::INVALID_PARAMETER, 0)));
                }
                let mut status = [0u8; 64];
                status[0..4].copy_from_slice(&64u32.to_le_bytes());
                if self.host.isolate {
                    let gib = 1u64 << 30;
                    for (at, v) in [(8, 16 * gib), (16, 8 * gib), (24, 32 * gib), (32, 24 * gib), (40, 128 << 40), (48, 127 << 40)] {
                        status[at..at + 8].copy_from_slice(&v.to_le_bytes());
                    }
                    status[4..8].copy_from_slice(&50u32.to_le_bytes());
                } else {
                    // SAFETY: `status` is a MEMORYSTATUSEX, its length set.
                    unsafe { win::GlobalMemoryStatusEx(status.as_mut_ptr()) };
                }
                self.write_all(arg(0), &status)?;
                Some(1)
            }
            // ------------------------------------------------------------ the console
            "GetStdHandle" => Some(match arg(0) as u32 as i32 {
                -10 => STDIN,
                -11 => STDOUT,
                -12 => STDERR,
                _ => INVALID,
            }),
            // The program's output is rails' to pass on: it is not a console.
            "GetConsoleMode" | "SetConsoleMode" | "SetConsoleTextAttribute" | "SetConsoleCursorPosition" | "GetConsoleScreenBufferInfo" => {
                self.fail(err::INVALID_HANDLE, 0)
            }
            "GetConsoleOutputCP" | "SetConsoleOutputCP" => self.fail(err::INVALID_HANDLE, 0),
            "SetConsoleTitleW" => Some(1),
            "WriteConsoleW" => {
                let (h, buf, n, wrote) = (arg(0), arg(1), arg(2) as u32 as usize, arg(3));
                let raw = self.mem.read_written(buf, 2 * n)?;
                let text = String::from_utf16_lossy(&raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>());
                self.emit(h, text.as_bytes())?;
                self.put_u32(wrote, n as u64)?;
                Some(1)
            }
            // ------------------------------------------------------------ files
            "CreateFileW" | "CreateFileA" => {
                let path = if name.ends_with('W') { self.wide(arg(0))? } else { self.narrow(arg(0))? };
                let (access, share, disposition, flags) = (arg(1) as u32, arg(2) as u32, arg(4) as u32, arg(5) as u32);
                match self.host.attributes(&path) {
                    // A folder opens only with FILE_FLAG_BACKUP_SEMANTICS, for what rails does not make.
                    Ok((true, _)) if flags & 0x0200_0000 != 0 => return Ok(None),
                    Ok((true, _)) => self.fail(err::ACCESS_DENIED, INVALID),
                    _ => match self.host.open(&path, access, share, disposition) {
                        Ok(f) => Some(self.new_handle(Handle::File(f))),
                        Err(e) => self.fail(e, INVALID),
                    },
                }
            }
            "ReadFile" => {
                let (h, buf, n, got_at) = (arg(0), arg(1), arg(2) as u32 as usize, arg(3));
                let bytes = if h == STDIN {
                    Ok(self.host.read_stdin(n))
                } else {
                    match self.handles.get_mut(&h) {
                        Some(Handle::File(f)) => self.host.read(f, n),
                        _ => return Err(Stop::Finding(format!("reads with ReadFile from handle {h:#x}, which is not an open file"))),
                    }
                };
                match bytes {
                    Ok(b) => {
                        self.write_all(buf, &b)?;
                        self.put_u32(got_at, b.len() as u64)?;
                        Some(1)
                    }
                    Err(e) => self.fail(e, 0),
                }
            }
            "WriteFile" => {
                let (h, buf, n, wrote) = (arg(0), arg(1), arg(2) as u32 as usize, arg(3));
                let bytes = self
                    .mem
                    .read_written(buf, n)
                    .map_err(|f| Stop::Finding(format!("hands WriteFile bytes that {}", f.message().trim_start_matches("reads "))))?;
                if h == STDOUT || h == STDERR {
                    self.emit(h, &bytes)?;
                } else {
                    let done = match self.handles.get_mut(&h) {
                        Some(Handle::File(f)) => self.host.write(f, &bytes),
                        _ => return Err(Stop::Finding(format!("writes with WriteFile to handle {h:#x}, which is not an open file"))),
                    };
                    if let Err(e) = done {
                        return Ok(Some(self.fail(e, 0)));
                    }
                }
                self.put_u32(wrote, n as u64)?;
                Some(1)
            }
            "GetFileSizeEx" => match self.handles.get(&arg(0)) {
                Some(Handle::File(f)) => match self.host.size(f) {
                    Ok(n) => {
                        self.put_u64(arg(1), n)?;
                        Some(1)
                    }
                    Err(e) => self.fail(e, 0),
                },
                _ => self.fail(err::INVALID_HANDLE, 0),
            },
            "SetFilePointerEx" => {
                let (h, dist, at, method) = (arg(0), arg(1) as i64, arg(2), arg(3) as u32);
                let moved = match self.handles.get_mut(&h) {
                    Some(Handle::File(f)) => self.host.seek(f, dist, method),
                    _ => Err(err::INVALID_HANDLE),
                };
                match moved {
                    Ok(pos) => {
                        self.put_u64(at, pos)?;
                        Some(1)
                    }
                    Err(e) => self.fail(e, 0),
                }
            }
            "SetEndOfFile" => {
                let done = match self.handles.get_mut(&arg(0)) {
                    Some(Handle::File(f)) => self.host.end_here(f),
                    _ => Err(err::INVALID_HANDLE),
                };
                match done {
                    Ok(()) => Some(1),
                    Err(e) => self.fail(e, 0),
                }
            }
            "FlushFileBuffers" => Some(1),
            "GetFileTime" => {
                let t = self.host.filetime(self.steps);
                for i in 1..4 {
                    self.put_u64(arg(i), t)?;
                }
                Some(1)
            }
            "CloseHandle" => {
                let h = arg(0);
                if [STDIN, STDOUT, STDERR].contains(&h) {
                    Some(1)
                } else if self.handles.remove(&h).is_some() {
                    self.events.remove(&h);
                    self.semaphores.remove(&h);
                    self.timers.remove(&h);
                    Some(1)
                } else {
                    return Err(Stop::Finding(format!("closes handle {h:#x}, which is not open: never opened, or closed already")));
                }
            }
            "GetFileAttributesW" | "GetFileAttributesA" => {
                let path = if name.ends_with('W') { self.wide(arg(0))? } else { self.narrow(arg(0))? };
                match self.host.attributes(&path) {
                    Ok((dir, _)) => Some(if dir { 0x10 } else { 0x80 }),
                    Err(e) => self.fail(e, NO_ATTRIBUTES),
                }
            }
            "DeleteFileW" | "DeleteFileA" | "CreateDirectoryW" | "CreateDirectoryA" | "RemoveDirectoryW" | "RemoveDirectoryA" => {
                let path = if name.ends_with('W') { self.wide(arg(0))? } else { self.narrow(arg(0))? };
                let done = match &name[..name.len() - 1] {
                    "DeleteFile" => self.host.delete(&path),
                    "CreateDirectory" => self.host.make_dir(&path),
                    _ => self.host.remove_dir(&path),
                };
                match done {
                    Ok(()) => Some(1),
                    Err(e) => self.fail(e, 0),
                }
            }
            "MoveFileExW" | "MoveFileW" | "CopyFileW" => {
                let (from, to) = (self.wide(arg(0))?, self.wide(arg(1))?);
                let done = match name {
                    "MoveFileExW" => self.host.rename(&from, &to, arg(2) & 1 != 0),
                    "MoveFileW" => self.host.rename(&from, &to, false),
                    _ => self.host.copy(&from, &to, arg(2) != 0),
                };
                match done {
                    Ok(()) => Some(1),
                    Err(e) => self.fail(e, 0),
                }
            }
            "FindFirstFileW" | "FindFirstFileA" => {
                let w = name.ends_with('W');
                let pattern = if w { self.wide(arg(0))? } else { self.narrow(arg(0))? };
                let (dir, glob) = pattern.rsplit_once(['\\', '/']).map_or((".", pattern.as_str()), |(d, g)| (d, g));
                // The folder of `\*` and of `C:\*` is the root, and not the current folder of a drive.
                let dir = &if dir.is_empty() || dir.ends_with(':') { format!("{dir}\\") } else { dir.to_string() };
                match self.host.list(dir) {
                    Ok(list) => {
                        let mut found: Vec<(String, bool, u64)> = Vec::new();
                        // A folder other than a drive's root lists itself and its parent first.
                        if !self.host.is_root(dir) {
                            found.push((".".into(), true, 0));
                            found.push(("..".into(), true, 0));
                        }
                        found.extend(list);
                        found.retain(|(n, _, _)| matches(glob, n));
                        if found.is_empty() {
                            self.fail(err::FILE_NOT_FOUND, INVALID)
                        } else {
                            self.find_data(arg(1), &found[0], w)?;
                            Some(self.new_handle(Handle::Find(found, 1)))
                        }
                    }
                    Err(e) => self.fail(e, INVALID),
                }
            }
            "FindNextFileW" | "FindNextFileA" => {
                let next = match self.handles.get_mut(&arg(0)) {
                    Some(Handle::Find(list, at)) => {
                        let e = list.get(*at).cloned();
                        *at += 1;
                        e
                    }
                    _ => return Err(Stop::Finding(format!("continues a search with {name} on handle {:#x}, which is not one", arg(0)))),
                };
                match next {
                    Some(e) => {
                        self.find_data(arg(1), &e, name.ends_with('W'))?;
                        Some(1)
                    }
                    None => self.fail(err::NO_MORE_FILES, 0),
                }
            }
            "FindClose" => match self.handles.remove(&arg(0)) {
                Some(Handle::Find(..)) => Some(1),
                _ => return Err(Stop::Finding(format!("closes a search on handle {:#x}, which is not an open one", arg(0)))),
            },
            "ExitProcess" => return Err(Stop::End(Box::new(End::Exit(arg(0) as u32 as i64)))),
            _ => return Ok(None),
        };
        Ok(Some(r))
    }

    /// `SHGetKnownFolderPath`: one of the user's folders, in memory from CoTaskMemAlloc.
    fn known_folder(&mut self, args: &[(u64, u8)]) -> Result<Option<Option<u64>>, Stop> {
        let (id, flags, user, out) = (args[0].0, args[1].0 as u32, args[2].0, args[3].0);
        if flags != 0 || user != 0 {
            return Ok(None);
        }
        let id: [u8; 16] = self.mem.read_written(id, 16)?.try_into().expect("16 bytes were read");
        let Some(path) = self.host.known_folder(id) else {
            self.put_u64(out, 0)?;
            // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)
            return Ok(Some(Some(0x8007_0002)));
        };
        let units = path.encode_utf16().count() as u64 + 1;
        let at = self.alloc(Source::CoTask, 2 * units, false)?;
        self.give_wide(at, units, &path)?;
        self.put_u64(out, at)?;
        Ok(Some(Some(0)))
    }

    /// The CoTaskMem allocator (`ole32.dll`).
    fn cotask(&mut self, name: &str, args: &[(u64, u8)]) -> Result<Option<Option<u64>>, Stop> {
        let arg = |i: usize| args.get(i).map_or(0, |a| a.0);
        Ok(match name {
            "CoTaskMemAlloc" => Some(Some(self.alloc(Source::CoTask, arg(0), false)?)),
            "CoTaskMemFree" => {
                self.free(Source::CoTask, arg(0))?;
                Some(None)
            }
            _ => None,
        })
    }

    /// A block of `size` bytes from `source`, its bytes zeroed or unwritten; 0 when it is too large.
    fn alloc(&mut self, source: Source, size: u64, zeroed: bool) -> Result<u64, Stop> {
        if size > LARGEST {
            return Ok(0);
        }
        // Rails keeps each byte and whether it was written: twice what the program asks. A large
        // block, or enough small ones, and rails looks at its memory before taking more.
        let cost = size.saturating_mul(2);
        self.asked_since_look = self.asked_since_look.saturating_add(cost);
        if cost >= 1 << 28 || self.asked_since_look >= 1 << 28 {
            self.look(cost)?;
        }
        let made = self.place();
        Ok(self.mem.alloc(size as usize, Kind::Heap(source), zeroed, made))
    }

    /// The block `source` made at `p` freed; a null `p` frees nothing.
    fn free(&mut self, source: Source, p: u64) -> Result<(), Stop> {
        if p != 0 {
            let at = self.place();
            self.mem.free(p, source, at).map_err(Stop::Finding)?;
            if let Some(r) = &mut self.race {
                r.forget(p);
            }
        }
        Ok(())
    }

    /// The block `source` made at `p` made `size` bytes long: in place when it shrinks, moved
    /// otherwise if it `may_move`, or not at all (0).
    fn realloc(&mut self, source: Source, p: u64, size: u64, zero: bool, may_move: bool) -> Result<u64, Stop> {
        let Some(old) = self.mem.size_at_start(p).filter(|_| self.mem.source_at(p) == Some(source)) else {
            // Freeing it says why it cannot be reallocated.
            let at = self.place();
            let why = self.mem.free(p, source, at).err().unwrap_or_default();
            return Err(Stop::Finding(why.replacen("frees", "reallocates", 1)));
        };
        if size as usize <= old && !may_move {
            self.mem.shrink(p, size as usize);
            return Ok(p);
        }
        if !may_move || size > LARGEST {
            return Ok(0);
        }
        let (bytes, init) = self.mem.read_bytes(p, old.min(size as usize))?;
        let new = self.alloc(source, size, zero)?;
        self.mem.write_bytes(new, &bytes, &init)?;
        self.free(source, p)?;
        Ok(new)
    }

    fn heap_handle(&self, h: u64, name: &str) -> Result<(), Stop> {
        if h == HEAP { Ok(()) } else { Err(Stop::Finding(format!("calls {name} with {h:#x}, which is not the process heap"))) }
    }

    /// Text the program writes to standard output or error, passed on.
    fn emit(&mut self, h: u64, bytes: &[u8]) -> Result<(), Stop> {
        let _ = match h {
            STDOUT => self.out.write_all(bytes),
            STDERR => self.err.write_all(bytes),
            _ => return Err(Stop::Finding(format!("writes to the console through handle {h:#x}, which is not standard output or error"))),
        };
        Ok(())
    }

    /// The command line, as wide text or narrow, in a block made once.
    fn command_line(&mut self, wide: bool) -> u64 {
        if let Some(&at) = self.command_lines.get(&wide) {
            return at;
        }
        let line = self.host.command_line.clone();
        let bytes: Vec<u8> = if wide { line.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect() } else { line.bytes().chain([0]).collect() };
        let made = self.place();
        let at = self.mem.alloc_with(bytes, Kind::Constant, made);
        self.command_lines.insert(wide, at);
        at
    }

    /// A found file written as WIN32_FIND_DATAW (or A): its attributes, size and name.
    fn find_data(&mut self, at: u64, e: &(String, bool, u64), wide: bool) -> Result<(), Stop> {
        let (name, dir, size) = e;
        let mut data = vec![0u8; if wide { 592 } else { 320 }];
        data[0..4].copy_from_slice(&(if *dir { 0x10u32 } else { 0x80 }).to_le_bytes());
        data[28..32].copy_from_slice(&((size >> 32) as u32).to_le_bytes());
        data[32..36].copy_from_slice(&(*size as u32).to_le_bytes());
        if wide {
            for (i, u) in name.encode_utf16().take(259).enumerate() {
                data[44 + 2 * i..46 + 2 * i].copy_from_slice(&u.to_le_bytes());
            }
        } else {
            for (i, b) in name.bytes().take(259).enumerate() {
                data[44 + i] = b;
            }
        }
        self.write_all(at, &data)
    }
}

/// Whether `name` matches a `FindFirstFile` pattern of `*` and `?`, as Windows compares names:
/// letters in either case.
fn matches(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), name.to_lowercase().chars().collect());
    fn go(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|k| go(&p[1..], &n[k..])),
            Some('?') => !n.is_empty() && go(&p[1..], &n[1..]),
            Some(c) => n.first() == Some(c) && go(&p[1..], &n[1..]),
        }
    }
    // `*.*` matches every name, those without a dot too.
    pattern == "*.*" || go(&p, &n)
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn find_patterns_match_as_windows_does() {
        assert!(matches("*", "a.txt") && matches("*.*", "noext") && matches("*.TXT", "a.txt"));
        assert!(matches("a?c", "abc") && !matches("a?c", "ac") && !matches("*.str", "a.txt"));
    }
}
