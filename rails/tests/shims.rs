//! The foreign calls rails makes itself (REFERENCE.md §12): threads, files, the environment and time,
//! `--isolate`, and `--native-calls`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// Run `source` under `strata-rails --memory` with `extra` options: exit code, output, errors.
fn rails(name: &str, source: &str, extra: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("strata_rails_shim_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.str"), source).unwrap();
    let r = run_in(&dir, "p.str", extra);
    let _ = fs::remove_dir_all(&dir);
    r
}

fn run_in(dir: &Path, file: &str, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec!["--memory", "--exact"];
    let (before, after): (Vec<&str>, Vec<&str>) = match extra.iter().position(|a| *a == "--") {
        Some(at) => (extra[..at].to_vec(), extra[at..].to_vec()),
        None => (extra.to_vec(), Vec::new()),
    };
    args.extend(before);
    args.push(file);
    args.extend(after);
    let out = Command::new(RAILS)
        .args(&args)
        .current_dir(dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

#[test]
fn std_sync_runs_its_threads_locks_conditions_events_and_semaphores_on_rails() {
    // std.sync's own tests: threads waiting on a condition variable, an event and a semaphore,
    // time limits that run out, try_lock, joins with a time limit.
    let (code, _, err) = run_in(&home().join("std"), "sync.str", &["--test"]);
    assert_eq!(code, 0, "{err}");
    // Each test in a run of its own, through the test runner's protocol.
    assert!(err.contains("rails memory: test \"try_lock takes a free mutex and not a held one\" ... ok"), "{err}");
    assert!(err.contains("rails memory: 11 tests: 11 clean, 0 with findings, 0 failed on their own, 0 not checked to the end"), "{err}");
}

const TWO_LOCKS: &str = "use std.sync\n\n\
    type Pair = {\n    a: sync.Mutex = sync.Mutex {},\n    b: sync.Mutex = sync.Mutex {},\n    go: sync.Event = sync.Event {},\n}\n\n\
    fn other(arg: *u8) -> u32 {\n    let p = arg as *Pair\n    p.b.lock()\n    p.go.set()\n    p.a.lock()\n    p.a.unlock()\n    p.b.unlock()\n    return 0\n}\n\n\
    up fn main() -> i64 {\n    var p = Pair {}\n    p.a.lock()\n    var t = sync.spawn(other, (&p) as *u8)\n    p.go.wait()\n    p.b.lock()\n    t.join()\n    return 0\n}\n";

#[test]
fn threads_that_wait_for_each_other_are_a_deadlock_named_with_where_each_waits() {
    let (code, _, err) = rails("deadlock", TWO_LOCKS, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: finding: the program deadlocks: every thread waits for another, and none can go on: "), "{err}");
    assert!(err.contains("thread 4 waits for a lock thread 8 holds, in Mutex.lock (sync.str:"), "{err}");
    assert!(err.contains("thread 8 waits for a lock thread 4 holds, in Mutex.lock (sync.str:"), "{err}");
    assert!(err.contains("called from other (p.str:13)") && err.contains("called from main (p.str:24)"), "{err}");
}

#[test]
fn locks_and_allocators_are_checked_as_they_are_used() {
    let src = "use std.sync\n\nfn unlocker(arg: *u8) -> u32 {\n    let m = arg as *sync.Mutex\n    m.unlock()\n    return 0\n}\n\n\
               up fn main() -> i64 {\n    var m = sync.Mutex {}\n    m.lock()\n    var t = sync.spawn(unlocker, (&m) as *u8)\n    t.join()\n    return 0\n}\n";
    let (_, _, err) = rails("unlock", src, &[]);
    assert!(err.contains("rails memory: finding: the program releases a lock thread 4 holds, not this one (on thread 8)"), "{err}");
    let src = "extern \"kernel32.dll\" fn LocalAlloc(flags: u32, bytes: u64) -> ?*u8\n\
               extern \"kernel32.dll\" fn GetProcessHeap() -> ?*u8\n\
               extern \"kernel32.dll\" fn HeapFree(heap: ?*u8, flags: u32, ptr: ?*u8) -> i32\n\n\
               up fn main() -> i64 {\n    let p = LocalAlloc(0, 16)\n    let _ = HeapFree(GetProcessHeap(), 0, p)\n    return 0\n}\n";
    let (_, _, err) = rails("mismatch", src, &[]);
    assert!(
        err.contains("rails memory: finding: the program frees a block from LocalAlloc with HeapFree, which LocalAlloc made and LocalFree must free; it was made in main (p.str:6)"),
        "{err}"
    );
}

const FILES: &str = "use std.fs\nuse std.env\nuse std.io\nuse std.mem\nuse std.time\n\n\
    up fn main() -> i64 {\n\
    \x20   var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n\
    \x20   let argv = env.args(&a)\n    loop i in 1..argv.len {\n        io.println(argv.ptr[i])\n    }\n\
    \x20   let path = env.get(\"PATH\", &a) catch { return 9 }\n    io.println(if path == null { \"no PATH\" } else { \"a PATH\" })\n\
    \x20   let _ = fs.write_file(\"note.txt\", \"kept\") catch { return 8 }\n\
    \x20   let back = fs.read_text(\"note.txt\", &a) catch { return 7 }\n    io.println(back)\n\
    \x20   io.println_i64(time.now_ns() / 1000000000)\n    return 0\n}\n";

#[test]
fn an_isolated_program_has_an_empty_host_and_a_fixed_clock() {
    let (code, out, err) = rails("isolate", FILES, &["--isolate", "--", "one", "two words"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: the program ended with exit code 0"), "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(&lines[..4], &["one", "two words", "no PATH", "kept"], "{out}");
    // The same run, the same time: an isolated clock starts at a fixed time.
    let (_, again, _) = rails("isolate2", FILES, &["--isolate", "--", "one", "two words"]);
    assert_eq!(out, again);
    // Not isolated, it sees the host's.
    let (code, out, err) = rails("host", FILES, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("a PATH\nkept\n"), "{out}");
}

#[test]
fn what_only_the_exact_engine_has_asks_for_it() {
    let dir = std::env::temp_dir().join(format!("strata_rails_shim_engine_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.str"), FILES).unwrap();
    let out = Command::new(RAILS)
        .args(["--memory", "--isolate", "p.str", "--", "a b\\", "c\\\"d", "e\\"])
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    // And each argument comes as it was given.
    assert!(text.starts_with("a b\\\nc\\\"d\ne\\\nno PATH\nkept\n"), "{text}{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn debug_build_is_one_thing_in_constants_and_when_the_program_runs() {
    // The block is made as large as the constant says and given back as the program reckons it.
    let src = "use std.io\nuse std.mem\n\nfn edge() -> i64 { return if debug_build() { 16 } else { 0 } }\nlet EDGE = edge()\n\n\
               up fn main() -> i64 {\n    let p = mem.alloc_array[u8](&mem.heap, 64 + EDGE)\n    p[0] = 1\n\
               \x20   mem.free_array[u8](&mem.heap, p, 64 + (if debug_build() { 16 } else { 0 }))\n\
               \x20   io.println(if EDGE == edge() && $edge() == edge() { \"one\" } else { \"two\" })\n    return 0\n}\n";
    for engine in [&[][..], &["--strict"][..]] {
        let (code, out, err) = rails("told", src, engine);
        assert_eq!((code, out.as_str()), (0, "one\n"), "{err}");
    }
}

#[test]
fn a_path_from_the_root_and_one_of_a_network_are_found() {
    let src = "use std.fs\nuse std.io\n\nup fn main() -> i64 {\n\
               \x20   loop p in [\"\\\\Windows\", \"/Windows\", \"\\\\\\\\?\\\\C:\\\\Windows\", \"C:\\\\Windows\\\\\"][..] {\n        io.println(if fs.is_dir(p) { \"there\" } else { \"gone\" })\n    }\n    return 0\n}\n";
    let (code, out, err) = rails("roots", src, &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "there\nthere\nthere\nthere\n", "{err}");
}

#[test]
fn a_time_limit_runs_out_beside_a_thread_that_never_waits() {
    // On a condition variable, and on a handle.
    let wait = |ask: &str| {
        format!(
            "use std.sync\nuse std.atomic\n\n\
             extern \"kernel32.dll\" fn CreateEventW(sec: ?*u8, manual: i32, set: i32, name: ?*u8) -> ?*u8\n\
             extern \"kernel32.dll\" fn WaitForSingleObject(h: ?*u8, ms: u32) -> u32\n\n\
             type Shared = {{ go: sync.Event = sync.Event {{}}, late: u32 = 0 }}\n\n\
             fn waiter(p: *u8) -> u32 {{\n    let s = p as *Shared\n    {ask}\n    atomic.store(&s.late, 1 as u32, atomic.Order.SeqCst)\n    return 0\n}}\n\n\
             up fn main() -> i64 {{\n    var s = Shared {{}}\n    var t = sync.spawn(waiter, &s as *u8)\n    \
             loop atomic.load(&s.late, atomic.Order.SeqCst) == 0 {{\n        atomic.spin_hint()\n    }}\n    t.join()\n    return 5\n}}\n"
        )
    };
    for (name, ask) in [("limit_cond", "let _ = s.go.wait_within(5)"), ("limit_handle", "let _ = WaitForSingleObject(CreateEventW(null, 1, 0, null), 5)")] {
        let (code, _, err) = rails(name, &wait(ask), &[]);
        assert_eq!(code, 0, "{err}");
        assert!(err.contains("rails memory: the program ended with exit code 5"), "{name}: {err}");
    }
}

#[test]
fn native_calls_hand_their_memory_to_foreign_code_and_say_it_is_not_checked() {
    let src = "use std.io\n\nextern \"kernel32.dll\" fn GetSystemDirectoryA(buf: *u8, size: u32) -> u32\n\n\
               up fn main() -> i64 {\n    var buf: [260]u8 = [0; 260]\n    let n = GetSystemDirectoryA(&buf[0], 260)\n\
               \x20   if n < 3 || buf[1] != ':' { return 1 }\n    io.println(\"found\")\n    return 0\n}\n";
    let (code, _, err) = rails("nonative", src, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("could not check the rest: the program calls `GetSystemDirectoryA` from kernel32.dll, which rails cannot run"), "{err}");
    let (code, out, err) = rails("native", src, &["--native-calls"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "found\n", "{err}");
    assert!(err.contains("rails memory: the program ended with exit code 0"), "{err}");
    assert!(err.contains("rails memory: not checked: the stack slot of `buf` of 260 bytes, made in main (p.str:6), handed to `GetSystemDirectoryA` from kernel32.dll"), "{err}");
}

#[test]
fn what_windows_says_of_a_call_made_for_real_is_the_programs() {
    // BUG 721: `GetLastError` gave what rails' own calls had last said.
    let (code, out, err) = rails("lasterror", "use std.fmt\nextern \"kernel32.dll\" fn GetDiskFreeSpaceA(root: ^u8, a: *u32, b: *u32, c: *u32, d: *u32) -> i32\nextern \"kernel32.dll\" fn GetLastError() -> u32\nextern \"kernel32.dll\" fn SetLastError(n: u32) -> void\nextern \"kernel32.dll\" fn GetACP() -> u32\nfn main() {\n    var n: u32 = 0\n    let at = [0x51 as u8, 0x3F, 0]\n    SetLastError(7)\n    let _ = GetACP()\n    fmt.println(\"{}\", GetLastError())\n    let r = GetDiskFreeSpaceA(^at[0], &n, &n, &n, &n)\n    fmt.println(\"{} {}\", r, GetLastError())\n}\n", &["--native-calls"]);
    assert_eq!((code, out.as_str()), (0, "7\n0 123\n"), "{err}");
}

#[test]
fn a_dll_the_program_brings_is_called_where_it_lies() {
    let dir = std::env::temp_dir().join(format!("strata_rails_shim_own_dll_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Of a name rails has a shim for: it is not Windows'.
    fs::copy(Path::new(&std::env::var("SystemRoot").unwrap()).join("System32").join("version.dll"), dir.join("ole32.dll")).unwrap();
    fs::write(dir.join("strata.toml"), "[package]\nname = \"own\"\nversion = \"0.1\"\nfiles = [\"ole32.dll\"]\n").unwrap();
    fs::write(
        dir.join("p.str"),
        "extern \"ole32.dll\" fn VerLanguageNameA(language: u32, name: *u8, room: u32) -> u32\n\nup fn main() -> i64 {\n    var name: [64]u8 = [0; 64]\n    return if VerLanguageNameA(0x409, &name[0], 64) > 0 { 0 } else { 1 }\n}\n",
    )
    .unwrap();
    let (code, _, err) = run_in(&dir, "p.str", &["--native-calls"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: the program ended with exit code 0"), "{err}");
}

#[test]
fn a_thread_parked_for_ever_stays_parked() {
    // BUG 258: `Sleep(INFINITE)` returned at once while another thread ran.
    let (code, _, err) = rails("sleepinf", "use std.sync\nuse std.atomic\n\nextern \"kernel32.dll\" fn Sleep(ms: u32)\n\ntype Flag = { after: u32 = 0 }\n\nfn parked(p: *u8) -> u32 {\n    let f = p as *Flag\n    Sleep(0xFFFFFFFF)\n    atomic.store(&f.after, 1 as u32, atomic.Order.SeqCst)\n    return 0\n}\n\nup fn main() -> i64 {\n    var f = Flag {}\n    let _ = sync.spawn(parked, &f as *u8)\n    loop i in 0..200 {\n        Sleep(1)\n    }\n    return atomic.load(&f.after, atomic.Order.SeqCst) as i64\n}\n", &["--isolate"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails memory: the program ended with exit code 0"), "{err}");
}

#[test]
fn waits_end_as_windows_ends_them() {
    // BUG 719: a wait with a lock held to read was called a mistake; a timer that had gone off for one wait
    // went off for the next; and an endless sleep, with no other thread, ended.
    let shared = "use std.fmt\nuse std.sync\nextern \"kernel32.dll\" fn SleepConditionVariableSRW(cv: *?*u8, srw: *?*u8, ms: u32, flags: u32) -> i32\nextern \"kernel32.dll\" fn WakeAllConditionVariable(cv: *?*u8) -> void\nextern \"kernel32.dll\" fn AcquireSRWLockShared(srw: *?*u8) -> void\nextern \"kernel32.dll\" fn ReleaseSRWLockShared(srw: *?*u8) -> void\nextern \"kernel32.dll\" fn AcquireSRWLockExclusive(srw: *?*u8) -> void\nextern \"kernel32.dll\" fn ReleaseSRWLockExclusive(srw: *?*u8) -> void\ntype Both = { cv: ?*u8, l: ?*u8, ready: i64, sum: [2]i64 }\ntype Job = { b: *Both, at: i64 }\nfn work(j: *Job) -> u32 {\n    let b = j.b\n    AcquireSRWLockShared(&b.l)\n    loop b.ready == 0 { let _ = SleepConditionVariableSRW(&b.cv, &b.l, 0xFFFF_FFFF, 1) }\n    b.sum[j.at] = b.ready + j.at\n    ReleaseSRWLockShared(&b.l)\n    return 0\n}\nfn main() {\n    var b = Both { cv: null, l: null, ready: 0, sum: [0, 0] }\n    var j = Job { b: &b, at: 0 }\n    var k = Job { b: &b, at: 1 }\n    let t = sync.spawn(work, &j)\n    let u = sync.spawn(work, &k)\n    AcquireSRWLockExclusive(&b.l)\n    b.ready = 40\n    ReleaseSRWLockExclusive(&b.l)\n    WakeAllConditionVariable(&b.cv)\n    t.join()\n    u.join()\n    fmt.println(\"{} {}\", b.sum[0], b.sum[1])\n}\n";
    let timer = "use std.fmt\nextern \"kernel32.dll\" fn CreateWaitableTimerExW(a: ?*u8, n: ?*u8, flags: u32, access: u32) -> ?*u8\nextern \"kernel32.dll\" fn SetWaitableTimer(t: ?*u8, due: *i64, period: i32, f: ?*u8, arg: ?*u8, r: i32) -> i32\nextern \"kernel32.dll\" fn WaitForSingleObject(h: ?*u8, ms: u32) -> u32\nfn go(flags: u32) {\n    let t = CreateWaitableTimerExW(null, null, flags, 0x1F0003)\n    var due: i64 = -20000\n    let _ = SetWaitableTimer(t, &due, 0, null, null, 0)\n    let a = WaitForSingleObject(t, 1000)\n    let b = WaitForSingleObject(t, 20)\n    fmt.println(\"{} {}\", a, b)\n}\nfn main() {\n    go(0)\n    go(1)\n}\n";
    let ever = "extern \"kernel32.dll\" fn Sleep(ms: u32)\n\nup fn main() {\n    Sleep(0xFFFF_FFFF)\n}\n";
    for (name, src, says) in [("condshared", shared, "40 41\n"), ("timeronce", timer, "0 258\n0 0\n")] {
        let (code, out, err) = rails(name, src, &["--isolate"]);
        assert_eq!((code, out.replace('\r', "").as_str()), (0, says), "{err}");
        assert!(err.contains("the program ended with exit code 0"), "{err}");
    }
    let (_, _, err) = rails("sleepalone", ever, &["--isolate"]);
    assert!(err.contains("none can go on: thread 4 sleeps for ever, in main"), "{err}");
}

#[test]
fn text_that_is_none_comes_to_as_many_units_as_windows_makes_of_it() {
    // BUG 720: Windows' own answers, from `strata run`.
    let (code, out, err) = rails("nottext", "use std.fmt\nextern \"kernel32.dll\" fn MultiByteToWideChar(cp: u32, flags: u32, src: ^u8, n: i32, dst: ?^u16, cap: i32) -> i32\nfn main() {\n    let a = [0xF0 as u8, 0x80, 0x80, 0x41, 0xF4, 0x90, 0xED, 0xA0, 0x80, 0xE1, 0x80, 0xF8, 0xC3]\n    loop i in 0..a.len { fmt.print(\"{} \", MultiByteToWideChar(65001, 0, ^a[i], (a.len - i) as i32, null, 0)) }\n}\n", &["--isolate"]);
    assert_eq!((code, out.trim()), (0, "9 9 8 7 6 6 5 5 4 3 3 2 1"), "{err}");
}

/// What `strata-rails` says of a program whose `main` and one thread use a lock and a setup as given.
fn misuse(name: &str, main: &str, other: &str, how: &str) -> (i32, String) {
    let src = format!(
        "use std.sync\n\ntype Both = {{\n    lock: sync.RwLock = sync.RwLock {{}},\n    once: sync.Once = sync.Once {{}},\n    go: sync.Event = sync.Event {{}},\n    n: i64 = 0,\n}}\n\n\
         fn other(b: *Both) -> u32 {{\n{other}\n    return 0\n}}\n\nup fn main() -> i64 {{\n    var b = Both {{}}\n    let s = &b\n{main}\n    return 0\n}}\n"
    );
    let dir = std::env::temp_dir().join(format!("strata_rails_misuse_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.str"), src).unwrap();
    let out = Command::new(RAILS)
        .args([how, "--exact", "--deny-findings", "p.str"])
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_lock_to_read_and_a_setup_done_once_are_checked_as_they_are_used() {
    let nothing = "    b.n += 0";
    for (name, main, other, says) in [
        ("twice", "    s.lock.lock_read()\n    s.lock.lock_read()", nothing, "takes a lock to read that it already holds to read"),
        ("upgrade", "    s.lock.lock_read()\n    s.lock.lock()", nothing, "takes a lock to write that it already holds to read"),
        ("downgrade", "    s.lock.lock()\n    s.lock.lock_read()", nothing, "takes a lock to read that it already holds to write"),
        ("wrong", "    s.lock.lock()\n    s.lock.unlock_read()", nothing, "releases a lock it does not hold to read"),
        ("begin", "    let _ = s.once.begin()\n    let _ = s.once.begin()", nothing, "begins a one-time setup it has begun and not finished"),
        ("finish", "    s.once.finish()", nothing, "finishes a one-time setup it did not begin"),
        (
            "never",
            "    var t = sync.spawn(other, &b)\n    s.go.wait()\n    let _ = s.once.begin()",
            "    let _ = b.once.begin()\n    b.go.set()",
            "waits for a setup thread 8 is to finish",
        ),
        (
            "reader",
            "    var t = sync.spawn(other, &b)\n    s.go.wait()\n    s.lock.lock()",
            "    b.lock.lock_read()\n    b.go.set()",
            "waits for a lock thread 8 holds to read",
        ),
    ] {
        let (code, err) = misuse(name, main, other, "--memory");
        assert!(code == 3 && err.contains(says), "{name}: {code}\n{err}");
    }
    // Two that write while they hold it only to read, and two that hold it to write.
    let both = |take: &str, give: &str| {
        let work = |b: &str| format!("    {b}.lock.{take}()\n    {b}.n += 1\n    {b}.lock.{give}()");
        misuse(take, &format!("    var t = sync.spawn(other, &b)\n{}\n    t.join()", work("s")), &work("b"), "--threads")
    };
    let (code, err) = both("lock_read", "unlock_read");
    assert!(code == 3 && err.contains("race"), "{code}\n{err}");
    let (code, err) = both("lock", "unlock");
    assert_eq!(code, 0, "{err}");
    // What a setup wrote is seen by who finds it done.
    let set = |b: &str| format!("    if {b}.once.begin() {{\n        {b}.n = 5\n        {b}.once.finish()\n    }}\n    assert({b}.n == 5)");
    let (code, err) = misuse("setup", &format!("    var t = sync.spawn(other, &b)\n{}\n    t.join()", set("s")), &set("b"), "--threads");
    assert_eq!(code, 0, "{err}");
}

/// BUG 603: a link to a folder was an ordinary folder where it was asked for by name, and an ordinary
/// file in a listing, so that removing it emptied the folder it leads to.
#[test]
fn a_link_to_a_folder_is_one_and_a_name_that_is_not_text_is_not_checked() {
    let dir = std::env::temp_dir().join(format!("strata_rails_shim_link_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("kept")).unwrap();
    fs::create_dir_all(dir.join("tree")).unwrap();
    fs::write(dir.join("kept").join("precious.txt"), "keep me").unwrap();
    for link in ["link", "tree\\link"] {
        // By its full path: a junction keeps the one it is given.
        let made = Command::new("cmd").args(["/c", "mklink", "/J", link]).arg(dir.join("kept")).current_dir(&dir).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    }
    let program = "use std.fs\nuse std.io\nuse std.mem\n\nup fn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n    \
        let all = fs.list_dir(\"tree\", &a) catch { return 1 }\n    \
        if all.len != 1 || !all.ptr[0].is_dir || !all.ptr[0].is_link { return 2 }\n    \
        fs.rmdir_all(\"link\", &a) catch { return 3 }\n    \
        fs.rmdir_all(\"tree\", &a) catch { return 4 }\n    \
        io.println(\"removed\")\n    let _ = fs.exists(\"half\\xED\\xA0\\x80\")\n    return 0\n}\n";
    fs::write(dir.join("p.str"), program).unwrap();
    let (code, out, err) = run_in(&dir, "p.str", &[]);
    let kept = fs::read_to_string(dir.join("kept").join("precious.txt"));
    let left = (dir.join("link").exists(), dir.join("tree").exists());
    let _ = fs::remove_dir_all(&dir);
    assert!(out == "removed\n" && kept.is_ok() && left == (false, false), "{code} {left:?} {kept:?}\n{err}");
    assert!(err.contains("could not check the rest") && err.contains("half a surrogate pair"), "{err}");
}

#[test]
fn a_native_call_is_given_strings_and_minus_one_and_no_address_of_rails_own() {
    // BUG 613: a string handed over was "written to", and -1 was "one of the program's functions".
    let head = "use std.io\n\nextern \"kernel32.dll\" fn CompareStringA(place: u32, how: u32, a: ^u8, an: i32, b: ^u8, bn: i32) -> i32\n\
                extern \"kernel32.dll\" fn lstrcpyA(to: ^u8, from: ^u8) -> ^u8\nextern \"user32.dll\" fn wvsprintfA(to: ^u8, form: ^u8, args: ^u64) -> i32\n\n";
    let sound = format!("{head}up fn main() -> i64 {{\n    io.println_i64(CompareStringA(1024, 0, \"same\".ptr, -1, \"same\".ptr, -1) as i64)\n    return 0\n}}\n");
    let (code, out, err) = rails("native_strings", &sound, &["--native-calls"]);
    assert_eq!((code, out.as_str()), (0, "2\n"), "{err}");
    assert!(!err.contains("finding") && !err.contains("not checked"), "{err}");
    // One that does write to a string is found as before.
    let writes = format!("{head}up fn main() -> i64 {{\n    let _ = lstrcpyA(\"hello\".ptr, \"four\".ptr)\n    return 0\n}}\n");
    let (_, _, err) = rails("native_writes", &writes, &["--native-calls"]);
    assert!(err.contains("finding: the program writes to constant data, which is read-only"), "{err}");
    // BUG 614: foreign code followed an address of rails' own, and rails crashed.
    let holds = format!(
        "{head}up fn main() -> i64 {{\n    var form: [3]u8 = ['%', 's', 0]\n    var word: [2]u8 = ['a', 0]\n    var args: [1]u64 = [(&word[0]) as u64]\n    var out: [64]u8 = [0; 64]\n    return wvsprintfA(out[..].ptr, form[..].ptr, args[..].ptr) as i64\n}}\n"
    );
    let (code, _, err) = rails("native_holds", &holds, &["--native-calls"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("could not check the rest: the program calls `wvsprintfA` from user32.dll, handing it the stack slot of `args`, which holds an address"), "{err}");
}

/// What Windows itself answers, printed by the program run for real and under rails.
const ASKS_WINDOWS: &str = r#"use std.fs
use std.io

extern "kernel32.dll" fn MultiByteToWideChar(cp: u32, how: u32, s: ^u8, n: i32, to: ?^u16, room: i32) -> i32
extern "kernel32.dll" fn WideCharToMultiByte(cp: u32, how: u32, s: ^u16, n: i32, to: ?^u8, room: i32, d: ?*u8, used: ?*i32) -> i32
extern "kernel32.dll" fn CreateFileA(path: ^u8, access: u32, share: u32, s: ?*u8, how: u32, flags: u32, t: ?*u8) -> *u8
extern "kernel32.dll" fn GetFileTime(h: *u8, made: ?*u64, read: ?*u64, wrote: ?*u64) -> i32
extern "kernel32.dll" fn GetSystemTimeAsFileTime(at: *u64)
extern "kernel32.dll" fn Sleep(ms: u32)
extern "kernel32.dll" fn GetLastError() -> u32
extern "kernel32.dll" fn SetLastError(e: u32)

fn say(n: i32) {
    io.print_i64(n as i64)
    io.print(" ")
    io.println_i64(GetLastError() as i64)
    SetLastError(5)
}

fn main() {
    SetLastError(5)
    var bad: [4]u8 = ['a', 0xFF, 'b', 0]
    var half: [3]u16 = [0x61, 0xD800, 0]
    loop n in [-1 as i32, 3, 0][..] {
        say(MultiByteToWideChar(65001, 8, bad[..].ptr, n, null, 0))
        say(MultiByteToWideChar(65001, 0, bad[..].ptr, n, null, 0))
        let units: i32 = if n > 2 { 2 } else { n }
        say(WideCharToMultiByte(65001, 0x80, half[..].ptr, units, null, 0, null, null))
        say(WideCharToMultiByte(65001, 0, half[..].ptr, units, null, 0, null, null))
    }
    fs.write_file("made.txt", "x") catch { return }
    Sleep(50)
    let h = CreateFileA("made.txt".ptr, 0x80000000, 7, null, 3, 0, null)
    var wrote: u64 = 0
    var now: u64 = 0
    io.println_i64(GetFileTime(h, null, null, &wrote) as i64)
    GetSystemTimeAsFileTime(&now)
    io.println(if now > wrote + 400000 { "earlier" } else { "now" })
}
"#;

#[test]
fn text_and_file_times_are_answered_as_windows_does() {
    // BUG 615: text that is none was taken where a call asked for it to be refused, and a file's time was now.
    let expected = "0 1113\n4 5\n0 1113\n5 5\n0 1113\n3 5\n0 1113\n4 5\n0 87\n0 87\n0 87\n0 87\n1\nearlier\n";
    let (code, out, err) = rails("as_windows", ASKS_WINDOWS, &[]);
    assert_eq!((code, out.as_str()), (0, expected), "{err}");
}

/// BUG 616: rails ended, whatever the program, where any environment variable held half a surrogate pair.
#[test]
fn a_variable_that_is_no_text_ends_nothing() {
    use std::os::windows::ffi::OsStringExt;
    let odd = std::ffi::OsString::from_wide(&[0x61, 0xD800, 0x62]);
    let dir = std::env::temp_dir().join(format!("strata_rails_shim_odd_variable_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.str"), "use std.io\n\nfn main() {\n    io.println(\"ran\")\n}\n").unwrap();
    let out = Command::new(RAILS)
        .args(["--memory", "--exact", "p.str"])
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .env("ODD", &odd)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ran", "{}", String::from_utf8_lossy(&out.stderr));
    // Nor does such a word on the command line: it names no file.
    let out = Command::new(RAILS).arg("--memory").arg(&odd).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("neither a level, a check's flag nor a .str file"), "{err}");
}

/// BUG 621: files asked for by names of every shape, and what Windows itself says of each: this program's
/// output when it is run for real.
const ASKS_FOR_FILES: &str = r#"use std.io
use std.fs
use std.mem
use std.env
use std.sys

extern "kernel32.dll" fn CreateFileW(path: ^u16, access: u32, share: u32, s: ?*u8, how: u32, flags: u32, t: ?*u8) -> *u8
extern "kernel32.dll" fn CloseHandle(h: *u8) -> i32
extern "kernel32.dll" fn DeleteFileW(path: ^u16) -> i32
extern "kernel32.dll" fn RemoveDirectoryW(path: ^u16) -> i32
extern "kernel32.dll" fn GetFileAttributesW(path: ^u16) -> u32
extern "kernel32.dll" fn CopyFileW(a: ^u16, b: ^u16, fail: i32) -> i32
extern "kernel32.dll" fn MoveFileExW(a: ^u16, b: ^u16, how: u32) -> i32
extern "kernel32.dll" fn GetComputerNameW(buf: ?^u16, size: ?*u32) -> i32
extern "kernel32.dll" fn GetLastError() -> u32
extern "kernel32.dll" fn SetLastError(e: u32)

var a: [32]u16 = [0; 32]
var b: [32]u16 = [0; 32]

fn w(s: str, n: *[32]u16) -> ^u16 {
    loop i in 0..s.len { n[i] = s[i] as u16 }
    n[s.len] = 0
    SetLastError(5)
    return n[..].ptr
}

fn say(n: i64) {
    let e = GetLastError() as i64
    io.print_i64(n)
    io.print(":")
    io.print_i64(e)
    io.print(" ")
}

fn open(p: str, how: u32) {
    let h = CreateFileW(w(p, &a), 0x40000000, 7, null, how, 0x80, null)
    let e = GetLastError()
    let good = (h as u64) != 0xFFFF_FFFF_FFFF_FFFF
    if good { let _ = CloseHandle(h) }
    SetLastError(e)
    say(if good { 1 } else { 0 })
}

fn main() {
    fs.mkdir("d") catch { return }
    loop p in ["f", "f\\", "d", "d\\", "d/", "no\\x", "f\\x", "a|b", "new\\"][..] {
        loop how in [2 as u32, 3, 4, 1][..] { open(p, how) }
        say(GetFileAttributesW(w(p, &a)) as i64)
        io.println("")
    }
    say(DeleteFileW(w("f\\", &a)) as i64)
    say(RemoveDirectoryW(w("f", &a)) as i64)
    say(CopyFileW(w("f", &a), w("d", &b), 1) as i64)
    say(CopyFileW(w("f", &a), w("g", &b), 1) as i64)
    say(MoveFileExW(w("f", &a), w("d", &b), 1) as i64)
    say(MoveFileExW(w("f", &a), w("F", &b), 0) as i64)
    say(MoveFileExW(w("f", &a), w("g\\x", &b), 0) as i64)
    env.set_cwd("d") catch { return }
    say(RemoveDirectoryW(w(".", &a)) as i64)
    io.println("")
    var arena = mem.Arena.new(&mem.heap)
    defer arena.destroy()
    loop p in ["c:", "C:x\\", "..\\f", "/top", "é:x", "a.", "\\\\?\\C:\\a\\..\\b"][..] {
        let full = fs.full_path(p, &arena) catch "none"
        let here = env.cwd(&arena) catch "none"
        // From where the program is, whatever that is called.
        let over = here[0..here.len - 2]
        if full.len >= over.len && full[0..over.len] == over {
            io.print("*")
            io.print(full[over.len..])
        } else {
            io.print(full)
        }
        io.print(" ")
    }
    io.println("")
    let made = fs.modified("..\\f") catch -1
    let none = fs.modified("none") catch -1
    io.println(if made > 1700000000000000000 && none == -1 { "written lately" } else { "?" })
    var size: u32 = 1
    say(GetComputerNameW(a[..].ptr, &size) as i64)
    let name = sys.hostname(&arena) catch ""
    io.println(if name.len > 0 && size as i64 == name.len + 1 { "named" } else { "?" })
}
"#;
const WINDOWS_SAYS: &str = r#"1:0 1:0 1:183 0:80 32:5 
0:123 0:123 0:123 0:123 4294967295:123 
0:5 0:5 0:5 0:5 16:5 
0:3 0:3 0:3 0:3 16:5 
0:5 0:5 0:5 0:5 16:5 
0:3 0:3 0:3 0:3 4294967295:3 
0:3 0:3 0:3 0:3 4294967295:3 
0:123 0:123 0:123 0:123 4294967295:123 
0:123 0:2 0:123 0:123 4294967295:2 
0:123 0:267 0:5 1:0 0:5 1:5 0:87 0:32 
*\d *\d\x\ *\f C:\top É:\x *\d\a \\?\C:\b 
written lately
0:111 named
"#;

#[test]
fn files_and_their_names_are_answered_as_windows_does() {
    for flags in [&[][..], &["--isolate"]] {
        let (code, out, err) = rails(if flags.is_empty() { "files" } else { "files_alone" }, ASKS_FOR_FILES, flags);
        assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, WINDOWS_SAYS), "{flags:?}: {err}");
    }
}

/// BUG 630: a variable's name with `=` in it was taken, and `é` and `É` were two names, of a variable
/// as of an isolated file.
#[test]
fn names_are_compared_and_refused_as_windows_does() {
    let source = "use std.env\nuse std.fs\nuse std.fmt\nuse std.mem\n\nfn set(name: str) {\n    env.set(name, \"1\") catch |e| { fmt.println(\"{}: {}\", name, e) }\n}\n\nfn main() {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n    set(\"a=b\")\n    set(\"\")\n    set(\"=c\")\n    set(\"É\")\n    let there = env.get(\"é\", &a) catch null\n    fmt.println(\"{}\", if there == null { \"none\" } else { there })\n    let _ = fs.write_file(\"é.txt\", \"xyz\") catch { return }\n    fmt.println(\"{}\", (fs.read_file(\"É.TXT\", &a) catch \"none\") as str)\n}\n";
    for flags in [&[][..], &["--isolate"]] {
        let (code, out, err) = rails(if flags.is_empty() { "names" } else { "names_alone" }, source, flags);
        assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, "a=b: EnvErr.Failed\n: EnvErr.Failed\n1\nxyz\n"), "{flags:?}: {err}");
    }
}

/// BUG 763: what Windows says of calls with odd arguments, for real and here.
const ODD: &str = r#"use std.testing

extern "kernel32.dll" fn GetLastError() -> u32
extern "kernel32.dll" fn SetLastError(e: u32)
extern "kernel32.dll" fn MultiByteToWideChar(cp: u32, flags: u32, s: ^u8, n: i32, d: ^u16, room: i32) -> i32
extern "kernel32.dll" fn WideCharToMultiByte(cp: u32, flags: u32, s: ^u16, n: i32, d: ^u8, room: i32, x: ?*u8, y: ?*u8) -> i32
extern "kernel32.dll" fn FileTimeToSystemTime(f: *u64, s: ^u16) -> i32
extern "kernel32.dll" fn SystemTimeToFileTime(s: ^u16, f: *u64) -> i32
extern "kernel32.dll" fn CreateFileA(p: ^u8, access: u32, share: u32, s: ?*u8, how: u32, flags: u32, t: ?*u8) -> i64
extern "kernel32.dll" fn ReadFile(h: i64, b: ^u8, n: u32, got: *u32, o: ?*u8) -> i32
extern "kernel32.dll" fn WriteFile(h: i64, b: ^u8, n: u32, got: *u32, o: ?*u8) -> i32
extern "kernel32.dll" fn FlushFileBuffers(h: i64) -> i32
extern "kernel32.dll" fn CloseHandle(h: i64) -> i32
extern "kernel32.dll" fn DeleteFileA(p: ^u8) -> i32
extern "kernel32.dll" fn CreateSemaphoreW(s: ?*u8, count: i32, most: i32, n: ?*u8) -> i64
extern "kernel32.dll" fn ReleaseSemaphore(h: i64, n: i32, p: ?*u8) -> i32
extern "kernel32.dll" fn SetEvent(h: i64) -> i32
extern "kernel32.dll" fn ResetEvent(h: i64) -> i32
extern "kernel32.dll" fn GetExitCodeThread(h: i64, code: *u32) -> i32
extern "kernel32.dll" fn GetThreadId(h: i64) -> u32
extern "kernel32.dll" fn FlsAlloc(call: ?*u8) -> u32
extern "kernel32.dll" fn FlsFree(i: u32) -> i32

// The error of a call that failed, 0 of one that did not.
fn said(r: i64) -> u32 {
    let e = GetLastError()
    return if r == 0 { e } else { 0 }
}

test "text into too little room, into less than none, and what is not text" {
    var bytes: [3]u8 = [97, 0xFF, 98]
    var units: [4]u16 = [0; 4]
    assert(said(MultiByteToWideChar(65001, 0, ^bytes[0], 3, ^units[0], -1) as i64) == 87)
    assert(said(MultiByteToWideChar(65001, 8, ^bytes[0], 3, ^units[0], 1) as i64) == 122)
    assert(said(MultiByteToWideChar(65001, 8, ^bytes[0], 3, ^units[0], 4) as i64) == 1113)
    assert(MultiByteToWideChar(65001, 0, ^bytes[0], 3, ^units[0], 4) == 3 && units[1] == 0xFFFD)
    var text: [9]u8 = [0; 9]
    units[1] = 0xD83D
    assert(said(WideCharToMultiByte(65001, 0, ^units[0], 3, ^text[0], -1, null, null) as i64) == 87)
    assert(said(WideCharToMultiByte(65001, 0x80, ^units[0], 3, ^text[0], 9, null, null) as i64) == 1113)
    assert(WideCharToMultiByte(65001, 0, ^units[0], 3, ^text[0], 9, null, null) == 5 && text[1] == 0xEF && text[4] == 98)
}

test "a time that is none" {
    var ft: u64 = 1 << 63
    var st: [8]u16 = [7; 8]
    SetLastError(0)
    assert(said(FileTimeToSystemTime(&ft, ^st[0]) as i64) == 87 && st[0] == 7)
    st = [2024, 2, 0, 30, 1, 1, 1, 1]
    SetLastError(0)
    assert(said(SystemTimeToFileTime(^st[0], &ft) as i64) == 87 && ft == 1 << 63)
}

test "a file asked for what it was not opened for" {
    let name = "odd_file.bin\0".ptr
    var b: [4]u8 = [1, 2, 3, 4]
    var n: u32 = 9
    let w = CreateFileA(name, 0x4000_0000, 7, null, 2, 128, null)
    assert(w != -1 && WriteFile(w, ^b[0], 4, &n, null) != 0 && n == 4)
    assert(said(ReadFile(w, ^b[0], 4, &n, null) as i64) == 5 && n == 0)
    let r = CreateFileA(name, 0x8000_0000, 7, null, 3, 128, null)
    n = 9
    assert(said(WriteFile(r, ^b[0], 4, &n, null) as i64) == 5 && n == 0)
    assert(said(FlushFileBuffers(r) as i64) == 5 && FlushFileBuffers(w) != 0)
    // Cutting it off is writing.
    assert(CreateFileA(name, 0x8000_0000, 7, null, 5, 128, null) == -1)
    assert(GetLastError() == 87)
    assert(ReadFile(r, ^b[0], 4, &n, null) != 0 && n == 4)
    let _ = CloseHandle(w)
    let _ = CloseHandle(r)
    let _ = DeleteFileA(name)
}

test "a semaphore of too many, and one given back none" {
    SetLastError(0)
    assert(said(CreateSemaphoreW(null, 2, 1, null)) == 87)
    let s = CreateSemaphoreW(null, 0, 1, null)
    assert(said(ReleaseSemaphore(s, 0, null) as i64) == 87)
    assert(said(ReleaseSemaphore(s, 2, null) as i64) == 298)
    // It is no event, and no thread.
    var code: u32 = 0
    SetLastError(0)
    assert(said(SetEvent(s) as i64) == 6)
    SetLastError(0)
    assert(said(ResetEvent(s) as i64) == 6)
    SetLastError(0)
    assert(said(GetExitCodeThread(s, &code) as i64) == 6)
    SetLastError(0)
    assert(said(GetThreadId(s) as i64) == 6)
    let _ = CloseHandle(s)
}

test "a number for what each thread keeps, given back twice" {
    let i = FlsAlloc(null)
    assert(FlsFree(i) != 0)
    SetLastError(0)
    assert(said(FlsFree(i) as i64) == 87)
}
"#;

#[test]
fn odd_calls_are_answered_as_windows_answers_them() {
    let dir = std::env::temp_dir().join(format!("strata_rails_shim_odd_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("odd.str"), ODD).unwrap();
    // The program itself first: `--native` has Windows answer.
    let real = Command::new(RAILS).args(["--native", "--test", "odd.str"]).current_dir(&dir).env("STRATA_HOME", home()).env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD).output().unwrap();
    let real = String::from_utf8_lossy(&real.stderr).into_owned();
    assert!(real.contains("rails native: 5 tests: ") && real.contains(" 0 failed on their own"), "{real}");
    for extra in [&["--test"][..], &["--isolate", "--test"]] {
        let (_, _, err) = run_in(&dir, "odd.str", extra);
        assert!(err.contains("rails memory: 5 tests: 5 clean"), "{extra:?}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// What `std` asks Windows that the exact engine had no answer to: a thread's name, what is at a path that is a
/// link and where that leads, and the time zones.
#[test]
fn names_of_threads_links_and_time_zones_are_answered() {
    let dir = std::env::temp_dir().join(format!("strata_rails_shim_asked_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("kept")).unwrap();
    let made = Command::new("cmd").args(["/c", "mklink", "/J", "link"]).arg(dir.join("kept")).current_dir(&dir).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let named = "use std.date\nuse std.fmt\nuse std.fs\nuse std.mem\nuse std.sync\nuse std.zone\n\n\
        fn other(n: *i64) -> u32 {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n    \
        assert(sync.thread_name(&a) == \"\" && sync.set_thread_name(\"d\u{fc}rer\") && sync.thread_name(&a) == \"d\u{fc}rer\")\n    return 0\n}\n\n\
        up fn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n    var n: i64 = 0\n    \
        assert(sync.set_thread_name(\"first\"))\n    let t = sync.spawn(other, &n)\n    t.join()\n    assert(sync.thread_name(&a) == \"first\")\n    \
        let z = zone.named(\"W. Europe Standard Time\")\n    assert(z != null)\n    \
        let l = z.to_local(date.DateTime { year: 2024, month: 7, day: 1, hour: 12, minute: 0, second: 0, millis: 0 })\n    \
        assert(l.offset_minutes == 120 && l.daylight && z.standard_name(&a).len > 0 && zone.keys(&a).len > 50)\n    \
        let own = zone.local()\n    fmt.println(\"{}\", own.key(&a))\n";
    let links = "    let i = fs.info(\"link\") catch { return 2 }\n    if !i.is_link || !i.is_dir { return 3 }\n    \
        let to = fs.read_link(\"link\", &a) catch { return 4 }\n    let none = fs.read_link(\"kept\", &a) catch \"\"\n    if none != \"\" { return 5 }\n    fmt.println(\"{}\", to)\n";
    let here = dir.join("kept").display().to_string();
    fs::write(dir.join("p.str"), format!("{named}{links}    return 0\n}}\n")).unwrap();
    let (code, out, err) = run_in(&dir, "p.str", &[]);
    fs::write(dir.join("i.str"), format!("{named}    fs.symlink(\"a\", \"b\") catch {{ return 7 }}\n    return 0\n}}\n")).unwrap();
    let (_, isolated, why) = run_in(&dir, "i.str", &["--isolate"]);
    let _ = fs::remove_dir_all(&dir);
    assert!(code == 0 && err.contains("exit code 0") && !err.contains("finding") && out.trim_end().ends_with(&here), "{out}{err}");
    // An isolated program is in UTC, and may make no link.
    assert!(isolated == "UTC\n" && why.contains("exit code 7") && !why.contains("finding"), "{isolated}{why}");
}

#[test]
fn every_variable_is_given_in_order_and_its_block_given_back() {
    let src = "use std.env\nuse std.mem\n\nextern \"kernel32.dll\" fn GetEnvironmentStringsW() -> ?^u16\n\nup fn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n    \
        env.set(\"RAILS_b\", \"1=2\") catch { return 1 }\n    env.set(\"RAILS_A\", \"d\u{fc}rer\") catch { return 2 }\n    let all = env.all(&a) catch { return 3 }\n    \
        var at: i64 = -1\n    loop i, v in all.slice() { if v.name == \"RAILS_A\" { at = i } }\n    if at < 0 { return 4 }\n    \
        let (x, y) = (all.ptr[at], all.ptr[at + 1])\n    if x.value != \"d\u{fc}rer\" || y.name != \"RAILS_b\" || y.value != \"1=2\" { return 5 }\n    \
        let _ = GetEnvironmentStringsW()\n    return 0\n}\n";
    for extra in [&[][..], &["--isolate"]] {
        let (_, _, err) = rails("variables", src, extra);
        assert!(err.contains("exit code 0") && err.matches("finding").count() == 1, "{err}");
        assert!(err.contains("a block from GetEnvironmentStringsW") && err.matches("never freed").count() == 1, "{err}");
    }
}

#[test]
fn test_bug798_a_file_is_read_and_written_at_the_place_asked_for() {
    let src = r#"use std.fs
use std.win32

up fn main() -> i64 {
    fs.write_file("at.txt", ^"hello"[..]) catch { return 1 }
    let f = fs.open("at.txt", fs.Open.Update) catch { return 2 }
    var b: [8]u8 = [0; 8]
    if (f.read_at(b[..], 1) catch -1) != 4 || b[0] != 'e' || (f.position() catch -1) != 5 { return 3 }
    if (f.read_at(b[..], 5) catch -1) != 0 || (f.read_at(b[..], 99) catch -1) != 0 { return 4 }
    f.write_at(^"XY"[..], 7) catch { return 5 }
    if (f.size() catch -1) != 9 || (f.position() catch -1) != 9 { return 6 }
    f.write_at(^"J"[..], 0) catch { return 7 }
    f.write(^"e"[..]) catch { return 8 }
    if (f.read_at(b[..], 0) catch -1) != 8 || b[0] != 'J' || b[1] != 'e' || b[5] != 0 || b[7] != 'X' { return 9 }
    // What Windows writes back, at the end of the file too, and the two places that are none.
    var over: [4]u64 = [7, 7, 9, 0]
    var n: u32 = 9
    if win32.ReadFile(f.h, ^b[0], 2, &n, (&over) as *u8) != 0 || win32.GetLastError() != 38 || n != 0 || over[0] != 0xC0000011 { return 10 }
    over = [7, 7, 0xFFFF_FFFF_FFFF_FFFF, 0]
    if win32.WriteFile(f.h, "Z".ptr, 1, &n, (&over) as *u8) == 0 || n != 1 || over[0] != 0 || over[1] != 1 { return 11 }
    if (f.size() catch -1) != 10 { return 12 }
    over[2] = 0x8000_0000_0000_0000
    if win32.WriteFile(f.h, "Z".ptr, 1, &n, (&over) as *u8) != 0 || win32.GetLastError() != 87 { return 13 }
    f.close()
    return 0
}
"#;
    for extra in [&[][..], &["--isolate"]] {
        let (_, _, err) = rails("bug798", src, extra);
        assert!(err.contains("exit code 0") && !err.contains("finding"), "{extra:?} {err}");
    }
}

#[test]
fn test_bug799_an_empty_folder_is_listed_by_a_long_path() {
    let src = r#"use std.fmt
use std.fs
use std.mem

up fn main() -> i64 {
    var a = mem.Arena.new(&mem.heap)
    defer a.destroy()
    fs.mkdir_all("d/in") catch { return 1 }
    let long = fs.full_path("d/in", &a) catch { return 2 }
    let none = fs.list_dir(fmt.format(&a, "\\\\?\\{}", long), &a) catch { return 3 }
    if none.len != 0 { return 4 }
    fs.rmdir_all("d", &a) catch { return 5 }
    return if fs.exists("d") { 6 } else { 0 }
}
"#;
    for extra in [&[][..], &["--isolate"]] {
        let (_, _, err) = rails("bug799", src, extra);
        assert!(err.contains("exit code 0") && !err.contains("finding"), "{extra:?} {err}");
    }
}

#[test]
fn test_bug800_what_a_name_makes_the_same_is_not_run_as_two() {
    let src = "extern \"kernel32.dll\" fn CreateEventW(sec: ?*u8, manual: i32, set: i32, name: ?^u16) -> ?*u8\n\nup fn main() -> i64 {\n    let n: [2]u16 = ['a', 0]\n    \
        let a = CreateEventW(null, 1, 0, NAME)\n    return if a == null { 1 } else { 0 }\n}\n";
    let (_, _, none) = rails("bug800n", &src.replace("NAME", "null"), &[]);
    let (_, _, named) = rails("bug800", &src.replace("NAME", "^n[0]"), &[]);
    assert!(none.contains("exit code 0"), "{none}");
    assert!(named.contains("`CreateEventW`") && named.contains("cannot run"), "{named}");
}

#[test]
fn test_bug801_a_folder_is_listed_in_windows_order() {
    let src = r#"use std.fmt
use std.fs
use std.mem

up fn main() -> i64 {
    var a = mem.Arena.new(&mem.heap)
    defer a.destroy()
    fs.mkdir("in") catch { return 1 }
    let names = ["in/b", "in/C", "in/a", "in/_", "in/Z", "in/é", "in/É2"]
    loop n in names[..] { let _ = fs.write_file(n, ^""[..]) catch { return 2 } }
    let all = fs.list_dir("in", &a) catch { return 3 }
    loop e in all.slice() { fmt.print("{} ", e.name) }
    return 0
}
"#;
    for extra in [&[][..], &["--isolate"]] {
        let (_, out, err) = rails("bug801", src, extra);
        assert!(out.trim() == "a b C Z _ é É2" && err.contains("exit code 0"), "{extra:?} {out}{err}");
    }
}

#[test]
fn test_bug802_isolated_files_are_copied_and_moved_as_windows_does() {
    let src = r#"use std.fs
use std.win32

extern "kernel32.dll" fn CopyFileW(from: ^u16, to: ^u16, only_new: i32) -> i32
extern "kernel32.dll" fn MoveFileExW(from: ^u16, to: ^u16, how: u32) -> i32
extern "kernel32.dll" fn FindFirstFileW(at: ^u16, data: ^u8) -> ?*u8

fn why(did: i32) -> u32 { return if did == 0 { win32.GetLastError() } else { 0 } }

up fn main() -> i64 {
    let a: [2]u16 = ['a', 0]
    let b: [2]u16 = ['b', 0]
    let d: [2]u16 = ['d', 0]
    let in_a: [4]u16 = ['a', '\\', 'b', 0]
    let in_b: [4]u16 = ['b', '\\', 'c', 0]
    let in_d: [4]u16 = ['d', '\\', 'z', 0]
    let in_none: [6]u16 = ['d', '\\', 'q', '\\', 'z', 0]
    let deep: [6]u16 = ['d', '\\', 'e', '\\', 'z', 0]
    let of_a: [4]u16 = ['a', '\\', '*', 0]
    var data: [600]u8 = [0; 600]
    let _ = fs.write_file("a", ^"one"[..]) catch { return 1 }
    let _ = fs.write_file("b", ^"three"[..]) catch { return 2 }
    fs.mkdir("d") catch { return 3 }
    // Over a file that is open and shared, and onto itself, which only one open to write is, and is lost by it.
    let f = fs.open("b", fs.Open.Update) catch { return 4 }
    if why(CopyFileW(^a[0], ^b[0], 0)) != 0 || (f.size() catch -1) != 3 { return 5 }
    if why(CopyFileW(^a[0], ^a[0], 0)) != 32 || why(CopyFileW(^b[0], ^b[0], 0)) != 0 { return 6 }
    var t: [4]u8 = [9; 4]
    if (f.read(t[..]) catch -1) != 3 || t != [0, 0, 0, 9] { return 7 }
    f.close()
    // Into itself, into a file, and into what is not there.
    if why(MoveFileExW(^a[0], ^in_a[0], 1)) != 32 || why(MoveFileExW(^d[0], ^in_d[0], 1)) != 32 { return 8 }
    if why(MoveFileExW(^a[0], ^in_b[0], 1)) != 87 || why(MoveFileExW(^d[0], ^in_none[0], 1)) != 3 { return 9 }
    fs.mkdir("d/e") catch { return 11 }
    if why(MoveFileExW(^d[0], ^deep[0], 1)) != 5 { return 12 }
    // What is in a file.
    if FindFirstFileW(^of_a[0], ^data[0]) as i64 != -1 || win32.GetLastError() != 267 { return 10 }
    return 0
}
"#;
    for extra in [&[][..], &["--isolate"]] {
        let (_, _, err) = rails("bug802", src, extra);
        assert!(err.contains("exit code 0") && !err.contains("finding"), "{extra:?} {err}");
    }
}

/// BUG 811: a variable of the environment set again in other letters stays written as it was, and
/// the list of them is in the order Windows gives it.
#[test]
fn bug811_a_variable_keeps_the_letters_it_was_first_set_by() {
    let src = r#"
use std.env
use std.mem
fn main() -> i32 {
    let made = [("qLower", "1"), ("QLOWER", "2"), ("qb_", "3"), ("QBZ", "4"), ("qba", "5"), ("qgone", "6")]
    loop m in made[..] { env.set(m.0, m.1) catch { return 1 } }
    env.unset("QGone") catch { return 2 }
    var room = mem.Arena.pages(1 << 20)
    defer room.destroy()
    let all = env.all(&room) catch { return 3 }
    let want = [("qba", "5"), ("QBZ", "4"), ("qb_", "3"), ("qLower", "2")]
    var at = 0
    loop v in all.slice() {
        if v.name.len == 0 || (v.name[0] | 32) != 'q' { continue }
        if at == want.len || v.name != want[at].0 || v.value != want[at].1 { return 4 }
        at += 1
    }
    return if at == want.len { 0 } else { 5 }
}
"#;
    for extra in [&[][..], &["--isolate"]] {
        let (_, _, err) = rails("bug811", src, extra);
        assert!(err.contains("exit code 0") && !err.contains("finding"), "{extra:?} {err}");
    }
}

/// BUG 849: what the calls rails answers for itself give, and the error they leave, is what Windows gives: each
/// program runs by itself and then on rails, in a folder of its own.
#[test]
fn what_a_call_gives_is_what_windows_gives() {
    let dir = std::env::temp_dir().join(format!("strata_rails_beside_windows_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for (name, source) in [("files", include_str!("as_windows/files.str")), ("waits", include_str!("as_windows/waits.str"))] {
        let dir = dir.join(name);
        fs::create_dir_all(dir.join("box")).unwrap();
        fs::write(dir.join("p.str"), source).unwrap();
        let mut request = strata::driver::BuildRequest::new(dir.join("p.str"), strata::driver::Product::Program);
        request.libraries = Some(strata::locate::Libraries { std: home().join("std"), kit: home().join("kit"), kits: Vec::new() });
        let built = strata::driver::build(&request).unwrap();
        fs::write(dir.join("p.exe"), built.bytes().unwrap()).unwrap();
        let alone = Command::new(dir.join("p.exe")).current_dir(&dir).output().unwrap();
        let alone = String::from_utf8_lossy(&alone.stdout).replace("\r\n", "\n");
        let (code, out, err) = run_in(&dir, "p.str", &[]);
        assert_eq!(code, 0, "{name}: {err}");
        assert!(alone.lines().count() > 60, "{name}: {alone}");
        for (windows, rails) in alone.lines().zip(out.lines()) {
            assert_eq!(rails, windows, "{name}");
        }
        assert_eq!(out.lines().count(), alone.lines().count(), "{name}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}
