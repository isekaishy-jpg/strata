//! One build at a time of what goes in one place. A program is written, recorded and given its files
//! step by step, and a second `strata build` or `strata run` of the project in the middle of that, from
//! an editor or another terminal, would find half of it (BUG 747): it waits, and then finds the project
//! up to date. A kit store is changed by one at a time likewise.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::path::Path;

use crate::locate;
use crate::module::content_hash;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: *mut c_void, owned: i32, name: *const u16) -> *mut c_void;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    fn ReleaseMutex(mutex: *mut c_void) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

#[cfg(windows)]
const WAIT_TIMEOUT: u32 = 258;
#[cfg(windows)]
const INFINITE: u32 = u32::MAX;

/// Held while something is made or changed, and given up as it is dropped, by the thread that took it. Windows
/// keeps it, by a name: there is no file of it, and one whose holder was stopped is free.
pub struct Turn {
    mutex: *mut c_void,
    of_this_thread: PhantomData<*mut ()>,
}

impl Turn {
    /// The turn to make or change what is at `place`, once no other process has it; `waiting` is called
    /// where one does. None where Windows gives none: the work then goes on without.
    pub(super) fn at(place: &Path, waiting: &mut dyn FnMut()) -> Option<Turn> {
        // Its folder may not be there yet: by the whole path, in one case, as Windows compares names.
        let whole = std::path::absolute(place).ok()?;
        let name = format!("strata-turn-{:016x}", content_hash(locate::plain(&whole).to_string_lossy().to_lowercase().as_bytes()));
        #[cfg(windows)]
        {
            let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: the name ends with a 0 and is there for the call; the handle is checked, and is
            // closed only when the `Turn` that holds it goes.
            unsafe {
                let mutex = CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr());
                if mutex.is_null() {
                    return None;
                }
                if WaitForSingleObject(mutex, 0) == WAIT_TIMEOUT {
                    waiting();
                    WaitForSingleObject(mutex, INFINITE);
                }
                Some(Turn { mutex, of_this_thread: PhantomData })
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (name, waiting);
            None
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: the handle is open, and this thread, which `Turn` cannot leave, has the mutex.
        unsafe {
            ReleaseMutex(self.mutex);
            CloseHandle(self.mutex);
        }
    }
}
