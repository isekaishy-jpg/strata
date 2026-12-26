//! `--native-calls` (REFERENCE.md §12): a foreign call rails has no shim for, made for real. Rails'
//! memory is its own, so each block the call is handed (an argument that is an address in one) is
//! copied into real memory for the call, the argument pointing into the copy, and copied back once
//! it returns; from then on the block counts as written, and the report lists it as handed to
//! foreign code and not checked, unless it may only be read and was not written to. What rails cannot hand over stops the run, naming why: one of the
//! program's functions (a callback), a handle rails made itself, memory that holds an address (a
//! copy's would still be rails'), a float (which travels in other registers). An address foreign code gives back points into real memory rails cannot see, so a
//! read through it ends the run as unchecked rather than as a finding.

use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use super::machine::{Machine, Stop};
use super::memory::{EXTERN_TAG, HANDLE_TAG, TAG_MASK};

mod win {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn LoadLibraryExW(name: *const u16, file: usize, flags: u32) -> usize;
        pub fn GetProcAddress(module: usize, name: *const i8) -> usize;
        pub fn GetLastError() -> u32;
        pub fn SetLastError(code: u32);
    }
}

/// What a DLL the program brings needs is looked for in its folder first, as `std.dlls` has it.
const IN_ITS_FOLDER: u32 = 0x100 | 0x1000;

/// Foreign functions found, by DLL and name.
#[derive(Default)]
pub struct Natives {
    found: HashMap<(String, String), usize>,
}

/// Call the function at `f` with `args` as the Windows x64 convention passes integers.
///
/// # Safety
/// `f` must be a function taking `args.len()` integer arguments and returning one, or nothing.
unsafe fn call(f: usize, a: &[u64]) -> u64 {
    type F0 = unsafe extern "system" fn() -> u64;
    type F4 = unsafe extern "system" fn(u64, u64, u64, u64) -> u64;
    type F8 = unsafe extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64;
    type F12 = unsafe extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;
    let g = |i: usize| a.get(i).copied().unwrap_or(0);
    // SAFETY: the caller's; a function given more arguments than it takes ignores the rest, as the
    // convention has the caller clean the stack and keep room for four in registers.
    unsafe {
        match a.len() {
            0 => std::mem::transmute::<usize, F0>(f)(),
            1..=4 => std::mem::transmute::<usize, F4>(f)(g(0), g(1), g(2), g(3)),
            5..=8 => std::mem::transmute::<usize, F8>(f)(g(0), g(1), g(2), g(3), g(4), g(5), g(6), g(7)),
            _ => std::mem::transmute::<usize, F12>(f)(g(0), g(1), g(2), g(3), g(4), g(5), g(6), g(7), g(8), g(9), g(10), g(11)),
        }
    }
}

