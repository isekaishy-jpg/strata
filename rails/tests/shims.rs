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
    assert!(err.contains("rails memory: 8 tests: 8 clean, 0 with findings, 0 failed on their own, 0 not checked to the end"), "{err}");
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
    for (name, ask) in [("limit_cond", "let _ = s.go.wait_ms(5)"), ("limit_handle", "let _ = WaitForSingleObject(CreateEventW(null, 1, 0, null), 5)")] {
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
