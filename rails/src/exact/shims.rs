//! Foreign calls rails makes itself, checking how each is used (REFERENCE.md §12): what `std` calls for
//! memory (the heap, `VirtualAlloc`, `LocalAlloc`, `GlobalAlloc`, `CoTaskMemAlloc`), text (UTF-8 and
//! UTF-16), time, the environment, files, the console, and threads and their synchronisation
//! (`threads.rs`). Files, the environment and the clock are the host's, or with `--isolate` an
//! empty one (`host.rs`). Any other call ends the run, naming it.

use std::io::Write;

use strata::ir::VReg;

use super::host::{About, OpenFile, err};
use super::machine::{End, Machine, Stop};
use super::memory::{HANDLE_TAG, Kind, Source};

/// `HEAP_ZERO_MEMORY` and `HEAP_REALLOC_IN_PLACE_ONLY`; `LMEM_ZEROINIT` and `GMEM_ZEROINIT`;
/// `LMEM_MOVEABLE`.
const HEAP_ZERO: u64 = 0x08;
const IN_PLACE: u64 = 0x10;
const ZEROINIT: u64 = 0x40;
const MOVEABLE: u64 = 0x02;
/// The largest block rails can check: half of what an address has for where in its block it is.
const LARGEST: u64 = 1 << 31;
/// `INVALID_HANDLE_VALUE`, `INVALID_FILE_ATTRIBUTES`.
const INVALID: u64 = u64::MAX;
const NO_ATTRIBUTES: u64 = 0xFFFF_FFFF;
const UTF8: u64 = 65001;
/// The sizes of a TIME_ZONE_INFORMATION and a DYNAMIC_TIME_ZONE_INFORMATION; where the latter has its key.
const ZONE: usize = 172;
const KEYED_ZONE: usize = 432;
const ZONE_KEY: usize = 172;
/// Where Windows keeps the rules of the time zones: the one part of the registry rails reads. They
/// are Windows' and no user's, so a program that is isolated sees them too.
const ZONES: &str = r"software\microsoft\windows nt\currentversion\time zones";
/// `HKEY_LOCAL_MACHINE` and `KEY_READ`.
const LOCAL_MACHINE: u64 = 0xFFFF_FFFF_8000_0002;
const KEY_READ: u64 = 0x2_0019;

/// The handles rails gives out that are fixed: the process heap and the standard streams.
pub const HEAP: u64 = HANDLE_TAG | 0x10;
const STDIN: u64 = HANDLE_TAG | 0x20;
const STDOUT: u64 = HANDLE_TAG | 0x24;
const STDERR: u64 = HANDLE_TAG | 0x28;

/// What a handle rails gave out stands for.
pub enum Handle {
    File(OpenFile),
    /// A `FindFirstFile` search: what it found, and how many it has given.
    Find(Vec<(String, About)>, usize),
    Thread(usize),
    Event,
    Semaphore,
    /// Whether it stays gone off once a wait has seen it (`CREATE_WAITABLE_TIMER_MANUAL_RESET`).
    Timer(bool),
    /// A key of the registry open to read: Windows' own handle.
    Key(isize),
}

/// Calls to the real Windows, for what only the machine knows: rails' own memory, never the
/// program's.
mod win {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn SystemTimeToTzSpecificLocalTime(zone: *const u8, st: *const u16, local: *mut u16) -> i32;
        pub fn MultiByteToWideChar(page: u32, flags: u32, text: *const u8, len: i32, wide: *mut u16, room: i32) -> i32;
        pub fn WideCharToMultiByte(page: u32, flags: u32, wide: *const u16, len: i32, text: *mut u8, room: i32, other: *mut u8, used: *mut u8) -> i32;
        pub fn GetLastError() -> u32;
        pub fn FileTimeToSystemTime(ft: *const u64, st: *mut u16) -> i32;
        pub fn SystemTimeToFileTime(st: *const u16, ft: *mut u64) -> i32;
        pub fn GlobalMemoryStatusEx(status: *mut u8) -> i32;
        pub fn GetDynamicTimeZoneInformation(zone: *mut u8) -> u32;
        pub fn GetTimeZoneInformationForYear(year: u16, zone: *const u8, out: *mut u8) -> i32;
    }
    /// A `UNICODE_STRING`: its lengths in bytes.
    #[repr(C)]
    pub struct Text {
        pub len: u16,
        pub room: u16,
        pub at: *const u16,
    }
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        pub fn RtlIsNameInExpression(pattern: *const Text, name: *const Text, either_case: u8, capitals: *const u16) -> u8;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        pub fn EnumDynamicTimeZoneInformation(index: u32, zone: *mut u8) -> u32;
        pub fn RegOpenKeyExW(root: isize, name: *const u16, options: u32, rights: u32, key: *mut isize) -> u32;
        pub fn RegQueryValueExW(key: isize, name: *const u16, none: *const u32, kind: *mut u32, data: *mut u8, size: *mut u32) -> u32;
        pub fn RegCloseKey(key: isize) -> u32;
    }
}