impl Machine<'_> {
    /// What `v` is that means nothing outside rails: a function's address or a handle, as rails gives
    /// them out. Any other number is only a number: -1 is what many calls take for "to the end".
    fn of_rails_own(&self, v: u64) -> Option<&'static str> {
        if self.code_of(v).is_some() {
            Some("one of the program's functions, which rails cannot hand to foreign code")
        } else if v & TAG_MASK == EXTERN_TAG && ((v & !TAG_MASK) as usize) < self.ir.externs.len() {
            Some("a foreign function's address")
        } else if v & TAG_MASK == HANDLE_TAG && self.handles.contains_key(&v) {
            Some("a handle rails made itself")
        } else {
            None
        }
    }

    /// Whether `bytes`, of a block handed over, hold an address of rails' own: followed by foreign
    /// code, it would lead nowhere.
    fn holds_an_address(&self, bytes: &[u8]) -> bool {
        bytes.as_chunks::<8>().0.iter().map(|w| u64::from_le_bytes(*w)).filter(|v| *v != 0).any(|v| {
            self.of_rails_own(v).is_some() || self.mem.block(v).is_some_and(|b| (v & 0xFFFF_FFFF) as usize <= b.bytes.len())
        })
    }

    /// Make the call `name` from `dll`, which is at `own` where the program brings it, for real, with
    /// `args`; `floats` says the call has a float argument or result. `None` when rails cannot.
    pub(super) fn native_call(&mut self, dll: &str, own: Option<&Path>, name: &str, args: &[(u64, u8)], floats: bool) -> Result<Option<u64>, Stop> {
        let refuse = |why: String| Err(Stop::End(Box::new(super::machine::End::Foreign { call: format!("`{name}` from {dll}, {why}"), stack: Vec::new() })));
        if floats {
            return refuse("whose floats rails cannot pass to foreign code".to_string());
        }
        if args.len() > 12 {
            return refuse("which takes more arguments than rails passes to foreign code".to_string());
        }
        let key = (own.map_or_else(|| dll.to_ascii_lowercase(), |path| path.to_string_lossy().into_owned()), name.to_string());
        let f = match self.natives.found.get(&key) {
            Some(&f) => f,
            None => {
                let Ok(n) = CString::new(name) else { return Ok(None) };
                let from: &OsStr = own.map_or(OsStr::new(dll), |path| path.as_os_str());
                let from: Vec<u16> = from.encode_wide().chain([0]).collect();
                // SAFETY: a name ended by a 0.
                let module = unsafe { win::LoadLibraryExW(from.as_ptr(), 0, if own.is_some() { IN_ITS_FOLDER } else { 0 }) };
                // SAFETY: as above; `module` was given by LoadLibraryExW, or is 0, which fails.
                let f = if module == 0 { 0 } else { unsafe { win::GetProcAddress(module, n.as_ptr()) } };
                if f == 0 {
                    return refuse("which rails could not find to call for real".to_string());
                }
                self.natives.found.insert(key, f);
                f
            }
        };
        // Each block handed over, copied into real memory for the call.
        let mut copies: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut real = Vec::with_capacity(args.len());
        for &(v, _) in args {
            if let Some(what) = self.of_rails_own(v) {
                return refuse(format!("handing it {what}"));
            }
            let block = v & !0xFFFF_FFFF;
            if v != 0 && self.mem.block(v).is_some() {
                let at = match copies.iter().position(|(b, _)| *b == block) {
                    Some(at) => at,
                    None => {
                        let size = self.mem.block(v).unwrap().bytes.len();
                        let (bytes, _) = self.mem.read_bytes(block, size)?;
                        if self.holds_an_address(&bytes) {
                            let what = self.mem.block(v).unwrap().kind.describe();
                            return refuse(format!("handing it {what}, which holds an address rails cannot hand to foreign code"));
                        }
                        copies.push((block, bytes));
                        copies.len() - 1
                    }
                };
                real.push(copies[at].1.as_mut_ptr() as u64 + (v - block));
            } else {
                real.push(v);
            }
        }
        // SAFETY: the program declared the function with these integer arguments; the blocks it is
        // handed are real memory of their sizes for the length of the call. What it says of a failure is this
        // thread's, which finds what was said before where the call says nothing.
        let (r, said) = unsafe {
            win::SetLastError(self.threads[self.cur].last_error);
            (call(f, &real), win::GetLastError())
        };
        self.threads[self.cur].last_error = said;
        for (block, bytes) in copies {
            // What may only be read is as it was, unless the call wrote to it: refused below.
            if self.mem.block(block).is_some_and(|b| !b.writable && b.bytes == bytes) {
                continue;
            }
            let made = self.mem.block(block).map(|b| (b.kind.describe(), b.made.clone()));
            self.mem.write_bytes(block, &bytes, &vec![1; bytes.len()])?;
            if let Some((what, made)) = made {
                let note = format!("{what} of {} bytes, made in {made}, handed to `{name}` from {dll}", bytes.len());
                if !self.unchecked.contains(&note) {
                    self.unchecked.push(note);
                }
            }
        }
        self.went_native = true;
        Ok(Some(r))
    }
}
