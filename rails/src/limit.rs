//! How much memory rails may take. Checking a program keeps far more than the program does (each
//! block's bytes and which of them were written, where each block was made and freed, and with
//! `threads` the last accesses of every byte), so a long test could otherwise take the whole
//! machine. Rails watches its own use and ends a run that passes its limit, reported as not
//! checked to the end (`Machine::go`); and it asks Windows to refuse it memory a quarter past
//! that, should anything grow between two looks.

/// The limit when `--max-memory` does not give one: half the machine's memory.
pub fn default_limit() -> u64 {
    physical_memory().map_or(4 << 30, |total| total / 2)
}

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

#[repr(C)]
#[derive(Default)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_usage: usize,
}

#[repr(C)]
#[derive(Default)]
struct BasicLimits {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
#[derive(Default)]
struct ExtendedLimits {
    basic: BasicLimits,
    io: [u64; 6],
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

/// `JOB_OBJECT_LIMIT_PROCESS_MEMORY`, and `JobObjectExtendedLimitInformation`.
const LIMIT_PROCESS_MEMORY: u32 = 0x100;
const EXTENDED_LIMIT_INFORMATION: i32 = 9;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalMemoryStatusEx(status: *mut u8) -> i32;
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
    fn GetCurrentProcess() -> isize;
    fn CreateJobObjectW(attributes: *const u8, name: *const u16) -> isize;
    fn SetInformationJobObject(job: isize, class: i32, info: *const u8, length: u32) -> i32;
    fn AssignProcessToJobObject(job: isize, process: isize) -> i32;
}

/// The machine's physical memory, in bytes.
fn physical_memory() -> Option<u64> {
    let mut s = MemoryStatus { length: std::mem::size_of::<MemoryStatus>() as u32, ..Default::default() };
    // SAFETY: `s` is a MEMORYSTATUSEX with its length set, as the call asks.
    (unsafe { GlobalMemoryStatusEx((&mut s as *mut MemoryStatus).cast()) } != 0).then_some(s.total_physical)
}

/// The memory rails has committed, in bytes.
pub fn used() -> u64 {
    let mut c = ProcessMemoryCounters { cb: std::mem::size_of::<ProcessMemoryCounters>() as u32, ..Default::default() };
    // SAFETY: `c` is a PROCESS_MEMORY_COUNTERS_EX with its size given, for this process.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0 { c.private_usage as u64 } else { 0 }
}

/// Ask Windows to refuse this process (and the programs it starts) more than `bytes`. Best
/// effort: without it, rails' own look at its use still ends a run in time.
pub fn cap(bytes: u64) {
    let mut info = ExtendedLimits::default();
    info.basic.limit_flags = LIMIT_PROCESS_MEMORY;
    info.process_memory_limit = bytes.min(usize::MAX as u64) as usize;
    // SAFETY: a new unnamed job, given a JOBOBJECT_EXTENDED_LIMIT_INFORMATION of its own size,
    // and this process put in it; a failure leaves the process as it was.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job == 0 {
            return;
        }
        if SetInformationJobObject(job, EXTENDED_LIMIT_INFORMATION, (&info as *const ExtendedLimits).cast(), std::mem::size_of::<ExtendedLimits>() as u32) != 0 {
            AssignProcessToJobObject(job, GetCurrentProcess());
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_machine_and_rails_use_are_read() {
        assert!(super::default_limit() >= 1 << 28);
        assert!(super::used() > 0);
        assert_eq!(std::mem::size_of::<super::ExtendedLimits>(), 144);
    }
}