impl Machine<'_> {
    fn set_error(&mut self, code: u32) {
        self.threads[self.cur].last_error = code;
    }

    /// A failed call: the error for `GetLastError`, and the call's answer.
    pub(super) fn fail(&mut self, code: u32, answer: u64) -> Option<u64> {
        self.set_error(code);
        Some(answer)
    }

    /// A call Windows itself was asked for, which failed: nothing written, and 0, as it says.
    fn fail_as_windows(&mut self) -> Option<u64> {
        // SAFETY: it takes nothing.
        let code = unsafe { win::GetLastError() };
        self.fail(code, 0)
    }

    /// The UTF-16 units at `addr`, up to their NUL.
    fn units_at(&mut self, addr: u64) -> Result<Vec<u16>, Stop> {
        let mut units = Vec::new();
        loop {
            let u = self.mem.load_written(addr + 2 * units.len() as u64, 2)? as u16;
            if u == 0 {
                self.access(addr, 2 * units.len() + 2, false, false)?;
                return Ok(units);
            }
            units.push(u);
        }
    }

    /// The UTF-16 text at `addr`, up to its NUL.
    pub(super) fn wide(&mut self, addr: u64) -> Result<String, Stop> {
        Ok(String::from_utf16_lossy(&self.units_at(addr)?))
    }

    /// A file's name at `addr`. Rails keeps names as text, which has no half of a surrogate pair,
    /// though Windows takes one in a name: made another it would name another file.
    fn name_at(&mut self, addr: u64) -> Result<String, Stop> {
        String::from_utf16(&self.units_at(addr)?).map_err(|_| {
            let call = "Windows with a file's name that holds half a surrogate pair".to_string();
            Stop::End(Box::new(super::machine::End::Foreign { call, stack: Vec::new() }))
        })
    }

    /// The bytes at `addr`, up to their NUL.
    fn bytes_at(&mut self, addr: u64) -> Result<Vec<u8>, Stop> {
        let mut bytes = Vec::new();
        loop {
            let b = self.mem.load_written(addr + bytes.len() as u64, 1)? as u8;
            if b == 0 {
                self.access(addr, bytes.len() + 1, false, false)?;
                return Ok(bytes);
            }
            bytes.push(b);
        }
    }

    /// The bytes at `addr`, up to their NUL, as text.
    fn narrow(&mut self, addr: u64) -> Result<String, Stop> {
        Ok(String::from_utf8_lossy(&self.bytes_at(addr)?).into_owned())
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
        self.write_all(buf, &bytes)?;
        Ok(len)
    }

    fn give_narrow(&mut self, buf: u64, cap: u64, s: &str) -> Result<u64, Stop> {
        let len = s.len() as u64;
        if cap <= len {
            return Ok(len + 1);
        }
        let mut bytes = s.as_bytes().to_vec();
        bytes.push(0);
        self.write_all(buf, &bytes)?;
        Ok(len)
    }

    fn put_u32(&mut self, at: u64, v: u64) -> Result<(), Stop> {
        if at != 0 {
            self.write_all(at, &v.to_le_bytes()[..4])?;
        }
        Ok(())
    }

    pub(super) fn put_u64(&mut self, at: u64, v: u64) -> Result<(), Stop> {
        if at != 0 {
            self.write_all(at, &v.to_le_bytes())?;
        }
        Ok(())
    }

    /// What Windows writes for the program is the running thread's to have written, and what it reads
    /// (`read_in`) that thread's to have read (BUG 779).
    fn write_all(&mut self, at: u64, bytes: &[u8]) -> Result<(), Stop> {
        self.mem.write_bytes(at, bytes, &vec![1; bytes.len()])?;
        self.access(at, bytes.len(), true, false)
    }

    fn read_in(&mut self, at: u64, len: usize) -> Result<Vec<u8>, Stop> {
        let bytes = self.mem.read_written(at, len)?;
        self.access(at, len, false, false)?;
        Ok(bytes)
    }

    /// Make foreign call `name` from `dll` (lower case): its result, `Some(None)` for one with
    /// none, or `None` when rails cannot make it. `dst` is where a call that waits puts its result.
    pub(super) fn shim(&mut self, dll: &str, name: &str, args: &[(u64, u8)], dst: Option<VReg>) -> Result<Option<Option<u64>>, Stop> {
        match dll {
            "kernel32.dll" => {}
            "advapi32.dll" => return self.zones(name, args),
            "ole32.dll" => return self.cotask(name, args),
            "shell32.dll" if name == "SHGetKnownFolderPath" => return self.known_folder(args),
            "bcryptprimitives.dll" if name == "ProcessPrng" => {
                self.mem.may_write(args[0].0, args[1].0 as usize)?;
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
                self.size_given(arg(2), "HeapAllocator.free", "frees")?;
                self.free(Source::Heap, arg(2))?;
                Some(1)
            }
            "HeapReAlloc" => {
                self.heap_handle(arg(0), name)?;
                let (flags, p, size) = (arg(1), arg(2), arg(3));
                self.size_given(p, "HeapAllocator.resize", "resizes")?;
                Some(self.realloc(Source::Heap, p, size, flags & HEAP_ZERO != 0, flags & IN_PLACE == 0)?)
            }
            "HeapSize" => {
                self.heap_handle(arg(0), name)?;
                Some(self.mem.size_at_start(arg(2)).map_or(u64::MAX, |n| n as u64))
            }
            "VirtualAlloc" => {
                let (at, size) = (arg(0), arg(1));
                if at != 0 {
                    // Committing what is already there: VirtualAlloc's blocks are committed whole, in pages.
                    let into = at & 0xFFFF_FFFF;
                    match self.mem.block(at) {
                        Some(b) if b.kind == Kind::Heap(Source::Virtual) => match into.checked_add(size) {
                            Some(end) if end <= (b.bytes.len() as u64).next_multiple_of(4096) => Some(at & !0xFFF),
                            _ => self.fail(err::INVALID_ADDRESS, 0),
                        },
                        _ => self.fail(err::INVALID_ADDRESS, 0),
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
                    self.move_origins(arg(0), Some(arg(1)), arg(2) as usize);
                    self.access(arg(1), arg(2) as usize, false, false)?;
                    self.access(arg(0), arg(2) as usize, true, false)?;
                }
                None
            }
            // ------------------------------------------------------------ text
            "MultiByteToWideChar" => {
                let (cp, src, len, dst_at, cap) = (arg(0), arg(2), arg(3) as u32 as i32, arg(4), arg(5) as u32 as i32);
                if cp != UTF8 {
                    return Ok(None);
                }
                let bytes = match len {
                    0 => return Ok(Some(self.fail(err::INVALID_PARAMETER, 0))),
                    1.. => self.read_in(src, len as usize)?,
                    _ => {
                        let mut b = self.bytes_at(src)?;
                        b.push(0);
                        b
                    }
                };
                // Windows' own answer, into as much room as it is given; no byte gives more than a unit.
                let mut units = vec![0u16; (cap.max(0) as usize).min(bytes.len())];
                let room = if cap < 0 { cap } else { units.len() as i32 };
                // SAFETY: both are as long as is said; with no room, or less, none is written to.
                let n = unsafe { win::MultiByteToWideChar(UTF8 as u32, arg(1) as u32, bytes.as_ptr(), bytes.len() as i32, units.as_mut_ptr(), room) };
                if n == 0 {
                    self.fail_as_windows()
                } else {
                    if cap > 0 {
                        let b: Vec<u8> = units[..n as usize].iter().flat_map(|u| u.to_le_bytes()).collect();
                        self.write_all(dst_at, &b)?;
                    }
                    Some(n as u64)
                }
            }
            "WideCharToMultiByte" => {
                let (cp, src, len, dst_at, cap) = (arg(0), arg(2), arg(3) as u32 as i32, arg(4), arg(5) as u32 as i32);
                if cp != UTF8 || arg(6) != 0 || arg(7) != 0 {
                    return Ok(None);
                }
                let units: Vec<u16> = match len {
                    0 => return Ok(Some(self.fail(err::INVALID_PARAMETER, 0))),
                    1.. => {
                        let raw = self.read_in(src, 2 * len as usize)?;
                        raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
                    }
                    _ => {
                        let mut u = self.units_at(src)?;
                        u.push(0);
                        u
                    }
                };
                // The same: no unit gives more than three bytes.
                let mut text = vec![0u8; (cap.max(0) as usize).min(3 * units.len())];
                let room = if cap < 0 { cap } else { text.len() as i32 };
                let none = std::ptr::null_mut();
                // SAFETY: as above.
                let n = unsafe { win::WideCharToMultiByte(UTF8 as u32, arg(1) as u32, units.as_ptr(), units.len() as i32, text.as_mut_ptr(), room, none, none) };
                if n == 0 {
                    self.fail_as_windows()
                } else {
                    if cap > 0 {
                        self.write_all(dst_at, &text[..n as usize])?;
                    }
                    Some(n as u64)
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
                let ft = self.host.filetime(self.steps);
                // SAFETY: both point at values of the sizes the call takes.
                unsafe { win::FileTimeToSystemTime(&ft, st.as_mut_ptr()) };
                if name == "GetLocalTime" && !self.host.isolate {
                    let utc = st;
                    // SAFETY: both are the eight words a SYSTEMTIME is; no zone is the machine's own.
                    unsafe { win::SystemTimeToTzSpecificLocalTime(std::ptr::null(), utc.as_ptr(), st.as_mut_ptr()) };
                }
                let bytes: Vec<u8> = st.iter().flat_map(|w| w.to_le_bytes()).collect();
                self.write_all(arg(0), &bytes)?;
                None
            }
            // An isolated program is where the clocks are UTC's, as `GetLocalTime` has it.
            "GetDynamicTimeZoneInformation" => {
                let mut zone = [0; KEYED_ZONE];
                let mut says = 0;
                if self.host.isolate {
                    for (i, b) in "UTC".bytes().enumerate() {
                        zone[4 + 2 * i] = b;
                        zone[ZONE_KEY + 2 * i] = b;
                    }
                } else {
                    // SAFETY: `zone` has the bytes the call fills.
                    says = unsafe { win::GetDynamicTimeZoneInformation(zone.as_mut_ptr()) };
                }
                self.write_all(arg(0), &zone)?;
                Some(says as u64)
            }
            "GetTimeZoneInformationForYear" if arg(1) != 0 => {
                let ask = self.read_in(arg(1), KEYED_ZONE)?;
                let mut zone = [0; ZONE];
                // SAFETY: both have the bytes the call reads and fills.
                if unsafe { win::GetTimeZoneInformationForYear(arg(0) as u16, ask.as_ptr(), zone.as_mut_ptr()) } == 0 {
                    self.fail_as_windows()
                } else {
                    self.write_all(arg(2), &zone)?;
                    Some(1)
                }
            }
            "FileTimeToSystemTime" => {
                let ft = self.mem.load_written(arg(0), 8)?;
                let mut st = [0u16; 8];
                // SAFETY: both point at values of the sizes the call takes.
                if unsafe { win::FileTimeToSystemTime(&ft, st.as_mut_ptr()) } == 0 {
                    return Ok(Some(self.fail_as_windows()));
                }
                let bytes: Vec<u8> = st.iter().flat_map(|w| w.to_le_bytes()).collect();
                self.write_all(arg(1), &bytes)?;
                Some(1)
            }
            "SystemTimeToFileTime" => {
                let raw = self.read_in(arg(0), 16)?;
                let st: Vec<u16> = raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let mut ft = 0u64;
                // SAFETY: both point at values of the sizes the call takes.
                if unsafe { win::SystemTimeToFileTime(st.as_ptr(), &mut ft) } == 0 {
                    return Ok(Some(self.fail_as_windows()));
                }
                self.put_u64(arg(1), ft)?;
                Some(1)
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
            "GetEnvironmentStringsW" => {
                let mut vars = self.host.vars.clone();
                vars.sort_by_key(|(n, _)| super::host::capitals(n));
                // Each ends with a NUL, and the last with another.
                let all: String = vars.iter().map(|(n, v)| format!("{n}={v}\0")).collect();
                Some(self.give_new(Source::Environment, &all)?)
            }
            "FreeEnvironmentStringsW" => {
                self.free(Source::Environment, arg(0))?;
                Some(1)
            }
            "SetEnvironmentVariableW" => {
                let key = self.wide(arg(0))?;
                let value = if arg(1) == 0 { None } else { Some(self.wide(arg(1))?) };
                match self.host.set_var(&key, value.as_deref()) {
                    Ok(()) => Some(1),
                    Err(e) => self.fail(e, 0),
                }
            }
            "GetCurrentDirectoryW" | "GetCurrentDirectoryA" => {
                let cwd = self.host.cwd.clone();
                Some(if name.ends_with('W') { self.give_wide(arg(1), arg(0), &cwd)? } else { self.give_narrow(arg(1), arg(0), &cwd)? })
            }
            "SetCurrentDirectoryW" => {
                let path = self.name_at(arg(0))?;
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
                _ => {
                    self.set_error(err::INVALID_HANDLE);
                    INVALID
                }
            }),
            // The program's output is rails' to pass on: it is not a console.
            "GetConsoleMode" | "SetConsoleMode" | "SetConsoleTextAttribute" | "SetConsoleCursorPosition" | "GetConsoleScreenBufferInfo" => {
                self.fail(err::INVALID_HANDLE, 0)
            }
            "GetConsoleOutputCP" | "SetConsoleOutputCP" => self.fail(err::INVALID_HANDLE, 0),
            "SetConsoleTitleW" => Some(1),
            "WriteConsoleW" => {
                let (h, buf, n, wrote) = (arg(0), arg(1), arg(2) as u32 as usize, arg(3));
                let raw = self.read_in(buf, 2 * n)?;
                let text = String::from_utf16_lossy(&raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>());
                self.emit(h, text.as_bytes())?;
                self.put_u32(wrote, n as u64)?;
                Some(1)
            }
            // ------------------------------------------------------------ files
            "CreateFileW" | "CreateFileA" => {
                let path = if name.ends_with('W') { self.name_at(arg(0))? } else { self.narrow(arg(0))? };
                let (access, share, disposition, flags) = (arg(1) as u32, arg(2) as u32, arg(4) as u32, arg(5) as u32);
                // A folder opens only with FILE_FLAG_BACKUP_SEMANTICS, and is given only to be asked what it is
                // (no access, `OPEN_EXISTING`). A file opened for overlapped reading or like another is for what
                // rails does not make; nor does an isolated file keep attributes, or go when it is closed.
                let there = self.host.about(&path, self.steps);
                let lost = flags & 0x0400_0007 != 0 && self.host.isolate;
                let asks = access == 0 && disposition == 3 && !self.host.isolate;
                if flags & 0x4000_0000 != 0 || arg(6) != 0 || lost || flags & 0x0200_0000 != 0 && !asks && there.is_ok_and(|a| a.dir()) {
                    return Ok(None);
                }
                match self.host.open(&path, access, share, disposition, flags) {
                    Ok((f, said)) => {
                        self.set_error(said);
                        Some(self.new_handle(Handle::File(f)))
                    }
                    Err(e) => self.fail(e, INVALID),
                }
            }
            "ReadFile" => {
                let (h, buf, n, got_at) = (arg(0), arg(1), arg(2) as u32 as usize, arg(3));
                let Some(at) = self.asked_place(arg(4), h)? else { return Ok(None) };
                // Room for all it asks for, however little there is to read.
                if n > 0 {
                    self.mem.may_write(buf, n)?;
                }
                let bytes = if h == STDIN {
                    Ok(self.host.read_stdin(n))
                } else {
                    match self.handles.get_mut(&h) {
                        Some(Handle::File(f)) => match at {
                            Some(at) => self.host.read_at(f, n, at),
                            None => self.host.read(f, n),
                        },
                        _ => return Err(Stop::Finding(format!("reads with ReadFile from handle {h:#x}, which is not an open file"))),
                    }
                };
                self.placed(arg(4), bytes.as_ref().map(|b| b.len()))?;
                match bytes {
                    Ok(b) => {
                        self.write_all(buf, &b)?;
                        self.put_u32(got_at, b.len() as u64)?;
                        Some(1)
                    }
                    Err(e) => {
                        self.put_u32(got_at, 0)?;
                        self.fail(e, 0)
                    }
                }
            }
            "WriteFile" => {
                let (h, buf, n, wrote) = (arg(0), arg(1), arg(2) as u32 as usize, arg(3));
                let Some(at) = self.asked_place(arg(4), h)? else { return Ok(None) };
                let bytes = self.read_in(buf, n)?;
                let mut did = n;
                if h == STDOUT || h == STDERR {
                    self.emit(h, &bytes)?;
                } else {
                    let done = match self.handles.get_mut(&h) {
                        Some(Handle::File(f)) => match at {
                            Some(at) => self.host.write_at(f, &bytes, at),
                            None => self.host.write(f, &bytes).map(|()| n),
                        },
                        _ => return Err(Stop::Finding(format!("writes with WriteFile to handle {h:#x}, which is not an open file"))),
                    };
                    self.placed(arg(4), done.as_ref().copied())?;
                    match done {
                        Ok(n) => did = n,
                        Err(e) => {
                            self.put_u32(wrote, 0)?;
                            return Ok(Some(self.fail(e, 0)));
                        }
                    }
                }
                self.put_u32(wrote, did as u64)?;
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
            "FlushFileBuffers" if [STDOUT, STDERR].contains(&arg(0)) => Some(1),
            "FlushFileBuffers" => {
                let done = match self.handles.get(&arg(0)) {
                    Some(Handle::File(f)) => self.host.flush(f),
                    _ => Err(err::INVALID_HANDLE),
                };
                match done {
                    Ok(()) => Some(1),
                    Err(e) => self.fail(e, 0),
                }
            }
            "GetFileTime" => match self.handles.get(&arg(0)) {
                Some(Handle::File(f)) => match self.host.times(f, self.steps) {
                    Ok(times) => {
                        for (i, t) in times.into_iter().enumerate() {
                            self.put_u64(arg(i + 1), t)?;
                        }
                        Some(1)
                    }
                    Err(e) => self.fail(e, 0),
                },
                _ => self.fail(err::INVALID_HANDLE, 0),
            },
            "GetFileInformationByHandle" => {
                let told = match self.handles.get(&arg(0)) {
                    Some(Handle::File(f)) => self.host.info(f, self.steps),
                    _ => Err(err::INVALID_HANDLE),
                };
                self.told(arg(1), told)?
            }
            // FileAttributeTagInfo
            "GetFileInformationByHandleEx" if arg(1) as u32 == 9 && arg(3) as u32 >= 8 => {
                let told = match self.handles.get(&arg(0)) {
                    Some(Handle::File(f)) => self.host.tag(f),
                    _ => Err(err::INVALID_HANDLE),
                };
                self.told(arg(2), told)?
            }
            "DeviceIoControl" if arg(1) as u32 == super::host::LEADS && arg(7) == 0 => {
                let led = match self.handles.get(&arg(0)) {
                    Some(Handle::File(f)) => self.host.leads(f, arg(5) as u32 as usize),
                    _ => Err(err::INVALID_HANDLE),
                };
                match led {
                    Ok(bytes) => {
                        self.write_all(arg(4), &bytes)?;
                        self.put_u32(arg(6), bytes.len() as u64)?;
                        Some(1)
                    }
                    Err(e) => self.fail(e, 0),
                }
            }
            "CreateSymbolicLinkW" => {
                let (at, to) = (self.name_at(arg(0))?, self.name_at(arg(1))?);
                match self.host.link(&at, &to, arg(2) as u32) {
                    Ok(()) => Some(1),
                    Err(e) => self.fail(e, 0),
                }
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
                let path = if name.ends_with('W') { self.name_at(arg(0))? } else { self.narrow(arg(0))? };
                match self.host.about(&path, self.steps) {
                    Ok(a) => Some(a.marks as u64),
                    Err(e) => self.fail(e, NO_ATTRIBUTES),
                }
            }
            // Level 0 is the only one Windows has.
            "GetFileAttributesExW" if arg(1) as u32 == 0 => {
                let path = self.name_at(arg(0))?;
                match self.host.about(&path, self.steps) {
                    Ok(a) => {
                        self.write_all(arg(2), &about_bytes(&a))?;
                        Some(1)
                    }
                    Err(e) => self.fail(e, 0),
                }
            }
            "SetFileAttributesW" => {
                let path = self.name_at(arg(0))?;
                match self.host.mark(&path, arg(1) as u32) {
                    Some(Ok(())) => Some(1),
                    Some(Err(e)) => self.fail(e, 0),
                    None => return Ok(None),
                }
            }
            // Where the name begins in it is not told.
            "GetFullPathNameW" if arg(3) == 0 => {
                let path = self.name_at(arg(0))?;
                if path.trim_end_matches(' ').is_empty() {
                    self.fail(err::INVALID_NAME, 0)
                } else {
                    let (full, room) = self.host.full_and_room(&path);
                    if arg(1) < room { Some(room) } else { Some(self.give_wide(arg(2), arg(1), &full)?) }
                }
            }
            "GetComputerNameW" => {
                let name = self.host.computer();
                let room = self.mem.load_written(arg(1), 4)?;
                let given = self.give_wide(arg(0), room, &name)?;
                self.mem.store(arg(1), 4, given, 0xFF)?;
                if given < room { Some(1) } else { self.fail(err::BUFFER_OVERFLOW, 0) }
            }
            "DeleteFileW" | "DeleteFileA" | "CreateDirectoryW" | "CreateDirectoryA" | "RemoveDirectoryW" | "RemoveDirectoryA" => {
                let path = if name.ends_with('W') { self.name_at(arg(0))? } else { self.narrow(arg(0))? };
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
            // Moved when Windows next starts (4) is not now.
            "MoveFileExW" if arg(2) & !0xB != 0 => return Ok(None),
            "MoveFileExW" | "MoveFileW" | "CopyFileW" => {
                let (from, to) = (self.name_at(arg(0))?, self.name_at(arg(1))?);
                let done = match name {
                    "MoveFileExW" => self.host.rename(&from, &to, arg(2) as u32),
                    "MoveFileW" => self.host.rename(&from, &to, 2),
                    _ => self.host.copy(&from, &to, arg(2) != 0),
                };
                match done {
                    Ok(()) => {
                        if name == "CopyFileW" {
                            self.set_error(0);
                        }
                        Some(1)
                    }
                    Err(e) => self.fail(e, 0),
                }
            }
            "FindFirstFileW" | "FindFirstFileA" => {
                let w = name.ends_with('W');
                let pattern = if w { self.name_at(arg(0))? } else { self.narrow(arg(0))? };
                // A folder is not found by its name with a slash after it, unless it is a drive's root.
                let bare = pattern.trim_end_matches(['\\', '/']);
                if pattern.is_empty() {
                    return Ok(Some(self.fail(err::PATH_NOT_FOUND, INVALID)));
                }
                if bare.len() < pattern.len() && !bare.is_empty() && !bare.ends_with(':') {
                    return Ok(Some(self.fail(err::INVALID_PARAMETER, INVALID)));
                }
                // Whole, as any path is made: `d\..\*`, and `C:*`, which is in the folder the program is in.
                let whole = self.host.resolve(&pattern);
                let (dir, glob) = whole.rsplit_once('\\').unwrap_or(("", &whole));
                let dotted = pattern.ends_with('.');
                // The folder of `\*` and of `C:\*` is the root, and not the current folder of a drive.
                let dir = &if dir.is_empty() || dir.ends_with(':') { format!("{dir}\\") } else { dir.to_string() };
                match self.host.list(dir, self.steps) {
                    Ok(list) => {
                        let mut found: Vec<(String, About)> = Vec::new();
                        // A folder other than a drive's root lists itself and its parent first.
                        if !self.host.is_root(dir) {
                            // By their own names, since one begun with `\\?\` has no `.` and `..` in it.
                            for (own, at) in [(".", dir.clone()), ("..", self.host.above(dir))] {
                                if let Ok(about) = self.host.about(&at, self.steps) {
                                    found.push((own.into(), about));
                                }
                            }
                        }
                        found.extend(list);
                        // `..` is there whenever `.` is.
                        found.retain(|(n, _)| matches(glob, dotted, if n == ".." { "." } else { n }));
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

    /// Where the `OVERLAPPED` at `over`, if there is one, has a call on `h` read or write. `None` for what rails
    /// does not do: one with an event to set, and one for a standard stream.
    fn asked_place(&mut self, over: u64, h: u64) -> Result<Option<Option<u64>>, Stop> {
        if over == 0 {
            return Ok(Some(None));
        }
        let (at, event) = (self.mem.load_written(over + 16, 8)?, self.mem.load_written(over + 24, 8)?);
        Ok((event == 0 && ![STDIN, STDOUT, STDERR].contains(&h)).then_some(Some(at)))
    }

    /// How that went, in the first two words of the `OVERLAPPED`: what kind of end it had, and how many bytes.
    fn placed(&mut self, over: u64, did: Result<usize, &u32>) -> Result<(), Stop> {
        if over == 0 {
            return Ok(());
        }
        // STATUS_END_OF_FILE, and STATUS_PENDING, which Windows leaves there with every other error.
        let (status, n) = match did {
            Ok(n) => (0, Some(n)),
            Err(&err::HANDLE_EOF) => (0xC000_0011, Some(0)),
            Err(_) => (0x103, None),
        };
        self.put_u64(over, status)?;
        if let Some(n) = n { self.put_u64(over + 8, n as u64) } else { Ok(()) }
    }

    /// What Windows tells of an open file, into the words at `at`; or why not.
    fn told<const N: usize>(&mut self, at: u64, words: Result<[u32; N], u32>) -> Result<Option<u64>, Stop> {
        Ok(match words {
            Ok(words) => {
                self.write_all(at, &words.map(u32::to_le_bytes).concat())?;
                Some(1)
            }
            Err(e) => self.fail(e, 0),
        })
    }

    /// `text` and its NUL in a block of its own from `source`.
    pub(super) fn give_new(&mut self, source: Source, text: &str) -> Result<u64, Stop> {
        let units = text.encode_utf16().count() as u64 + 1;
        let at = self.alloc(source, 2 * units, false)?;
        self.give_wide(at, units, text)?;
        Ok(at)
    }

    /// The time zones Windows knows (`advapi32.dll`), and their rules in its registry.
    fn zones(&mut self, name: &str, args: &[(u64, u8)]) -> Result<Option<Option<u64>>, Stop> {
        let arg = |i: usize| args.get(i).map_or(0, |a| a.0);
        let told = match name {
            "EnumDynamicTimeZoneInformation" => {
                let mut zone = [0; KEYED_ZONE];
                // SAFETY: `zone` has the bytes the call fills.
                let says = unsafe { win::EnumDynamicTimeZoneInformation(arg(0) as u32, zone.as_mut_ptr()) };
                if says == 0 {
                    self.write_all(arg(1), &zone)?;
                }
                says
            }
            "RegOpenKeyExW" if arg(0) == LOCAL_MACHINE && arg(2) as u32 == 0 && arg(3) == KEY_READ => {
                let mut path = self.units_at(arg(1))?;
                let rest = String::from_utf16_lossy(&path).to_lowercase();
                if rest.strip_prefix(ZONES).is_none_or(|r| !r.is_empty() && !r.starts_with('\\')) {
                    return Ok(None);
                }
                path.push(0);
                let mut key = 0;
                // SAFETY: `path` ends with a NUL.
                let says = unsafe { win::RegOpenKeyExW(LOCAL_MACHINE as isize, path.as_ptr(), 0, KEY_READ as u32, &mut key) };
                if says == 0 {
                    let h = self.new_handle(Handle::Key(key));
                    self.put_u64(arg(4), h)?;
                }
                says
            }
            "RegQueryValueExW" => {
                let Some(Handle::Key(key)) = self.handles.get(&arg(0)) else { return Ok(None) };
                let key = *key;
                let mut value = self.units_at(arg(1))?;
                value.push(0);
                let mut size = if arg(5) == 0 { 0 } else { u32::from_le_bytes(self.read_in(arg(5), 4)?.try_into().expect("four bytes were read")) };
                let (mut kind, mut data) = (0, vec![0; size as usize]);
                let into = if arg(4) == 0 { std::ptr::null_mut() } else { data.as_mut_ptr() };
                // SAFETY: the key is open, the name ends with a NUL, and `data` has `size` bytes.
                let says = unsafe { win::RegQueryValueExW(key, value.as_ptr(), std::ptr::null(), &mut kind, into, &mut size) };
                if says == 0 && arg(4) != 0 {
                    self.write_all(arg(4), &data[..size as usize])?;
                }
                // Told too where there was no room: how much there must be.
                const MORE_DATA: u32 = 234;
                if says == 0 || says == MORE_DATA {
                    self.put_u32(arg(3), kind as u64)?;
                    self.put_u32(arg(5), size as u64)?;
                }
                says
            }
            "RegCloseKey" => match self.handles.remove(&arg(0)) {
                // SAFETY: rails opened it, and has not closed it.
                Some(Handle::Key(key)) => unsafe { win::RegCloseKey(key) },
                _ => return Err(Stop::Finding(format!("closes registry key {:#x}, which is not open: never opened, or closed already", arg(0)))),
            },
            _ => return Ok(None),
        };
        Ok(Some(Some(told as u64)))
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
        let at = self.give_new(Source::CoTask, &path)?;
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
            self.refuse(size)?;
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

    /// A block of `size` bytes is more than rails can check: Windows' refusal, where the machine has not so
    /// much to give either, or else the end of the run (BUG 781).
    fn refuse(&mut self, size: u64) -> Result<(), Stop> {
        let mut status = [0u8; 64];
        status[0..4].copy_from_slice(&64u32.to_le_bytes());
        // SAFETY: `status` is a MEMORYSTATUSEX, its length set.
        unsafe { win::GlobalMemoryStatusEx(status.as_mut_ptr()) };
        // What can still be committed; so much there is on the machine a program sees isolated.
        let left = if self.host.isolate { 24 << 30 } else { u64::from_le_bytes(status[32..40].try_into().expect("eight bytes")) };
        self.set_error(err::NOT_ENOUGH_MEMORY);
        if size > left {
            return Ok(());
        }
        let why = format!("the program asks for a block of {:.1} GB, and rails checks none over 2 GB", size as f64 / (1u64 << 30) as f64);
        Err(Stop::End(Box::new(super::machine::End::Limit { why, stack: self.stack() })))
    }

    /// Windows is told no size when `std`'s heap gives the block at `p` back, or resizes it in `by`,
    /// but `by` was: it must be the block's. A wrong address is told by what comes after.
    fn size_given(&self, p: u64, by: &str, does: &str) -> Result<(), Stop> {
        let (Some(given), Some(b)) = (self.given_to(by), self.mem.block(p)) else { return Ok(()) };
        let (user, size) = (given[1], given[2]);
        // An empty block has one byte. One aligned to more than 16 is handed out that far into what
        // Windows gave, which has 8 bytes more, and may have been made shorter where it is.
        let n = b.bytes.len() as u64;
        let (n, right) = match user.wrapping_sub(p) {
            0 => (n, n == size.max(1)),
            before => match n.checked_sub(before.saturating_add(8)) {
                Some(n) => (n, size <= n),
                None => return Ok(()),
            },
        };
        if p & 0xFFFF_FFFF != 0 || right {
            return Ok(());
        }
        Err(Stop::Finding(format!("{does} {} of {n} bytes as one of {size} bytes; it was made in {}", b.kind.describe(), b.made)))
    }

    /// The block `source` made at `p` freed; a null `p` frees nothing.
    fn free(&mut self, source: Source, p: u64) -> Result<(), Stop> {
        if p != 0 {
            let at = self.place();
            let raced = self.race.as_ref().and_then(|r| r.frees(self.cur, p)).map(|r| self.race_message(r, "frees"));
            self.mem.free(p, source, at).map_err(Stop::Finding)?;
            if let Some(raced) = raced {
                return Err(Stop::Finding(raced));
            }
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
            let why = why.replacen("frees", "reallocates", 1).replacen(" a second time", " after it was freed", 1).replacen(" and first freed in ", " and freed in ", 1);
            return Err(Stop::Finding(why));
        };
        if size as usize <= old && !may_move {
            self.mem.shrink(p, size as usize);
            return Ok(p);
        }
        if size > LARGEST {
            self.refuse(size)?;
            return Ok(0);
        }
        if !may_move {
            self.set_error(err::NOT_ENOUGH_MEMORY);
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
    fn find_data(&mut self, at: u64, e: &(String, About), wide: bool) -> Result<(), Stop> {
        let (name, about) = e;
        let mut data = vec![0u8; if wide { 592 } else { 320 }];
        data[0..36].copy_from_slice(&about_bytes(about));
        data[36..40].copy_from_slice(&about.tag.to_le_bytes());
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

/// What is found at a path, as WIN32_FILE_ATTRIBUTE_DATA and WIN32_FIND_DATA begin.
fn about_bytes(a: &About) -> [u8; 36] {
    let mut b = [0; 36];
    b[..4].copy_from_slice(&a.marks.to_le_bytes());
    for (i, t) in a.times.iter().enumerate() {
        b[4 + 8 * i..12 + 8 * i].copy_from_slice(&t.to_le_bytes());
    }
    b[28..32].copy_from_slice(&((a.size >> 32) as u32).to_le_bytes());
    b[32..].copy_from_slice(&(a.size as u32).to_le_bytes());
    b
}

/// Whether `name` matches a `FindFirstFile` pattern, as Windows compares names: letters in either case.
/// `dotted` is for one written with a dot at its end, which the path made whole has lost.
fn matches(pattern: &str, dotted: bool, name: &str) -> bool {
    // `*.*` matches every name, those without a dot too.
    if pattern == "*.*" {
        return true;
    }
    // The rules of MS-DOS, in letters that no name has: `<` is a `*` as far as the last dot, `>` a `?`
    // that also passes over a dot or the end, and `"` a dot or the end. So `a.*` finds `a`.
    let mut p = super::host::capitals(pattern);
    let is = |u: u16, c: u8| u == c as u16;
    for i in 0..p.len() {
        let wild = is(p[i], b'*') || is(p[i], b'?');
        if i > 0 && wild && is(p[i - 1], b'.') {
            p[i - 1] = b'"' as u16;
        }
        if i > 0 && is(p[i], b'.') && is(p[i - 1], b'*') {
            p[i - 1] = b'<' as u16;
        }
        if is(p[i], b'?') {
            p[i] = b'>' as u16;
        }
    }
    if let Some(last) = p.last_mut().filter(|last| dotted && is(**last, b'*')) {
        *last = b'<' as u16;
    }
    let n = super::host::capitals(name);
    let text = |of: &[u16]| win::Text { len: 2 * of.len() as u16, room: 2 * of.len() as u16, at: of.as_ptr() };
    // SAFETY: both texts are here until it answers, and it only reads them.
    unsafe { win::RtlIsNameInExpression(&text(&p), &text(&n), 1, std::ptr::null()) != 0 }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn find_patterns_match_as_windows_does() {
        assert!(matches("*", false, "a.txt") && matches("*.*", false, "noext") && matches("*.TXT", false, "a.txt"));
        assert!(matches("a?c", false, "abc") && !matches("a?c", false, "ac") && !matches("*.str", false, "a.txt"));
        assert!(matches("*a*b", false, "xaabab") && matches("a**", false, "a"));
        // `?` is a letter or, after the last one, none.
        assert!(matches("*ab?", false, "abab") && !matches("*ab?", false, "ababcd"));
        // BUG 630: letters by Windows' own table, and `?` one UTF-16 unit.
        assert!(matches("é*", false, "É.txt") && matches("??", false, "😀") && !matches("?", false, "😀"));
        // BUG 935: a dot may be the name's end, and a dot last in the pattern is one the name has not.
        assert!(matches("b.*", false, "b") && matches("b?", false, "b") && !matches("b.*", false, "bc"));
        assert!(matches("*", true, "noext") && !matches("*", true, "a.txt") && matches("*.x", false, "a.b.x"));
        // BUG 619: each star was tried at every place the others were.
        assert!(!matches(&("*a".repeat(20) + "b"), false, &"a".repeat(200)));
    }
}
