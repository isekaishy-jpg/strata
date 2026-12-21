use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use strata::{
    check_file, compile_coff_obj, compile_dll, compile_file, compile_file_gui,
    fmt::format_source,
};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn std_dir() -> PathBuf {
    repo_root().join("std")
}

fn compile_and_run_file(src_path: &Path) -> (i32, String) {
    let out = compile_file(src_path, Some(std_dir()))
        .unwrap_or_else(|e| panic!("compile failed for {}: {e}", src_path.display()));
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let exe_path = std::env::temp_dir().join(format!(
        "strata_test_{}_{}_{}.exe",
        src_path.file_stem().unwrap().to_string_lossy(),
        std::process::id(),
        seq
    ));
    fs::write(&exe_path, &out.link.exe_bytes).expect("write exe");
    // Windows can be told not to look in the current folder for a program started by bare
    // name. Compiled programs are always run that way here, so one that starts another
    // program by bare name fails on every machine instead of only on some.
    let output = Command::new(&exe_path)
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .output()
        .unwrap_or_else(|e| match e.raw_os_error() {
            // ERROR_VIRUS_INFECTED: antivirus software blocked the program from starting.
            Some(225) => panic!(
                "Windows blocked the test program {} as malware (error 225). This is a false                  positive on generated test code: the program's shape, not its behaviour,                  decided it. Change the test program, or check the verdict with                  `MpCmdRun -Scan -ScanType 3 -File <exe> -DisableRemediation`.",
                exe_path.display()
            ),
            _ => panic!("execute native exe {}: {e}", exe_path.display()),
        });
    let _ = fs::remove_file(&exe_path);
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    (code, stdout)
}

fn compile_and_run_snippet(name: &str, code: &str) -> (i32, String) {
    let dir = std::env::temp_dir().join(format!("strata_snip_{}_{}", name, std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(&src, code).unwrap();
    let res = compile_and_run_file(&src);
    let _ = fs::remove_dir_all(&dir);
    res
}

#[test]
fn test_generated_windows_bindings_win64_abi() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, _) = compile_and_run_snippet(
        "windows_abi",
        r#"
use std.windows as w
use std.time

up fn main() -> i64 {
    assert(sizeof(w.WNDCLASSW) == 72)
    assert(offsetof(w.WNDCLASSW, lpfnWndProc) == 8)
    assert(offsetof(w.WNDCLASSW, lpszClassName) == 64)
    assert(sizeof(w.PAINTSTRUCT) == 72)
    assert(offsetof(w.PAINTSTRUCT, rgbReserved) == 36)
    assert(sizeof(w.MSG) == 48)
    assert(offsetof(w.MSG, pt) == 36)
    assert(sizeof(w.OVERLAPPED) == 32)
    assert(offsetof(w.OVERLAPPED, hEvent) == 24)
    assert(sizeof(w.SECURITY_ATTRIBUTES) == 24)
    assert(time.now_ticks() > 0)

    var rect = w.RECT {}
    assert(w.SetRect(&rect, -2, 7, 120, 150) != 0)
    assert(rect.left == -2 && rect.bottom == 150)

    let utf8 = "映"
    var wide: [2]u16 = [0, 0]
    assert(w.MultiByteToWideChar(w.CP_UTF8, 0, utf8.ptr, utf8.len as i32, ^wide[0], 2) == 1)
    assert(wide[0] == 0x6620)

    let event = w.CreateEventW(null, 1, 0, null)
    assert(event != null)
    defer w.CloseHandle(event)
    assert(w.WaitForSingleObject(event, 0) == w.WAIT_TIMEOUT)
    assert(w.SetEvent(event) != 0)
    assert(w.WaitForSingleObject(event, 0) == w.WAIT_OBJECT_0)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
}

#[test]
fn test_batch_windows_namespaces_and_signed_return() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, _) = compile_and_run_snippet(
        "windows_namespaces",
        r#"
use std.windows as win
use std.windows.Win32.Foundation as base
use std.windows.Win32.Graphics.Gdi as gdi
use std.windows.Win32.System.WindowsProgramming as util
use std.windows.Win32.System.Console as console
use std.windows.Win32.Devices.Properties as properties
use std.windows.Win32.Globalization as text
use std.windows.Win32.UI.Controls as controls

type Frame = packed(2) { kind: u8, bits: u32 }
up fn main() -> i64 {
    var bounds = base.RECT {}
    var inner = win.RECT {}
    var overlap = base.RECT {}
    assert(win.SetRect(&bounds, 0, 0, 80, 60) != 0)
    assert(gdi.SetRect(&inner, -10, 7, 100, 24) != 0)
    assert(gdi.IntersectRect(&overlap, &bounds, &inner) != 0)
    assert(overlap.left == 0 && overlap.right == 80 && overlap.top == 7)
    assert(util.MulDiv(-42, 1, 2) == -21)
    base.SetLastError(0xfedcba98)
    assert(base.GetLastError() == 0xfedcba98)
    assert(sizeof(Frame) == 6 && offsetof(Frame, bits) == 2)
    var cell = console.CHAR_INFO_0 { UnicodeChar: 0x0141 }
    assert(cell.AsciiChar == 65)
    cell.AsciiChar = 66
    assert(cell.UnicodeChar == 0x0142)
    let key = properties.DEVPKEY_NAME
    assert(key.fmtid.data1 == 0xb725f130 && key.fmtid.data4[7] == 0xac && key.pid == 10)
    assert((base.INVALID_HANDLE_VALUE as i64) == -1)
    assert(text.lstrlenW(^controls.WC_BUTTONW[0]) == 6)
    assert(text.lstrlenA(^controls.WC_BUTTONA[0]) == 6)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
}

#[test]
fn test_windows_bindings_keep_native_module_and_export_names() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let dir = std::env::temp_dir().join(format!("strata_windows_exports_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, r#"
use std.windows.Win32.Graphics.Printing as printers
use std.windows.Win32.Security.Authentication.Identity as identity

up fn main() -> i64 {
    var size: u32 = 0
    printers.GetDefaultPrinterW(null, &size)
    var bytes: [8]u8 = [0; 8]
    assert(identity.RtlGenRandom(^bytes[0], 8))
    return 0
}
"#).unwrap();
    let out = compile_file(&path, Some(std_dir()));
    let _ = fs::remove_dir_all(&dir);
    let imports = strata::inspect::inspect_pe64(&out.unwrap().link.exe_bytes).unwrap().imports;
    for (module, symbol) in [("winspool.drv", "GetDefaultPrinterW"), ("advapi32.dll", "SystemFunction036")] {
        assert!(imports.iter().any(|(dll, names)| {
            dll.eq_ignore_ascii_case(module) && names.iter().any(|name| name == symbol)
        }), "missing {module}!{symbol}");
    }
}

#[test]
fn test_example_hello() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/hello.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Hello from Strata on native Windows x86_64!\na.add(b) = (13, 24)\na.dot(b) = 110\nGoodbye from defer!\n"
    );
}

#[test]
fn test_example_features_showcase() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/features_showcase.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "generic swap: x=250 y=100 label=swapped\nshapes: 48, 42, 1\nerror unions: ok=100 err=-999\narena slice sum=165\nfib(12)=144\n"
    );
}

#[test]
fn test_example_strata_layers() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/strata_layers/app.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "re-lifted base_magic = 42\nmid_compute(8) = 150\n");
}

#[test]
fn test_exit_code_and_six_args_win64_abi() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, _) = compile_and_run_snippet(
        "six_args",
        r#"
fn sum6(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64 {
    return a + b + c + d + e + f
}

up fn main() -> i64 {
    return sum6(1, 2, 3, 4, 5, 27)
}
"#,
    );
    assert_eq!(code, 42);
}

#[test]
fn test_defer_lifo_and_loop_break() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "defer_lifo",
        r#"
use std.io

up fn main() -> i64 {
    defer io.println("outer-1")
    defer io.println("outer-2")
    loop i in 0..5 {
        defer io.println_i64(i)
        if i == 2 {
            break
        }
    }
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "0\n1\n2\nouter-2\nouter-1\n");
}

#[test]
fn test_catch_with_error_binding_and_floats() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "catch_bind",
        r#"
use std.io

type ErrCode =
    | NotFound(i64)
    | Overflow

fn lookup(k: i64) -> i64 ! ErrCode {
    if k < 0 {
        return err(ErrCode.NotFound(-k))
    }
    return ok(k * 2)
}

up fn main() -> i64 {
    let v = lookup(-7) catch |e| {
        match e {
            ErrCode.NotFound(code) => io.println_i64(code + 100)
            ErrCode.Overflow => io.println("overflow")
        }
        0
    }
    let f = (3.5 + 1.5) * 4.0
    io.println_i64((f as i64) + v)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "107\n20\n");
}

#[test]
fn test_snode_members_format_and_run() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"snode empty {}
snode parity {
    up fn even(n: i64) -> bool {
        if n == 0 { return true }
        return odd(n - 1)
    }
    fn odd(n: i64) -> bool {
        if n == 0 { return false }
        return even(n - 1)
    }
    fn first[T](value: T, n: i64) -> T {
        if n == 0 { return value }
        return second[T](value, n - 1)
    }
    fn second[T](value: T, n: i64) -> T { return first[T](value, n) }
    fn answer() -> i64 { return first[i64](42, 3) }
}
snode independent {
    fn forwards() -> i64 { return later() }
    fn later() -> i64 { return 1 }
}
snode single { fn snode(snode: i64) -> i64 { return snode } }
up fn main() -> i64 {
    assert(even(24) && odd(25))
    assert(answer() == 42 && snode(forwards()) == 1)
    return 0
}
snode trailing {}
"#;
    let formatted = format_source(src, "main.str").unwrap();
    assert!(formatted.contains("snode parity {\n    up fn even"));
    assert!(formatted.contains("snode trailing {\n}"));
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);
    assert_eq!(compile_and_run_snippet("snode_members", &formatted).0, 0);
    let docs = strata::docgen::generate_markdown(src, "main.str", "main", false).unwrap();
    assert!(docs.contains("Member of `snode parity`"));
    assert!(!docs.contains("fn odd("));
}

#[test]
fn test_redundant_snode_lint() {
    // Kept in Rust: it checks the linter on source text.
    let src = r#"type Record = { field: i64 }
type Reader = interface { fn read() -> i64 }
fn consume(r: Reader) -> i64 { return r.read() }
snode empty {}
snode /* keep header */ ordered {
    up fn earlier(x: i64) -> i64 { return x + 1 }
    fn later(x: i64) -> i64 { return earlier(x) }
} // keep footer
snode recursive_self { fn count(x: i64) -> i64 {
    if x == 0 { return 0 }
    return count(x - 1)
} }
snode one_way { fn a() -> i64 { return b() } fn b() -> i64 { return 2 } }
snode cycle { fn c() -> i64 { return d() } fn d() -> i64 { return c() } }
snode shadow { fn shadowed(field: i64) -> i64 { return field }
    fn member(r: Record) -> i64 { return r.field }
    fn field() -> i64 { return 1 } }
snode address { fn callback() -> fn() -> i64 { return target } fn target() -> i64 { return 1 } }
snode method { fn user(x: Record) -> i64 { return x.method2() }
    fn method2(x: Record) -> i64 { return x.field } }
snode implicit { fn erase(x: *Record) -> i64 { return consume(x) }
    fn read(x: *Record) -> i64 { return x.field } }
snode generic { up fn f[T](x: T) -> T { return g[T](x) } fn g[T](x: T) -> T { return x } }
up fn main() -> i64 { return later(4) }
"#;
    let file = Path::new("lint_probe.str");
    let hints = strata::lint::lint_source(file, src).unwrap();
    let names: Vec<_> = hints.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["empty", "ordered", "recursive_self", "shadow"]);
    let mut fixed = src.to_owned();
    for hint in hints.iter().rev() {
        for (range, text) in hint.edits.iter().rev() { fixed.replace_range(range.clone(), text); }
    }
    assert!(fixed.contains("/* keep header */") && fixed.contains("// keep footer"));
    assert!(fixed.contains("up fn earlier("));
    assert!(strata::lint::lint_source(file, &fixed).unwrap().is_empty());
    assert_eq!(compile_and_run_snippet("lint_fixed", &fixed).0, 5);
}

#[test]
fn test_snode_editor_hint_and_quickfix() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;
    // Include non-BMP text before the group and a decoy diagnostic range in context.
    let messages = [
        r#"{"method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///lint.str","text":"/*\ud83d\ude80*/ snode g { fn a() {} }\nsnode h { fn b() {} }"}}}"#,
        r#"{"id":1,"method":"textDocument/codeAction","params":{"textDocument":{"uri":"file:///lint.str"},"context":{"diagnostics":[{"range":{"start":{"line":1,"character":6},"end":{"line":1,"character":7}}}]},"range":{"end":{"line":0,"character":14},"start":{"line":0,"character":13}}}}"#,
        r#"{"id":2,"method":"textDocument/codeAction","params":{"textDocument":{"uri":"file:///lint.str"},"context":{"only":["source.organizeImports"]},"range":{"start":{"line":0,"character":13},"end":{"line":0,"character":14}}}}"#,
        r#"{"method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///lint.str"},"contentChanges":[{"text":"snode g { fn a() { b() } fn b() {} }"}]}}"#,
    ];
    let session = |messages: &[&str]| {
        let input: String = messages.iter().map(|m| format!("Content-Length: {}\r\n\r\n{m}", m.len())).collect();
        let mut out = Vec::new();
        strata::lsp::serve_lsp_with_lints(&mut Cursor::new(input), &mut out, true).unwrap();
        let mut frames = Cursor::new(out);
        let mut replies = Vec::new();
        while let Some(m) = strata::lsp::read_lsp_message(&mut frames).unwrap() { replies.push(m); }
        replies
    };
    // The hints are shown by the checker's thread, which may finish before or after the
    // requests are answered; the requests find them either way.
    let replies = session(&messages[..3]);
    assert_eq!(replies.len(), 3, "{replies:?}");
    let find = |key: &str| replies.iter().find(|m| m.contains(key)).unwrap_or_else(|| panic!("{key}: {replies:?}"));
    let diagnostics = find("publishDiagnostics");
    assert_eq!(diagnostics.matches("\"code\":\"redundant_snode\"").count(), 2);
    assert!(diagnostics.contains("\"character\":13") && diagnostics.contains("\"severity\":4"));
    let action = find("\"id\":1,");
    assert!(action.contains("Remove the snode wrapper") && action.contains("\"newText\":\"\""));
    assert!(!action.contains("\"line\":1"));
    assert!(find("\"id\":2,").contains("\"result\":[]"));
    // An edit before the pause takes the place of the opened text: only it is checked.
    let replies = session(&[messages[0], messages[3]]);
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert!(replies[0].contains("\"diagnostics\":[]"), "{replies:?}");
}

#[test]
fn test_snode_declaration_and_import_boundaries() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let dir = std::env::temp_dir().join(format!("strata_snode_order_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.str");
    fs::write(dir.join("lib.str"),
        "snode api { up fn exposed() -> i64 { return hidden() } fn hidden() -> i64 { return 7 } }"
    ).unwrap();
    fs::write(&main, "use lib\nup fn main() -> i64 { return lib.exposed() }").unwrap();
    assert_eq!(compile_and_run_file(&main).0, 7);
    for (source, message) in [
        ("use lib\nup fn main() -> i64 { return lib.hidden() }", "not lifted"),
        ("up fn main() -> i64 { return later() }\nsnode g { fn later() -> i64 { return 1 } }", "bottom-up"),
        ("snode g { fn a() -> i64 { return later() } }\nfn later() -> i64 { return 1 }", "bottom-up"),
        ("snode g { fn a[T](x: T) -> i64 { return later() } }\nfn later() -> i64 { return 1 }\nup fn main() -> i64 { return a[i64](1) }", "bottom-up"),
        ("snode g { fn a() {} fn a() {} }", "duplicate function"),
        ("snode g {}\nsnode g {}", "duplicate snode"),
        ("snode g { type X = i64 }", "only contain"),
        ("snode g { snode h {} }", "cannot be nested"),
        ("up snode g {}", "individual member"),
    ] {
        fs::write(&main, source).unwrap();
        let err = check_file(&main, Some(std_dir())).unwrap_err();
        assert!(err.message.contains(message), "{source}: {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn test_bottom_up_declaration_order_enforced() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_fwd_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
up fn main() -> i64 {
    return helper()
}

fn helper() -> i64 {
    return 1
}
"#,
    )
    .unwrap();
    let err = check_file(&src, Some(std_dir())).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("bottom-up declaration order"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_bottom_up_visibility_blocks_private_and_transitive_access() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_vis_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("low.str"),
        r#"
fn secret() -> i64 { return 1 }
up fn lifted() -> i64 { return 2 }
"#,
    )
    .unwrap();
    fs::write(
        dir.join("mid.str"),
        r#"
use low
up fn wrap() -> i64 { return low.lifted() }
"#,
    )
    .unwrap();

    // 1. Direct access to non-`up` item must fail
    let bad1 = dir.join("bad_priv.str");
    fs::write(
        &bad1,
        r#"
use low
up fn main() -> i64 { return low.secret() }
"#,
    )
    .unwrap();
    let err1 = check_file(&bad1, Some(std_dir())).unwrap_err();
    assert!(
        err1.message.contains("not lifted with 'up'"),
        "unexpected error: {err1}"
    );

    // 2. Transitive access through mid (without `up use`) must fail
    let bad2 = dir.join("bad_trans.str");
    fs::write(
        &bad2,
        r#"
use mid
up fn main() -> i64 { return mid.lifted() }
"#,
    )
    .unwrap();
    let err2 = check_file(&bad2, Some(std_dir())).unwrap_err();
    assert!(
        err2.message.contains("not found in module 'mid'"),
        "unexpected error: {err2}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_cyclic_module_dependency_rejected() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_cyc_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.str"), "use b\nup fn main() -> i64 { return 0 }\n").unwrap();
    fs::write(dir.join("b.str"), "use a\nup fn f() -> i64 { return 1 }\n").unwrap();
    let err = check_file(&dir.join("a.str"), Some(std_dir())).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("cyclic module dependency"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_immutable_let_cannot_be_assigned() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_mut_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
up fn main() -> i64 {
    let x = 10
    x = 20
    return x
}
"#,
    )
    .unwrap();
    let err = check_file(&src, Some(std_dir())).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("cannot assign to immutable binding"),
        "unexpected error: {err}"
    );
}

fn check_snippet_error(name: &str, code: &str) -> String {
    let dir = std::env::temp_dir().join(format!("strata_chk_{}_{}", name, std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(&src, code).unwrap();
    let result = check_file(&src, Some(std_dir()));
    let _ = fs::remove_dir_all(&dir);
    match result {
        Ok(_) => panic!("{name}: expected a compile error"),
        Err(e) => e.message,
    }
}

#[test]
fn test_let_cannot_change_through_its_name() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let cases = [
        (
            "let_field",
            "type S = { a: i64 }\nup fn main() -> i64 {\n    let s = S { a: 1 }\n    s.a = 5\n    return s.a\n}\n",
            "cannot assign to part of immutable binding 's'",
        ),
        (
            "let_nested_field",
            "type In = { v: i64 }\ntype Out = { i: In }\nup fn main() -> i64 {\n    let o = Out { i: In { v: 1 } }\n    o.i.v = 3\n    return o.i.v\n}\n",
            "cannot assign to part of immutable binding 'o'",
        ),
        (
            "let_index_compound",
            "up fn main() -> i64 {\n    let a: [2]i64 = [1, 2]\n    a[0] += 7\n    return a[0]\n}\n",
            "cannot assign to part of immutable binding 'a'",
        ),
        (
            "let_tuple",
            "up fn main() -> i64 {\n    let t = (1, 2)\n    t.0 = 5\n    return t.0\n}\n",
            "cannot assign to part of immutable binding 't'",
        ),
        (
            "param_field",
            "type S = { a: i64 }\nfn f(s: S) -> i64 {\n    s.a = 9\n    return s.a\n}\nup fn main() -> i64 { return f(S { a: 1 }) }\n",
            "cannot assign to part of immutable binding 's'",
        ),
        (
            "module_let_whole",
            "let G: i64 = 1\nup fn main() -> i64 {\n    G = 5\n    return G\n}\n",
            "cannot assign to immutable binding 'G'",
        ),
        (
            "module_let_field",
            "type S = { a: i64 }\nlet G = S { a: 1 }\nup fn main() -> i64 {\n    G.a = 5\n    return G.a\n}\n",
            "cannot assign to part of immutable binding 'G'",
        ),
        (
            "module_let_element",
            "let T: [2]i64 = [1, 2]\nup fn main() -> i64 {\n    T[1] += 5\n    return T[1]\n}\n",
            "cannot assign to part of immutable binding 'T'",
        ),
    ];
    for (name, code, expected) in cases {
        let msg = check_snippet_error(name, code);
        assert!(msg.contains(expected), "{name}: unexpected error: {msg}");
    }
}

#[test]
fn test_let_still_changes_through_pointers_and_methods() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "let_pointer_writes",
        r#"
use std.io

type S = { a: i64 }
type Counter = { n: i64 }
fn Counter.bump(self: *Counter) { self.n += 1 }
fn set(p: *i64) { p.* = 2 }

var MODULE_VAR = S { a: 1 }

up fn main() -> i64 {
    // A `*T` is the explicit way to mutate: through a pointer held in a `let`,
    // through a slice, through `&x` of a `let`, and through a `self: *T` method.
    var s = S { a: 1 }
    let p = &s
    p.a = 7
    var arr: [2]i64 = [1, 2]
    let sl = arr[0..2]
    sl[0] = 9
    let x: i64 = 1
    set(&x)
    let c = Counter { n: 1 }
    c.bump()
    MODULE_VAR.a = 4
    io.print_i64(s.a)
    io.print(" ")
    io.print_i64(arr[0])
    io.print(" ")
    io.print_i64(x)
    io.print(" ")
    io.print_i64(c.n)
    io.print(" ")
    io.println_i64(MODULE_VAR.a)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "7 9 2 2 4\n");
}

#[test]
fn test_module_let_is_read_only_memory() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Writing through a pointer to a module-level `let` faults instead of letting the
    // stored value drift from the compile-time value used for `[N]i64`.
    let (code, _) = compile_and_run_snippet(
        "module_let_fault",
        r#"
let N: i64 = 4

up fn main() -> i64 {
    var buf: [N]i64 = [0; N]
    let p = &N
    p.* = 64
    loop i in 0..N { buf[i] = 1 }
    return 0
}
"#,
    );
    assert_eq!(code as u32, 0xC000_0005, "expected STATUS_ACCESS_VIOLATION");
}

#[test]
fn test_module_let_reads_fold_to_constants() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "module_let_fold",
        r#"
use std.io

type Rec = { a: i8, b: u16, c: i32, d: f32, e: f64, f: bool }
let B: u8 = 250
let SB: i8 = -3
let H: i16 = -1234
let W: u32 = 4000000000
let F: f64 = 2.5
let F32V: f32 = 1.25
let R = Rec { a: -5, b: 60000, c: -100000, d: 0.75, e: -9.5, f: true }
let TABLE: [4]i32 = [-1, 2, -3, 4]
let NAME: str = "hello"

up fn main() -> i64 {
    io.print_i64(B as i64 + SB as i64 + H as i64)
    io.print(" ")
    io.print_i64(W as i64)
    io.print(" ")
    io.print_i64((F * 10.0) as i64 + (F32V * 100.0) as i64)
    io.print(" ")
    io.print_i64(R.a as i64 + R.b as i64 + R.c as i64)
    io.print(" ")
    io.print_i64((R.d * 100.0) as i64 + (R.e * 10.0) as i64)
    io.print(" ")
    io.print_i64(if R.f { 1 } else { 0 })
    io.print(" ")
    io.print_i64(TABLE[0] as i64 + TABLE[2] as i64)
    io.print(" ")
    io.print_i64(NAME.len)
    io.print(" ")
    io.println(NAME)
    var i: i64 = 1
    return TABLE[i] as i64 // variable index: still a load from read-only memory
}
"#,
    );
    assert_eq!(code, 2);
    assert_eq!(stdout, "-987 4000000000 150 -40005 -20 1 -4 5 hello\n");

    // The constant reads in the loop disappear entirely from the optimized IR.
    let dir = std::env::temp_dir().join(format!("strata_fold_ir_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
let K: i64 = 3
let T: [4]i64 = [10, 20, 30, 40]
var SINK: i64 = 0

fn scale(n: i64) -> i64 {
    var s: i64 = 0
    loop i in 0..n { s += i * K + T[2] }
    return s
}

var MANY: i64 = 1000
up fn main() -> i64 {
    SINK = scale(MANY)
    return 0
}
"#,
    )
    .unwrap();
    let out = compile_file(&src, Some(std_dir())).unwrap();
    let _ = fs::remove_dir_all(&dir);
    let dump = out.ir.dump();
    let start = dump.find("fn m0_scale").expect("scale in IR");
    let body = &dump[start..start + dump[start..].find("\n}").unwrap()];
    assert!(!body.contains("GlobalAddr"), "constant reads were not folded:\n{body}");
}

/// Write `files` into a fresh temp directory and return its path.
fn write_project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("strata_proj_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (file, code) in files {
        fs::write(dir.join(file), code).unwrap();
    }
    dir
}

#[test]
fn test_conflicting_imports_are_rejected() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let a = "up fn magic() -> i64 { return 42 }\n";
    let b = "up fn magic() -> i64 { return 1 }\n";
    let via = "use a\nup use a.magic\n";
    let main_facade = "use facade\nup fn main() -> i64 { return facade.magic() }\n";

    let rejected = [
        ("relift_pair", "use a\nuse b\nup use a.magic\nup use b.magic\n", main_facade, "imported from both 'a' and 'b'"),
        ("relift_whole", "use a\nuse b\nup use a\nup use b\n", main_facade, "conflicts with a different 'magic'"),
        ("direct", "", "use a.magic\nuse b.magic\nup fn main() -> i64 { return magic() }\n", "imported from both 'a' and 'b'"),
        ("alias", "", "use a as m\nuse b as m\nup fn main() -> i64 { return m.magic() }\n", "'m' already names another imported module"),
    ];
    for (name, facade, main, expected) in rejected {
        let dir = write_project(name, &[("a.str", a), ("b.str", b), ("facade.str", facade), ("main.str", main)]);
        let err = check_file(&dir.join("main.str"), Some(std_dir())).unwrap_err();
        let _ = fs::remove_dir_all(&dir);
        assert!(err.message.contains(expected), "{name}: unexpected error: {err}");
    }

    // The same symbol reached along several paths, or a renamed import, stays legal.
    let accepted = [
        ("rename", "use a\nuse b\nup use a.magic\nup use b.magic as other\n", main_facade),
        ("whole_and_one", "use a\nup use a\nup use a.magic\n", main_facade),
        ("diamond", "use via1\nuse via2\nup use via1\nup use via2\n", main_facade),
        ("diamond_direct", "", "use via1.magic\nuse via2.magic\nup fn main() -> i64 { return magic() }\n"),
        ("alias_repeat", "", "use a as m\nuse a as m\nup fn main() -> i64 { return m.magic() }\n"),
    ];
    for (name, facade, main) in accepted {
        let dir = write_project(
            name,
            &[("a.str", a), ("b.str", b), ("via1.str", via), ("via2.str", via), ("facade.str", facade), ("main.str", main)],
        );
        let (code, _) = compile_and_run_file(&dir.join("main.str"));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(code, 42, "{name}");
    }
}

#[test]
fn test_vec_reserve_failure_stops_before_corrupting() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // An allocation that cannot succeed, and a size that overflows i64, both stop the program
    // through an assertion (exit code 1) instead of leaving a null buffer behind.
    for (name, cap) in [("vec_oom", "1099511627776"), ("vec_overflow", "4611686018427387904")] {
        let (code, stdout) = compile_and_run_snippet(
            name,
            &format!(
                "use std.vec\nuse std.io\nuse std.mem\nup fn main() -> i64 {{\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(1)\n    v.reserve({cap})\n    io.println(\"unreachable\")\n    v.push(7)\n    return 0\n}}\n"
            ),
        );
        assert_eq!(code, 1, "{name}");
        assert_eq!(stdout, "", "{name}");
    }
}

#[test]
fn test_coff_str_globals_survive_linking() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    let dir = write_project(
        "coff_str",
        &[
            (
                "lib.str",
                "let NAME: str = \"hello\"\nvar TITLE: str = \"abc\"\nup fn name_len() -> i64 { return NAME.len }\nup fn first() -> i64 { return NAME[0] as i64 }\nup fn title_last() -> i64 { return TITLE[2] as i64 }\n",
            ),
            (
                "app.str",
                "extern \"obj\" fn name_len() -> i64\nextern \"obj\" fn first() -> i64\nextern \"obj\" fn title_last() -> i64\nlet LOCAL: str = \"xyz\"\nup fn main() -> i64 { return name_len() + first() + title_last() + (LOCAL[1] as i64) }\n",
            ),
        ],
    );
    let lib_obj = compile_coff_obj(&dir.join("lib.str"), Some(std_dir())).expect("compile lib.obj");
    let app_obj = compile_coff_obj(&dir.join("app.str"), Some(std_dir())).expect("compile app.obj");
    let exe_bytes = strata::linker::link_coff_objects(&[&app_obj, &lib_obj]).expect("link");
    let exe_path = dir.join("app.exe");
    fs::write(&exe_path, &exe_bytes).unwrap();
    let output = Command::new(&exe_path).output().expect("run app.exe");
    let _ = fs::remove_dir_all(&dir);
    // 5 + 'h' (104) + 'c' (99) + 'y' (121)
    assert_eq!(output.status.code(), Some(329));
}

#[test]
fn test_aggregate_assignment_may_read_its_own_target() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // The new value is finished before the target changes, however the value is built.
    let (code, stdout) = compile_and_run_snippet(
        "aggregate_self_assign",
        r#"
use std.io

type S = { a: i64, b: i64 }
type Big = { a: i64, b: i64, c: i64, d: i64 }

var gs: S = S { a: 1, b: 2 }
fn flip_global() -> S { return S { a: gs.b, b: gs.a } }
fn flip_through(q: *S) -> S { return S { a: q.b, b: q.a } }
fn p(n: i64) { io.print_i64(n) io.print(" ") }

up fn main() -> i64 {
    var s = S { a: 1, b: 2 }
    s = S { a: s.b, b: s.a }
    p(s.a * 10 + s.b)
    var g = Big { a: 1, b: 2, c: 3, d: 4 }
    g = Big { a: g.d, b: g.c, c: g.b, d: g.a }
    p(g.a * 1000 + g.b * 100 + g.c * 10 + g.d)
    var arr: [3]i64 = [1, 2, 3]
    arr = [arr[2], arr[1], arr[0]]
    p(arr[0] * 100 + arr[1] * 10 + arr[2])
    var t = (1, 2)
    t = (t.1, t.0)
    p(t.0 * 10 + t.1)
    let ps = &s
    ps.* = S { a: ps.b, b: ps.a }
    p(s.a * 10 + s.b)
    s = flip_through(&s)
    p(s.a * 10 + s.b)
    gs = flip_global()
    p(gs.a * 10 + gs.b)
    var pair: [2]S = [S { a: 1, b: 2 }, S { a: 3, b: 4 }]
    pair = [pair[1], pair[0]]
    p(pair[0].a * 1000 + pair[0].b * 100 + pair[1].a * 10 + pair[1].b)
    // Slicing a slice into itself, and a value that never reads the target.
    var rest = arr[0..3]
    rest = rest[1..]
    p(rest.len * 10 + rest[0])
    let n = rest.len
    s = S { a: n, b: n + 5 }
    p(s.a * 10 + s.b)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "21 4321 321 21 12 21 21 3412 22 27 ");
}

#[test]
fn test_read_after_reassigning_a_pointer_variable() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A value stored through a pointer variable is not reused for a read made after the
    // variable points somewhere else.
    let (code, stdout) = compile_and_run_snippet(
        "pointer_reassign",
        r#"
use std.io

type Node = { val: i64, next: ?*Node }

fn store_then_move(a: *i64, b: *i64) -> i64 {
    var q = a
    q.* = 1
    q = b
    return q.*
}
fn load_then_move(a: *i64, b: *i64) -> i64 {
    var q = a
    let x = q.*
    q = b
    let y = q.*
    return x * 10 + y
}
fn walk(n: *Node) -> i64 {
    var c = n
    c.val = 100
    let c1 = c.next
    if c1 == null { return -1 }
    c = c1
    let r = c.val
    c.val = 7
    let c2 = c.next
    if c2 == null { return -1 }
    c = c2
    return r * 10 + c.val
}

up fn main() -> i64 {
    var a: i64 = 3
    var b: i64 = 5
    io.print_i64(store_then_move(&a, &b))
    io.print(" ")
    a = 3
    io.print_i64(load_then_move(&a, &b))
    io.print(" ")
    var n3 = Node { val: 3, next: null }
    var n2 = Node { val: 2, next: &n3 }
    var n1 = Node { val: 1, next: &n2 }
    io.println_i64(walk(&n1))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "5 35 23\n");
}

#[test]
fn test_float_comparisons_with_nan() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Every comparison with NaN is false except `!=`. The NaN comes from a `var` so the
    // comparisons run as generated code instead of being folded.
    let (code, stdout) = compile_and_run_snippet(
        "nan_compare",
        r#"
use std.io

var ZERO: f64 = 0.0
var ZERO32: f32 = 0.0

fn b(v: bool) { if v { io.print("1") } else { io.print("0") } }

up fn main() -> i64 {
    let nan = ZERO / ZERO
    let one: f64 = ZERO + 1.0
    b(nan == nan) b(nan != nan) b(nan < one) b(nan <= one) b(nan > one) b(nan >= one)
    b(one < nan) b(one <= nan) b(one > nan) b(one >= nan) b(one == nan) b(one != nan)
    io.print(" ")
    let nan32 = ZERO32 / ZERO32
    let one32: f32 = ZERO32 + 1.0
    b(nan32 == nan32) b(nan32 != nan32) b(nan32 < one32) b(nan32 <= one32) b(one32 > nan32) b(one32 >= nan32)
    io.print(" ")
    // Ordinary values keep their ordering.
    let two = one + one
    b(one < two) b(one <= two) b(one > two) b(one >= two) b(one == two) b(one != two)
    b(two < one) b(two <= one) b(two > one) b(two >= one) b(one == one) b(one <= one) b(one >= one)
    io.println("")
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "010000000001 010000 1100010011111\n");
}

#[test]
fn test_assignment_needs_a_storage_location() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let cases = [
        ("assign_tuple", "up fn main() -> i64 {\n    var x: i64 = 1\n    var y: i64 = 2\n    (x, y) = (y, x)\n    return x\n}\n"),
        ("assign_literal", "up fn main() -> i64 {\n    7 = 5\n    return 0\n}\n"),
        ("assign_call", "fn f() -> i64 { return 3 }\nup fn main() -> i64 {\n    f() = 5\n    return 0\n}\n"),
        ("assign_sum", "up fn main() -> i64 {\n    var x: i64 = 1\n    (x + 1) = 5\n    return x\n}\n"),
        ("assign_temp_field", "type V = { x: i64 }\nfn mk() -> V { return V { x: 1 } }\nup fn main() -> i64 {\n    mk().x = 9\n    return 0\n}\n"),
    ];
    for (name, code) in cases {
        let msg = check_snippet_error(name, code);
        assert!(msg.contains("cannot assign to this expression"), "{name}: unexpected error: {msg}");
    }

    // A slice's `len` and `ptr` read like fields, so the error says to reslice.
    let slice_cases = [
        ("assign_slice_len", "s.len = 2", "cannot assign to a slice's 'len'"),
        ("assign_slice_len_compound", "s.len -= 1", "cannot assign to a slice's 'len'"),
        ("assign_slice_ptr", "s.ptr = &arr[1]", "cannot assign to a slice's 'ptr'"),
    ];
    for (name, stmt, expected) in slice_cases {
        let code = format!(
            "up fn main() -> i64 {{\n    var arr: [4]i64 = [1, 2, 3, 4]\n    var s = arr[0..4]\n    {stmt}\n    return s.len\n}}\n"
        );
        let msg = check_snippet_error(name, &code);
        assert!(
            msg.contains(expected) && msg.contains("Reslice instead"),
            "{name}: unexpected error: {msg}"
        );
    }

    // A pointer returned by a call does name storage.
    let (code, _) = compile_and_run_snippet(
        "assign_through_call_pointer",
        "type V = { x: i64, items: [2]i64 }\nfn same(p: *V) -> *V { return p }\nup fn main() -> i64 {\n    var v = V { x: 1, items: [1, 2] }\n    same(&v).x = 30\n    same(&v).items[1] = 12\n    same(&v).* = V { x: v.x, items: [v.items[1], 0] }\n    return v.x + v.items[0]\n}\n",
    );
    assert_eq!(code, 42);
}

#[test]
fn test_defer_cannot_leave_its_scope() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let cases = [
        ("defer_break", "up fn main() -> i64 {\n    loop i in 0..3 { defer break }\n    return 0\n}\n", "'break' cannot leave a 'defer'"),
        ("defer_continue", "up fn main() -> i64 {\n    loop i in 0..3 { defer continue }\n    return 0\n}\n", "'continue' cannot leave a 'defer'"),
        ("defer_return", "fn g() -> i64 {\n    defer return 5\n    return 1\n}\nup fn main() -> i64 { return g() }\n", "'return' is not allowed inside 'defer'"),
        ("defer_nested_return", "fn g(c: bool) -> i64 {\n    defer { if c { return 5 } }\n    return 1\n}\nup fn main() -> i64 { return g(true) }\n", "'return' is not allowed inside 'defer'"),
        ("defer_try", "fn may() -> i64 ! i64 { return err(1) }\nfn g() -> i64 ! i64 {\n    defer try may()\n    return ok(1)\n}\nup fn main() -> i64 { return g() catch 9 }\n", "'try' is not allowed inside 'defer'"),
        ("defer_outer_label", "up fn main() -> i64 {\n    'a: loop { defer { loop { break 'a } } }\n    return 0\n}\n", "unknown loop label 'a'"),
        ("fn_literal_outer_label", "up fn main() -> i64 {\n    'a: loop {\n        let f = fn() -> i64 { loop { break 'a } return 1 }\n        return f()\n    }\n    return 0\n}\n", "unknown loop label 'a'"),
    ];
    for (name, code, expected) in cases {
        let msg = check_snippet_error(name, code);
        assert!(msg.contains(expected), "{name}: unexpected error: {msg}");
    }

    // A loop opened inside the `defer` is its own, and a function literal there may return.
    let (code, _) = compile_and_run_snippet(
        "defer_inner_loop",
        "up fn main() -> i64 {\n    var t: i64 = 0\n    loop i in 0..3 {\n        defer {\n            loop j in 0..5 {\n                if j == 2 { break }\n                if j == 0 { t += 10\n                    continue }\n                t += 1\n            }\n            let f = fn(x: i64) -> i64 { return x + 1 }\n            t = f(t)\n        }\n    }\n    return t\n}\n",
    );
    assert_eq!(code, 36);
}

#[test]
fn test_catch_handler_can_break_and_continue() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let (code, stdout) = compile_and_run_snippet(
        "catch_break_continue",
        r#"
use std.io

fn may(n: i64) -> i64 ! i64 {
    if n < 0 { return err(n) }
    return ok(n)
}

up fn main() -> i64 {
    var t: i64 = 0
    loop i in 0..5 {
        let a = may(2 - i) catch { break }
        t += a + 10
    }
    io.print_i64(t)
    io.print(" ")
    var skipped: i64 = 0
    var kept: i64 = 0
    'outer: loop i in 0..4 {
        loop j in 0..4 {
            let v = may(j - i) catch |e| {
                skipped += 1
                continue 'outer
            }
            kept += v
        }
    }
    io.print_i64(skipped)
    io.print(" ")
    io.println_i64(kept)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    // i = 0 keeps 0+1+2+3; every later row starts below zero and skips at once.
    assert_eq!(stdout, "33 3 6\n");

    let msg = check_snippet_error(
        "catch_break_no_loop",
        "fn may() -> i64 ! i64 { return err(1) }\nup fn main() -> i64 {\n    let a = may() catch { break }\n    return a\n}\n",
    );
    assert!(msg.contains("'break' outside of loop"), "unexpected error: {msg}");
}

#[test]
fn test_minimum_i64_formats() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "min_i64_format",
        r#"
use std.io
use std.fmt
use std.mem

fn id(x: i64) -> i64 { return x }

up fn main() -> i64 {
    let mn: i64 = id(1) << 63
    io.println_i64(mn)
    io.println_i64(mn + 1)
    io.println_i64(9223372036854775807)
    var sb = fmt.StringBuilder.new(&mem.heap)
    defer sb.free()
    sb.push_i64(mn)
    sb.push_byte(' ')
    sb.push_i64(-42)
    sb.push_byte(' ')
    sb.push_i64(0)
    sb.push_byte(' ')
    sb.push_i64_padded(mn, 22, '0')
    sb.push_byte(' ')
    sb.push_i64_padded(-7, 5, ' ')
    sb.push_byte(' ')
    sb.push_i64_padded(7, 5, '0')
    io.println(sb.as_str())
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "-9223372036854775808\n-9223372036854775807\n9223372036854775807\n-9223372036854775808 -42 0 -009223372036854775808    -7 00007\n"
    );
}

#[test]
fn test_unbounded_generic_instantiation_is_an_error() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let msg = check_snippet_error(
        "generic_growth",
        "fn f[T](x: T) -> T { return f[*T](&x).* }\nup fn main() -> i64 { return f[i64](1) }\n",
    );
    assert!(msg.contains("instantiated more than"), "unexpected error: {msg}");

    // Recursion that keeps the same type arguments is one instantiation.
    let (code, _) = compile_and_run_snippet(
        "generic_same_args",
        "fn count[T](x: T, n: i64) -> i64 {\n    if n == 0 { return 0 }\n    return 1 + count[T](x, n - 1)\n}\nup fn main() -> i64 { return count[i64](7, 40) + count[bool](true, 2) }\n",
    );
    assert_eq!(code, 42);
}

#[test]
fn test_narrow_integer_arithmetic_wraps_in_expressions() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A u8/u16/u32/i8/i16/i32 result has that width wherever it is used, not only once
    // it has been stored.
    let (code, stdout) = compile_and_run_snippet(
        "narrow_wrap",
        r#"
use std.io

fn id(x: i64) -> i64 { return x }
fn p(n: i64) { io.print_i64(n) io.print(" ") }

fn hash_inline(h: u32) -> u32 { return (h *% 16777619) >> 7 }
fn hash_stepwise(h: u32) -> u32 {
    let t: u32 = h *% 16777619
    return t >> 7
}
fn widen(a: u32, b: u32) -> i64 { return (a *% b) as i64 }

up fn main() -> i64 {
    let h: u32 = id(0x811C9DC5) as u32
    p(hash_inline(h) as i64)
    p(hash_stepwise(h) as i64)
    let nb: u8 = id(15) as u8
    p(((~nb) >> 4) as i64)
    let x: u8 = id(255) as u8
    if x +% 1 == 0 { p(1) } else { p(0) }
    p(((x +% x) / 2) as i64)
    let m: u16 = id(300) as u16
    p((m *% m) as i64)
    let top: u32 = id(0x80000000) as u32
    p((top << 1) as i64)
    let one: u32 = id(1) as u32
    p((-one) as i64)
    p(((0 -% one) / 2) as i64)
    let big: i32 = id(2147483647) as i32
    if big +% 1 < 0 { p(1) } else { p(0) }
    let low: i8 = id(-128) as i8
    p((-low) as i64)
    p((low / (id(-1) as i8)) as i64)
    p(widen(id(65536) as u32, id(65537) as u32))
    var arr: [4]i64 = [10, 20, 30, 40]
    let i: u8 = id(254) as u8
    p(arr[i +% 3])
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "661690 661690 15 1 127 24464 0 4294967295 2147483647 1 -128 -128 65536 20 "
    );
}

#[test]
fn test_binary_operators_need_operands_they_apply_to() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let pre = "type S = { a: i64, b: i64 }\nfn may(n: i64) -> i64 ! i64 { return ok(n) }\nup fn main() -> i64 {\n    let s = S { a: 1, b: 2 }\n    let t = S { a: 1, b: 3 }\n    let f: f64 = 7.5\n    let yes = true\n    var pv: i64 = 0\n    let p = &pv\n    let name = \"abc\"\n    let xs: [2]i64 = [1, 2]\n    let pair = (1, 2)\n";
    let cases = [
        ("struct_add", "let u = s + t", "operator '+' requires integer or float operands, found S"),
        ("str_eq", "if name == name[0..2] { return 1 }", "cannot compare strings; use str.eq"),
        ("error_union_eq", "if may(1) == may(1) { return 1 }", "cannot compare error unions"),
        ("float_mod", "let r = f % 2.0", "operator '%' requires integer operands, found f64"),
        ("float_and", "let r = f & f", "operator '&' requires integer operands, found f64"),
        ("float_shl", "let r = f << f", "operator '<<' requires integer operands, found f64"),
        ("bool_add", "let r = yes + yes", "operator '+' requires integer or float operands, found bool"),
        ("bool_lt", "if yes < yes { return 1 }", "operator '<' requires integer, float or pointer operands, found bool"),
        ("bool_or_bits", "let r = yes | yes", "operator '|' requires integer operands, found bool"),
        ("ptr_sub", "let d = p - p", "operator '-' requires integer or float operands, found *i64"),
    ];
    for (name, stmt, expected) in cases {
        let code = format!("{pre}    {stmt}\n    return 0\n}}\n");
        let msg = check_snippet_error(name, &code);
        assert!(msg.contains(expected), "{name}: unexpected error: {msg}");
    }
    // Records, arrays and tuples compare through `std.reflect`'s `eq` (M345): `s` and `t` differ in
    // `b`, `xs` equals itself, and `pair != pair` is false.
    let compared = format!("{pre}    if s == t {{ return 1 }}\n    if xs != xs {{ return 2 }}\n    if pair != pair {{ return 3 }}\n    let u = S {{ a: 1, b: 2 }}\n    if s != u {{ return 4 }}\n    return 9\n}}\n");
    assert_eq!(compile_and_run_snippet("aggregates_compare", &compared).0, 9);

    // What stays legal: scalars, pointers, function pointers and payload-free unions.
    let (code, _) = compile_and_run_snippet(
        "operators_allowed",
        "type Color = | Red | Green\nfn one() -> i64 { return 1 }\nup fn main() -> i64 {\n    var xs: [3]i64 = [1, 2, 3]\n    let a = &xs[0]\n    let b = &xs[2]\n    let f = one\n    var n: i64 = 0\n    if a < b && b >= a && a != b && a == a { n += 1 }\n    if f == one { n += 2 }\n    if Color.Red != Color.Green && true == true && 'a' < 'b' { n += 4 }\n    if 1.5 < 2.5 && (7 % 4) == 3 && (6 & 3) == 2 { n += 8 }\n    return n\n}\n",
    );
    assert_eq!(code, 15);
}

#[test]
fn test_catch_handler_must_yield_the_ok_type_or_leave() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let pre = "type S = { a: i64 }\nfn may(n: i64) -> i64 ! i64 { if n < 0 { return err(n) } return ok(n) }\nfn mk(n: i64) -> S ! i64 { if n < 0 { return err(n) } return ok(S { a: n }) }\nup fn main() -> i64 {\n";
    let cases = [
        ("catch_empty", "let a = may(-1) catch |e| { }\n    return a", "'catch' handler must end with a value of type i64"),
        ("catch_statement_only", "var n: i64 = 0\n    let a = may(-1) catch { n += 1 }\n    return a + n", "'catch' handler must end with a value of type i64"),
        ("catch_half_if", "let a = may(-1) catch |e| { if e < 0 { return 1 } }\n    return a", "'catch' handler must end with a value of type i64"),
        ("catch_float_for_int", "let a = may(-1) catch { 2.5 }\n    return a", "'catch' handler yields f64, but it must yield i64"),
        ("catch_str_for_int", "let a = may(-1) catch { \"text\" }\n    return a", "'catch' handler yields str, but it must yield i64"),
        ("catch_int_for_struct", "let s = mk(-1) catch { 7 }\n    return s.a", "'catch' handler yields i64, but it must yield S"),
    ];
    for (name, body, expected) in cases {
        let code = format!("{pre}    {body}\n}}\n");
        let msg = check_snippet_error(name, &code);
        assert!(msg.contains(expected), "{name}: unexpected error: {msg}");
    }

    // A value of the right type and a handler that always leaves both pass.
    let (code, _) = compile_and_run_snippet(
        "catch_handlers_allowed",
        "type S = { a: i64 }\nfn may(n: i64) -> i64 ! i64 { if n < 0 { return err(n) } return ok(n) }\nfn mk(n: i64) -> S ! i64 { if n < 0 { return err(n) } return ok(S { a: n }) }\nfn pick(n: i64) -> i64 {\n    let v = may(n) catch |e| {\n        if e < -5 { return 100 } else { return 200 }\n    }\n    return v\n}\nup fn main() -> i64 {\n    var n: i64 = 0\n    let a = may(-1) catch |e| { n += 1\n        e + 11 }\n    let s = mk(-1) catch { S { a: 20 } }\n    let b: u8 = (may(-1) catch { 5 }) as u8\n    return a + s.a + n + (b as i64) + pick(-9) - 100 + pick(-2) - 200 + pick(5)\n}\n",
    );
    assert_eq!(code, 10 + 20 + 1 + 5 + 5);
}

#[test]
fn test_function_cannot_fall_off_its_end() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let expected = "can reach its end without returning a value";
    let cases = [
        ("fall_empty", "fn f(a: i64) -> i64 { }\nup fn main() -> i64 { return f(1) }\n"),
        ("fall_half_if", "fn f(a: i64) -> i64 { if a > 0 { return 1 } }\nup fn main() -> i64 { return f(1) }\n"),
        ("fall_method", "type S = { a: i64 }\nfn S.get(self: *S) -> i64 { if self.a > 0 { return 1 } }\nup fn main() -> i64 { var s = S { a: 1 }\n    return s.get() }\n"),
        ("fall_generic", "fn first[T](a: T, b: T, yes: bool) -> T { if yes { return a } }\nup fn main() -> i64 { return first[i64](1, 2, true) }\n"),
        ("fall_fn_literal", "up fn main() -> i64 {\n    let f = fn(x: i64) -> i64 { if x > 0 { return 1 } }\n    return f(1)\n}\n"),
        ("fall_loop_with_break", "fn f(a: i64) -> i64 {\n    loop { if a > 0 { break } }\n}\nup fn main() -> i64 { return f(1) }\n"),
        ("fall_loop_break_in_catch", "fn may(n: i64) -> i64 ! i64 { return err(n) }\nfn f(a: i64) -> i64 {\n    loop { let v = may(a) catch { break } }\n}\nup fn main() -> i64 { return f(1) }\n"),
        ("fall_while_true", "fn f(a: i64) -> i64 {\n    loop true { if a > 0 { return 1 } }\n}\nup fn main() -> i64 { return f(1) }\n"),
        ("fall_int_match_no_wildcard", "fn f(a: i64) -> i64 {\n    match a {\n        0 => return 1\n        1 => return 2\n    }\n}\nup fn main() -> i64 { return f(1) }\n"),
        ("fall_guarded_match", "type C = | Red | Green\nfn f(c: C, n: i64) -> i64 {\n    match c {\n        C.Red if n > 0 => return 1\n        C.Red => { }\n        C.Green => return 2\n    }\n}\nup fn main() -> i64 { return f(C.Red, 1) }\n"),
        ("fall_error_union", "fn f(a: i64) -> i64 ! i64 { if a > 0 { return ok(1) } }\nup fn main() -> i64 { return f(1) catch 0 }\n"),
    ];
    for (name, code) in cases {
        let msg = check_snippet_error(name, code);
        assert!(msg.contains(expected), "{name}: unexpected error: {msg}");
    }

    // Shapes whose end cannot be reached need no trailing `return`.
    let (code, _) = compile_and_run_snippet(
        "no_fall_through_shapes",
        "type C = | Red | Green | Blue(i64)\nfn by_if(a: i64) -> i64 { if a > 0 { return 1 } else if a < 0 { return 2 } else { return 3 } }\nfn by_match(c: C) -> i64 {\n    match c {\n        C.Red => return 10\n        C.Green => { return 20 }\n        C.Blue(n) => return n\n    }\n}\nfn by_wildcard(a: i64) -> i64 {\n    match a {\n        0 => return 100\n        _ => return 200\n    }\n}\nfn by_endless_loop(a: i64) -> i64 {\n    var n = a\n    loop {\n        n += 1\n        loop j in 0..3 { if j == 1 { break } }\n        if n > 5 { return n }\n    }\n}\nfn by_block(a: i64) -> i64 { { return a } }\nfn nothing() { }\nup fn main() -> i64 {\n    nothing()\n    return by_if(1) + by_if(-1) + by_if(0) + by_match(C.Red) + by_match(C.Green) + by_match(C.Blue(30)) + by_wildcard(0) + by_wildcard(9) + by_endless_loop(0) + by_block(4)\n}\n",
    );
    assert_eq!(code, 1 + 2 + 3 + 10 + 20 + 30 + 100 + 200 + 6 + 4);
}

#[test]
fn test_error_union_with_no_success_value() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // `void ! E`: success is `ok()`, and `try` / `catch` on it run the call and take the
    // error path whether they are bound with `let`, discarded with `_ =`, or bare statements.
    let (code, stdout) = compile_and_run_snippet(
        "void_error_union",
        r#"
use std.io

type E = | Bad | Worse(i64)
var calls: i64 = 0

fn nothing() { calls += 100 }
fn act(n: i64) -> void ! i64 {
    calls += 1
    if n < 0 { return err(n) }
    return ok()
}
fn act2(n: i64) -> void ! E {
    if n < 0 { return err(E.Worse(n)) }
    return ok(nothing())
}
fn by_let(n: i64) -> i64 ! i64 {
    let _ = try act(n)
    return ok(1)
}
fn by_discard(n: i64) -> i64 ! i64 {
    _ = try act(n)
    return ok(2)
}
fn by_statement(n: i64) -> i64 ! i64 {
    defer io.print("d ")
    try act(n)
    return ok(3)
}
fn chain(n: i64) -> void ! i64 {
    try act(n)
    try act(n + 1)
    return ok()
}
fn p(n: i64) { io.print_i64(n) io.print(" ") }

up fn main() -> i64 {
    p(by_let(-3) catch |x| { x })
    p(by_discard(-4) catch |x| { x })
    p(by_statement(-5) catch |x| { x })
    p(by_let(1) catch 0)
    p(by_discard(1) catch 0)
    p(by_statement(1) catch 0)
    io.println("")
    act(-7) catch |e| { p(e) }
    _ = act(-8) catch |e| { p(e) }
    let _ = act(-9) catch |e| { p(e) }
    act(1) catch |e| { p(e) }
    act(-1) catch { p(77) }
    let _ = act(-1) catch { 0 }
    act2(-2) catch |e| { match e { E.Bad => p(0)  E.Worse(v) => p(v) } }
    act2(5) catch { p(-1) }
    loop i in 0..4 { act(1 - i) catch { break } }
    chain(-1) catch |e| { p(e) }
    chain(5) catch |e| { p(e) }
    io.println("")
    io.println_i64(calls)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    // 18 calls to `act`, plus 100 from the one successful `act2`.
    assert_eq!(stdout, "-3 -4 d -5 1 2 d 3 \n-7 -8 -9 77 -2 -1 \n118\n");

    let msg = check_snippet_error(
        "ok_without_value_for_i64",
        "fn f() -> i64 ! i64 { return ok() }\nup fn main() -> i64 { return f() catch 0 }\n",
    );
    assert!(msg.contains("'ok()' carries no value"), "unexpected error: {msg}");

    // A no-value success still has to be handled: ignoring the error is an error.
    let msg = check_snippet_error(
        "void_error_union_must_use",
        "fn act() -> void ! i64 { return ok() }\nup fn main() -> i64 {\n    act()\n    return 0\n}\n",
    );
    assert!(msg.contains("unused error union"), "unexpected error: {msg}");

    // The std functions that used to return a placeholder zero, as bare statements.
    let (code, stdout) = compile_and_run_snippet(
        "void_error_union_std",
        r#"
use std.io
use std.env
use std.mem

fn apply(name: str, value: str) -> void ! env.EnvErr {
    try env.set(name, value)
    return ok()
}

fn shown(name: str, a: *mem.Arena) -> str {
    let v = env.get(name, a) catch { return "failed" }
    if v == null { return "missing" }
    return v
}

up fn main() -> i64 {
    var arena = mem.Arena.pages(65536)
    defer arena.destroy()
    apply("STRATA_VOID_EU", "first") catch { return 1 }
    io.print(shown("STRATA_VOID_EU", &arena))
    io.print(" ")
    env.set("STRATA_VOID_EU", "second") catch { return 2 }
    io.print(shown("STRATA_VOID_EU", &arena))
    io.print(" ")
    env.unset("STRATA_VOID_EU") catch { return 3 }
    io.println(shown("STRATA_VOID_EU", &arena))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "first second missing\n");
}

#[test]
fn test_float_register_copy_is_a_whole_register_move() {
    // Kept in Rust: it calls the compiler's own parts directly.
    // `vmovsd` between registers keeps part of the destination, so the CPU has to wait for
    // whatever last wrote that register. Unrelated float code then runs as one long chain.
    // The copy must stay `vmovaps` (opcode 28, or 29 from the other end), which overwrites it all.
    use strata::codegen::x86_64::{Asm, Xmm};

    let mut asm = Asm::new();
    asm.copy_xmm(Xmm::Xmm6, Xmm::Xmm7);
    assert_eq!(asm.code, [0xC5, 0xF8, 0x28, 0xF7]);

    let mut asm = Asm::new();
    asm.copy_xmm(Xmm::Xmm8, Xmm::Xmm0);
    assert_eq!(asm.code, [0xC5, 0x78, 0x28, 0xC0]);

    let mut asm = Asm::new();
    asm.copy_xmm(Xmm::Xmm1, Xmm::Xmm11);
    assert_eq!(asm.code, [0xC5, 0x78, 0x29, 0xD9]);

    // Copying a register to itself emits nothing.
    let mut asm = Asm::new();
    asm.copy_xmm(Xmm::Xmm6, Xmm::Xmm6);
    assert!(asm.code.is_empty());
}

#[test]
fn test_disassembler_decodes_float_and_vector_code() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let dir = write_project(
        "disasm_float",
        &[(
            "main.str",
            r#"
use std.io
use std.simd
use std.math
use std.bits as words

var bits: u64 = 0xF0F0
var start: f32 = 0.37

// Not inlined (it recurses), so its f32 argument is passed in a register pair.
fn halve(x: f32, n: i64) -> f32 {
    if n == 0 { return x }
    return halve(x * 0.5, n - 1) + 0.25
}

// Ten floats kept over a call: more than the registers below xmm8 that a call preserves.
fn same(a: f64) -> f64 {
    return a
}
var other: fn(f64) -> f64 = same
fn crowd(a: f64) -> f64 {
    let b = a * 1.5
    let c = b * a
    let d = c + b
    let e = d * c
    let f = e - a
    let g = f * b
    let h = g + d
    let i = h * f
    let j = i - e
    let k = other(j)
    return k + a * b * c * d * e * f * g * h * i * j
}
var crowded: fn(f64) -> f64 = crowd

up fn main() -> i64 {
    io.println_i64(words.popcnt(bits) + words.ctz(bits) + words.clz(bits))
    let v1 = simd.F64x2 { x: 2.5, y: 4.0 }
    let v2 = simd.F64x2 { x: 1.5, y: 3.0 }
    let m2 = ((v1.add(v2)).sub(v2)).mul(v1.div(v2))
    let i1 = simd.I32x4 { a: 10, b: 20, c: 30, d: 40 }
    let i2 = simd.I32x4 { a: 1, b: 2, c: 3, d: 4 }
    let si = (i1.add(i2)).sub(i2)
    let a = simd.F64x4 { x: 10.0, y: 20.0, z: 30.0, w: 40.0 }
    let b = simd.F64x4 { x: 1.0, y: 2.0, z: 3.0, w: 4.0 }
    let q = (((a.add(b)).sub(b)).mul(b)).div(b)
    // Single-precision arithmetic of its own: `math.sin` works in f64 since M354.
    let g: f32 = math.sin(start) * 2.5 + math.sqrt(start) - start * 0.5
    let f: f32 = (if g > start { g } else { start }) + ((g * 8.0) as i64) as f32
    if f > start { io.println("over") }
    let d: f64 = (f as f64) / math.sqrt(m2.y + 9.0)
    io.println_i64((d * 100.0) as i64 + (si.a as i64) + (q.w as i64) + ((d as f32) as i64))
    io.println_i64(math.f32_to_bits(f) as i64)
    let w: f32 = halve(math.f32_from_bits(((bits as u32) & 0x7FFFFF) | 0x3F800000) * f, 3)
    io.println_i64(crowded(d) as i64)
    io.println_i64((w * 1000.0) as i64)
    return 0
}
"#,
        )],
    );
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);

    // Nothing falls through to raw bytes or a placeholder name. One undecoded instruction
    // shifts every instruction after it.
    for marker in [" db 0x", "sse2 0x", " alu ", "grp3", "grp5", " shift ", " vex ", "<eof>"] {
        assert!(!text.contains(marker), "disassembly contains {marker:?}");
    }
    // Every function ends where its code does.
    for func in text.split("\n0x").skip(1) {
        let last = func.lines().rfind(|l| l.starts_with("  ")).unwrap_or("");
        assert!(
            // `int3`: after the call that stops the program, which returns to nothing.
            last.ends_with(" ret") || last.contains(" jmp ") || last.ends_with(" nop") || last.ends_with(" int3"),
            "function does not end in ret, jmp or a stop: {last}"
        );
    }
    let expected = [
        // single precision
        "vmulss xmm", "vaddss xmm", "vsubss xmm", "vsqrtss xmm", "vucomiss xmm", "vcvtsi2ss xmm",
        "vcvttss2si r", "vcvtss2sd xmm", "vcvtsd2ss xmm",
        // double precision
        "vmulsd xmm", "vdivsd xmm", "vsqrtsd xmm", "vcvttsd2si r",
        // a copy names both operands as what they are
        "vmovaps xmm",
        // a constant read from memory, with what it is
        "; 2.5", "; 0.5",
        // registers above xmm7
        "xmm8",
        // several at a time, 128 and 256 bits
        "vaddpd xmm5, xmm5, [", "vpaddd xmm5, xmm5, [", "vaddpd ymm5, ymm5, [", "vmovups ymm5, [",
        "vzeroupper",
        // bit counting
        "popcnt r", "tzcnt r", "lzcnt r",
        // a byte widened into a full register
        "movzx rax, al",
    ];
    for needle in expected {
        assert!(text.contains(needle), "disassembly is missing {needle:?}");
    }
    // A register-to-register float copy is never shown with a general register.
    for line in text.lines().filter(|l| l.contains("movaps")) {
        let operands = line.rsplit("movaps").next().unwrap_or("");
        assert_eq!(operands.matches("xmm").count(), 2, "bad copy operands: {line}");
    }
}

#[test]
fn test_unreferenced_module_level_data_is_not_emitted() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Importing a module brings in every constant it declares. Only the data that
    // surviving code still refers to belongs in the binary.
    let dir = write_project(
        "prune_data",
        &[(
            "main.str",
            r#"
use std.io
use std.windows.Win32.UI.WindowsAndMessaging as wm
use std.windows.Win32.Graphics.Gdi as gdi

type Shape = interface { fn area() -> i64 }
type Square = { side: i64 }
fn Square.area(self: *Square) -> i64 { return self.side * self.side }

let TABLE: [4]i64 = [10, 20, 30, 40]
let UNUSED_TABLE: [64]i64 = [7; 64]
let NAME: str = "kept"
var counter: i64 = 5
var never_touched: i64 = 99

fn total(s: Shape) -> i64 { return s.area() }

up fn main() -> i64 {
    // A constant from an imported module: folded into the code.
    let style = (wm.WS_VISIBLE as i64) + (gdi.SRCCOPY as i64)
    // A read the optimizer cannot fold: TABLE has to exist.
    counter += 1
    let picked = TABLE[counter - 4]
    var sq = Square { side: 3 }
    io.print(NAME)
    io.print(" ")
    io.print_i64(picked + total(&sq) + counter)
    io.print(" ")
    io.println_i64(style)
    return 0
}
"#,
        )],
    );
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let names: Vec<&str> = out.ir.globals.iter().map(|g| g.name.as_str()).collect();
    let has = |suffix: &str| names.iter().any(|n| n.ends_with(suffix));
    assert!(has("_TABLE") && has("_NAME") && has("_counter"), "live data was dropped: {names:?}");
    assert!(!has("_UNUSED_TABLE") && !has("_never_touched"), "dead data was kept: {names:?}");
    // The two imported namespaces declare several thousand constants between them.
    assert!(names.len() <= 8, "expected only referenced data, found {}: {names:?}", names.len());
    assert!(
        out.link.exe_bytes.len() < 16_000,
        "binary is {} bytes; unreferenced data is being emitted again",
        out.link.exe_bytes.len()
    );
    // Ids are positions after renumbering.
    for (i, g) in out.ir.globals.iter().enumerate() {
        assert_eq!(g.id, i);
    }

    let exe_path = dir.join("prune_data.exe");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe_path).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(0));
    // TABLE[2] = 30, area 9, counter 6; WS_VISIBLE 0x10000000 + SRCCOPY 0x00CC0020
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), "kept 45 281804832\n");
}

#[test]
fn test_block_copy_and_zero_at_every_size() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // Copies and zeroes are expanded 16 bytes at a time with a tail of 8, 4, 2 and 1.
    // For each size the destination sits between two guard words: every byte has to
    // arrive, and nothing outside the block may change.
    let sizes: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 8, 9, 12, 13, 15, 16, 17, 23, 24, 31, 32, 33, 47, 48, 63, 64, 65, 100,
        127, 128, 129, 130, 200, 257,
    ];
    let mut src = String::from("use std.io\n\nfn dirty() -> i64 {\n    var junk: [512]u8 = [0xFF; 512]\n    return junk[511] as i64\n}\n\n");
    for n in sizes {
        src.push_str(&format!(
            r#"type U{n} = union {{ small: u8, all: [{n}]u8 }}
type G{n} = {{ head: u64, body: [{n}]u8, tail: u64 }}
type W{n} = {{ head: u64, u: U{n}, tail: u64 }}

fn copy{n}() -> i64 {{
    var from: [{n}]u8 = [0; {n}]
    loop i in 0..{n} {{ from[i] = ((i * 7 + 3) & 255) as u8 }}
    var g = G{n} {{ head: 0x1111111111111111, body: [0xEE; {n}], tail: 0x2222222222222222 }}
    g.body = from
    loop i in 0..{n} {{ if g.body[i] != from[i] {{ return 1 }} }}
    if g.head != 0x1111111111111111 {{ return 2 }}
    if g.tail != 0x2222222222222222 {{ return 3 }}
    return 0
}}

fn zero{n}() -> i64 {{
    var w = W{n} {{ head: 0x3333333333333333, u: U{n} {{ small: 1 }}, tail: 0x4444444444444444 }}
    loop i in 0..{n} {{ w.u.all[i] = 0xDD }}
    w.u = U{n} {{ small: 9 }}
    if w.u.all[0] != 9 {{ return 1 }}
    loop i in 1..{n} {{ if w.u.all[i] != 0 {{ return 2 }} }}
    if w.head != 0x3333333333333333 {{ return 3 }}
    if w.tail != 0x4444444444444444 {{ return 4 }}
    return 0
}}

"#
        ));
    }
    src.push_str("up fn main() -> i64 {\n    var bad: i64 = 0\n    if dirty() != 255 { return 99 }\n");
    for n in sizes {
        src.push_str(&format!(
            "    if copy{n}() != 0 {{ io.print(\"copy{n} \") bad += 1 }}\n    if zero{n}() != 0 {{ io.print(\"zero{n} \") bad += 1 }}\n"
        ));
    }
    src.push_str("    io.println_i64(bad)\n    return bad\n}\n");
    let (code, stdout) = compile_and_run_snippet("block_copy_sizes", &src);
    assert_eq!(stdout, "0\n");
    assert_eq!(code, 0);

    // A 24-byte struct copy is one move of 16 bytes and one of 8, from where the one is to
    // where the other is, with no address worked out first. Both structs' addresses are kept in a global, so they stay whole in
    // memory instead of being split into their fields, and the copy is made.
    let dir = write_project(
        "block_copy_shape",
        &[(
            "main.str",
            "type T = { a: i64, b: i64, c: i64 }\nvar seed: i64 = 4\nvar keep: i64 = 0\nfn pass(t: T) -> i64 { return t.a + t.b + t.c }\nup fn main() -> i64 {\n    var t = T { a: seed, b: seed + 1, c: seed + 2 }\n    keep = (&t) as i64\n    var u = t\n    keep = (&u) as i64\n    u.b = 30\n    return pass(u) + pass(t)\n}\n",
        )],
    );
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    let main = function_disassembly(&text, "main");
    let copy = main.split_once("vmovups xmm5, [rbp - ").unwrap_or_else(|| panic!("no 16-byte load in:\n{main}")).1;
    let copy: Vec<&str> = copy.lines().skip(1).take(3).map(|l| l[39..].trim()).collect();
    assert!(copy[0].starts_with("vmovups [rbp - ") && copy[0].ends_with("], xmm5"), "{copy:?} in:\n{main}");
    assert!(copy[1].starts_with("mov rax, [rbp - ") && copy[2].starts_with("mov [rbp - "), "{copy:?} in:\n{main}");
    assert!(!text.contains(" db 0x"), "undecoded instruction in:\n{text}");
}

#[test]
fn test_narrow_locals_live_in_registers_and_keep_their_width() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // bool, u8, u16, u32, i8, i16 and i32 locals are promoted to registers. Each keeps the
    // value a load of that width would read back, so wrapping and sign are unchanged.
    let (code, stdout) = compile_and_run_snippet(
        "narrow_locals",
        r#"
use std.io

fn id(x: i64) -> i64 { return x }
fn p(n: i64) { io.print_i64(n) io.print(" ") }
fn bump(q: *u8) { q.* += 100 }

up fn main() -> i64 {
    var b: u8 = id(250) as u8
    b +%= 10
    p(b as i64)
    var sb: i8 = id(127) as i8
    sb +%= 1
    p(sb as i64)
    var w: u16 = id(65535) as u16
    w +%= 2
    p(w as i64)
    var i: i32 = id(2147483647) as i32
    i +%= 1
    p(i as i64)
    var u: u32 = id(-1) as u32
    p(u as i64)
    u +%= 1
    p(u as i64)
    // A value carried round a loop.
    var c: u8 = 0
    loop k in 0..300 { c +%= 1 }
    p(c as i64)
    var flips: i32 = 0
    var on = false
    loop k in 0..7 {
        on = !on
        if on { flips += 1 }
    }
    p(flips as i64)
    if on { p(1) } else { p(0) }
    // Signed narrow values compare as signed.
    let s: i8 = id(200) as i8
    if s < 0 { p(1) } else { p(0) }
    let t: i16 = id(40000) as i16
    p(t as i64)
    io.println("")
    // A narrow local whose address is taken stays in memory: writes through the
    // pointer and through the name see each other.
    var n: u8 = 5
    bump(&n)
    n +%= 200
    p(n as i64)
    var word: u32 = 0x11223344
    let bytes = &word as ^u8
    bytes[0] = 0xFF
    p(word as i64)
    word += 1
    p(bytes[0] as i64)
    p(bytes[1] as i64)
    io.println("")
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "4 -128 1 -2147483648 4294967295 0 44 4 1 1 -25536 \n49 287454207 0 52 \n"
    );

    // The promoted locals leave no stack traffic behind.
    let dir = write_project(
        "narrow_locals_ir",
        &[(
            "main.str",
            "var limit: i64 = 9\nfn count(n: i64) -> i64 {\n    var hits: i32 = 0\n    var odd = false\n    var small: u8 = 0\n    var i: i64 = 0\n    loop i < n {\n        if odd { hits += 1 }\n        odd = !odd\n        small += 3\n        i += 1\n    }\n    return (hits as i64) * 1000 + (small as i64)\n}\nup fn main() -> i64 { return count(limit) }\n",
        )],
    );
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let exe_path = dir.join("narrow_locals_ir.exe");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe_path).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    // Nine rounds: four hits, and 27 in the u8.
    assert_eq!(run.status.code(), Some(4027));
    let dump = out.ir.dump();
    let start = dump.find("fn m0_count").expect("count in IR");
    let body = &dump[start..start + dump[start..].find("\n}").unwrap()];
    assert!(!body.contains("SlotAddr"), "a narrow local is still in memory:\n{body}");
    assert!(!body.contains("Load") && !body.contains("Store"), "stack traffic remains:\n{body}");
}

#[test]
fn test_slot_addresses_and_constants_are_produced_at_their_use() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // A stack-slot address and a constant without a register have no stack home: a load
    // or store of a slot uses `[rbp + disp]`, and a constant is loaded where it is used.
    // The expected values are computed here in Rust with the same arithmetic.
    fn spread(n: i64) -> i64 {
        let mut acc = n;
        acc = acc.wrapping_mul(3).wrapping_add(1000003);
        acc ^= 0x5DEECE66D;
        acc = acc.wrapping_add(4000000000);
        acc = acc.wrapping_sub(9000000000000);
        if acc > 2147483647 {
            acc -= 7;
        }
        if acc > 2147483648 {
            acc -= 11;
        }
        if acc < -2147483648 {
            acc += 13;
        }
        if acc < -2147483649 {
            acc += 17;
        }
        if acc == 0 {
            acc = 5;
        }
        acc
    }
    fn fields(n: i64) -> i64 {
        let a = (n as i8).wrapping_add(1);
        let b = (n as u8).wrapping_add(200);
        let c = (n as i16).wrapping_sub(3);
        let d = (n as u16).wrapping_add(60000);
        let e = (n as i32).wrapping_mul(3);
        let f = (n as u32).wrapping_add(4000000000);
        let g = n ^ 0xFF;
        let h = (n as f32) * 0.5;
        let k = (n as f64) + 0.25;
        (a as i64)
            .wrapping_add((b as i64) * 3)
            .wrapping_add((c as i64) * 5)
            .wrapping_add((d as i64) * 7)
            .wrapping_add((e as i64) * 11)
            .wrapping_add((f as i64) * 13)
            .wrapping_add(g.wrapping_mul(17))
            .wrapping_add(((h * 4.0) as i64) * 19)
            .wrapping_add(((k * 4.0) as i64) * 23)
    }
    fn pick(a: i64, b: i64) -> i64 {
        let r: i64 = if a < b { 0 } else { 4294967296 };
        let s = if a == 0 { r } else { r + 1 };
        s * 2 + if b > 0 { 0 } else { 1 }
    }
    #[allow(clippy::too_many_arguments)]
    fn crowded(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64, g: i64, h: i64) -> i64 {
        let mut t = 0;
        if a > 100 {
            t += 1;
        }
        if b < -5 {
            t += 2;
        }
        if c == 77 {
            t += 4;
        }
        if d >= 2147483647 {
            t += 8;
        }
        if e != 0 {
            t += 16;
        }
        if f > 4294967296 {
            t += 32;
        }
        t + a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8
    }
    let inputs: [i64; 14] =
        [-100000, -129, -1, 0, 1, 127, 128, 255, 256, 32767, 32768, 65535, 70000, 1000000];
    let mut expected = String::new();
    for &n in &inputs {
        expected.push_str(&format!(
            "{} {} {} {}\n",
            spread(n),
            fields(n),
            pick(n, 300 - n),
            crowded(n, -n, 77 + n % 2, n * 40000, n & 1, n * 5000000, n + 1, n - 1)
        ));
    }

    let list: Vec<String> = inputs.iter().map(|n| n.to_string()).collect();
    let src = format!(
        r#"
use std.io

type M = {{ a: i8, b: u8, c: i16, d: u16, e: i32, f: u32, g: i64, h: f32, k: f64 }}

var inputs: [14]i64 = [{}]
var depth: i64 = 1
var sink: i64 = 0

// Recursive and not a tail call, so it is never inlined: the struct it is handed has to
// be in memory before the call and is read back from memory after it.
fn observe(m: *M, levels: i64) -> i64 {{
    if levels <= 0 {{ return m.g }}
    return observe(m, levels - 1) + 1
}}

fn spread(n: i64) -> i64 {{
    var acc: i64 = n
    acc = acc * 3 + 1000003
    acc = acc ^ 0x5DEECE66D
    acc = acc + 4000000000
    acc = acc - 9000000000000
    if acc > 2147483647 {{ acc -= 7 }}
    if acc > 2147483648 {{ acc -= 11 }}
    if acc < -2147483648 {{ acc += 13 }}
    if acc < -2147483649 {{ acc += 17 }}
    if acc == 0 {{ acc = 5 }}
    return acc
}}

fn fields(n: i64) -> i64 {{
    var m = M {{ a: n as i8, b: n as u8, c: n as i16, d: n as u16, e: n as i32, f: n as u32, g: n, h: n as f32, k: n as f64 }}
    m.a +%= 1
    m.b +%= 200
    m.c -%= 3
    m.d +%= 60000
    m.e *= 3
    m.f +%= 4000000000
    m.g ^= 0xFF
    m.h = m.h * 0.5
    m.k = m.k + 0.25
    sink += observe(&m, depth)
    return (m.a as i64) + (m.b as i64) * 3 + (m.c as i64) * 5 + (m.d as i64) * 7 + (m.e as i64) * 11 + (m.f as i64) * 13 + m.g * 17 + ((m.h * 4.0) as i64) * 19 + ((m.k * 4.0) as i64) * 23
}}

fn pick(a: i64, b: i64) -> i64 {{
    var r: i64 = 9
    if a < b {{ r = 0 }} else {{ r = 4294967296 }}
    var s: i64 = 0
    if a == 0 {{ s = r }} else {{ s = r + 1 }}
    return s * 2 + (if b > 0 {{ 0 }} else {{ 1 }})
}}

// Eight values stay alive to the end, more than there are registers, so the constants
// being compared against do not get one.
fn crowded(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64, g: i64, h: i64) -> i64 {{
    var t: i64 = 0
    if a > 100 {{ t += 1 }}
    if b < -5 {{ t += 2 }}
    if c == 77 {{ t += 4 }}
    if d >= 2147483647 {{ t += 8 }}
    if e != 0 {{ t += 16 }}
    if f > 4294967296 {{ t += 32 }}
    return t + a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8
}}

up fn main() -> i64 {{
    loop n in inputs[0..inputs.len] {{
        io.print_i64(spread(n))
        io.print(" ")
        io.print_i64(fields(n))
        io.print(" ")
        io.print_i64(pick(n, 300 - n))
        io.print(" ")
        io.println_i64(crowded(n, 0 - n, 77 + n % 2, n * 40000, n & 1, n * 5000000, n + 1, n - 1))
    }}
    return 0
}}
"#,
        list.join(", ")
    );
    let dir = write_project("remat", &[("main.str", &src)]);
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let exe_path = dir.join("remat.exe");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe_path).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), expected);

    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    let has_line = |parts: &[&str]| text.lines().any(|l| parts.iter().all(|p| l.contains(p)));
    // Struct fields are loaded straight from the slot, at every width and signedness.
    for parts in [
        ["movsx ", "byte ptr [rbp - "],
        ["movzx ", "byte ptr [rbp - "],
        ["movsx ", "word ptr [rbp - "],
        ["movzx ", "word ptr [rbp - "],
        ["movsxd ", "dword ptr [rbp - "],
        ["vmovss xmm", ", [rbp - "],
        ["vmovsd xmm", ", [rbp - "],
    ] {
        assert!(has_line(&parts), "no instruction like {parts:?} in the disassembly");
    }
    // ... and stored straight to it.
    assert!(has_line(&["mov byte ptr [rbp - "]), "no direct byte store to a slot");
    assert!(has_line(&["vmovss [rbp - "]), "no direct f32 store to a slot");
    // A constant that fits in 32 bits is compared directly; a larger one is not.
    let cmp_with = |imm: &str| {
        text.lines().any(|l| l.contains("cmp r") && l.trim_end().ends_with(&format!(", {imm}")))
    };
    assert!(cmp_with("100") && cmp_with("-5") && cmp_with("77"), "no compare against an immediate");
    assert!(cmp_with("2147483647"), "the largest 32-bit constant is not compared directly");
    assert!(!cmp_with("4294967296"), "a constant too large for 32 bits was used as an immediate");
    assert!(!text.contains(" db 0x"), "undecoded instruction");
}

#[test]
fn test_match_expression_result_is_written_on_every_path() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A match expression that covers every case without `_` still has a path in the
    // generated code for "no arm matched". That path used to read a result that was never
    // written, which the register assignment check now refuses to compile.
    let (code, stdout) = compile_and_run_snippet(
        "match_result_every_path",
        r#"
use std.io

type Shade = | Dark | Mid | Light
type Reading = | Missing | Whole(i64) | Part(f64)

var depth: i64 = 1

// Not a tail call, so these stay real functions and are not folded into `main`.
fn rank(s: Shade, levels: i64) -> i64 {
    if levels > 0 { return rank(s, levels - 1) + 0 }
    return match s {
        Shade.Dark => 1
        Shade.Mid => 2
        Shade.Light => 3
    }
}

fn scale(s: Shade, levels: i64) -> f64 {
    if levels > 0 { return scale(s, levels - 1) + 0.0 }
    return match s {
        Shade.Dark => 0.25
        Shade.Mid => 0.5
        Shade.Light => 1.0
    }
}

fn amount(r: Reading, levels: i64) -> i64 {
    if levels > 0 { return amount(r, levels - 1) + 0 }
    return match r {
        Reading.Missing => -1
        Reading.Whole(n) => n
        Reading.Part(x) => (x * 10.0) as i64
    }
}

fn yes_no(b: bool, levels: i64) -> i64 {
    if levels > 0 { return yes_no(b, levels - 1) + 0 }
    return match b {
        true => 7
        false => 9
    }
}

up fn main() -> i64 {
    io.println_i64(rank(Shade.Dark, depth) * 100 + rank(Shade.Mid, depth) * 10 + rank(Shade.Light, depth))
    io.println_i64(((scale(Shade.Dark, depth) + scale(Shade.Mid, depth) + scale(Shade.Light, depth)) * 100.0) as i64)
    io.println_i64(amount(Reading.Missing, depth) + amount(Reading.Whole(40), depth) + amount(Reading.Part(2.5), depth))
    io.println_i64(yes_no(true, depth) * 10 + yes_no(false, depth))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "123\n175\n64\n79\n");
}

/// The lines of a disassembly that are of these functions of a program's own.
fn own_code<'a>(text: &'a str, functions: &[&str]) -> Vec<&'a str> {
    let mut within = false;
    let lines = text.lines().filter(|l| {
        if l.starts_with("0x") {
            within = functions.iter().any(|f| l.ends_with(&format!("_{f}>:")) || l.ends_with(&format!("<{f}>:")));
        }
        within && l.starts_with(' ')
    });
    lines.collect()
}

#[test]
fn test_integer_results_are_computed_in_place() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // Integer results are produced in their own register, which may also be holding one of
    // the operands. Each update below overwrites a variable that is an operand of the same
    // operation, on the left and on the right. Expected values are computed here in Rust.
    fn mix(a: i64, b: i64) -> i64 {
        let (mut x, mut y) = (a, b);
        x = y.wrapping_sub(x);
        y = x.wrapping_sub(y);
        x = y.wrapping_add(x);
        y = y.wrapping_mul(x);
        x ^= y;
        y &= x;
        x |= y;
        x = y.wrapping_shl((x & 7) as u32);
        y = x.wrapping_shr((y & 5) as u32);
        x = x.wrapping_sub(1000);
        y = y.wrapping_add(70000);
        x = x.wrapping_div(y | 1).wrapping_add(y.wrapping_rem(x | 1));
        x.wrapping_mul(31).wrapping_add(y)
    }
    fn narrow(n: i64) -> i64 {
        let (mut a, mut b, mut c, mut d, mut e, mut f) = (n as u8, n as i8, n as u16, n as i16, n as u32, n as i32);
        a = a.wrapping_mul(3).wrapping_add(200);
        b = b.wrapping_sub(100);
        c = c.wrapping_mul(257);
        d = d.wrapping_sub(30000);
        e = e.wrapping_mul(65537);
        f = f.wrapping_sub(2000000000);
        a = (b as u8).wrapping_sub(a);
        c = (d as u16).wrapping_sub(c);
        e = (f as u32).wrapping_sub(e);
        (a as i64) + (b as i64) * 3 + (c as i64) * 5 + (d as i64) * 7 + (e as i64) * 11 + (f as i64) * 13
    }
    fn compare(a: i64, b: i64) -> i64 {
        let lt = a < b;
        let mut t = 0;
        t += if lt { 1 } else { 0 };
        t += if a <= 5 { 2 } else { 0 };
        t += if a == b { 4 } else { 0 };
        t += if b != -7 { 8 } else { 0 };
        t += if a > 2147483647 { 16 } else { 0 };
        t += if b >= -2147483648 { 32 } else { 0 };
        t += if (a as u64) < (b as u64) { 64 } else { 0 };
        t += if (a as u64) >= 10 { 128 } else { 0 };
        t += if !lt { 256 } else { 0 };
        t
    }
    let inputs: [i64; 14] =
        [-100000, -8, -7, -1, 0, 1, 5, 6, 7, 255, 65536, 2147483647, 2147483648, 9000000000];
    let mut expected = String::new();
    for (i, &a) in inputs.iter().enumerate() {
        let b = inputs[(i * 5 + 3) % 14];
        expected.push_str(&format!("{} {} {}\n", mix(a, b), narrow(a), compare(a, b)));
    }

    let list: Vec<String> = inputs.iter().map(|n| n.to_string()).collect();
    let src = format!(
        r#"
use std.io

var inputs: [14]i64 = [{}]
var depth: i64 = 1

// The call to itself is not in tail position, so each of these stays a real function.
fn mix(a: i64, b: i64, levels: i64) -> i64 {{
    if levels > 0 {{ return mix(a, b, levels - 1) + 0 }}
    var x: i64 = a
    var y: i64 = b
    x = y - x
    y = x - y
    x = y + x
    y = y *% x
    x = y ^ x
    y = x & y
    x = y | x
    x = y << (x & 7)
    y = x >> (y & 5)
    x = x - 1000
    y = y + 70000
    x = (x / (y | 1)) + (y % (x | 1))
    return x * 31 + y
}}

fn narrow(n: i64, levels: i64) -> i64 {{
    if levels > 0 {{ return narrow(n, levels - 1) + 0 }}
    var a: u8 = n as u8
    var b: i8 = n as i8
    var c: u16 = n as u16
    var d: i16 = n as i16
    var e: u32 = n as u32
    var f: i32 = n as i32
    a = a *% 3 +% 200
    b = b - 100
    c = c *% 257
    d = d - 30000
    e = e *% 65537
    f = f -% 2000000000
    a = (b as u8) -% a
    c = (d as u16) -% c
    e = (f as u32) -% e
    return (a as i64) + (b as i64) * 3 + (c as i64) * 5 + (d as i64) * 7 + (e as i64) * 11 + (f as i64) * 13
}}

fn compare(a: i64, b: i64, levels: i64) -> i64 {{
    if levels > 0 {{ return compare(a, b, levels - 1) + 0 }}
    let lt = a < b
    let le = a <= 5
    let eq = a == b
    let ne = b != -7
    let gt = a > 2147483647
    let ge = b >= -2147483648
    let ua = a as u64
    let ub = b as u64
    let ult = ua < ub
    let uge = ua >= 10
    var t: i64 = 0
    if lt {{ t += 1 }}
    if le {{ t += 2 }}
    if eq {{ t += 4 }}
    if ne {{ t += 8 }}
    if gt {{ t += 16 }}
    if ge {{ t += 32 }}
    if ult {{ t += 64 }}
    if uge {{ t += 128 }}
    if !lt {{ t += 256 }}
    return t
}}

up fn main() -> i64 {{
    loop i, a in inputs[0..inputs.len] {{
        let b = inputs[(i * 5 + 3) % 14]
        io.print_i64(mix(a, b, depth))
        io.print(" ")
        io.print_i64(narrow(a, depth))
        io.print(" ")
        io.println_i64(compare(a, b, depth))
    }}
    return 0
}}
"#,
        list.join(", ")
    );
    let dir = write_project("in_place", &[("main.str", &src)]);
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let exe_path = dir.join("in_place.exe");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe_path).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), expected);

    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    // The program's own functions, and not what it imports.
    let own = own_code(&text, &["mix", "narrow", "compare"]);
    let has = |op: &str| own.iter().any(|l| l.contains(&format!(" {op} r")) && !l.contains(&format!("{op} rax")) && !l.contains(&format!("{op} rsp")));
    // A shift by an amount in a register is `shlx` or `sarx`, which take it from any; `x = y - x` is
    // done where `x` is, as its opposite with `y` added.
    for op in ["add", "neg", "imul", "xor", "and", "or", "shlx", "sarx"] {
        assert!(has(op), "no `{op}` works directly in a value's own register");
    }
    for op in ["movzx", "movsx", "movsxd"] {
        assert!(has(op), "no `{op}` writes directly to a value's own register");
    }
    assert!(!text.contains(" db 0x"), "undecoded instruction");
}

#[test]
fn test_arguments_and_parameters_move_in_a_safe_order() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // Values may be kept in the argument registers. A call whose arguments are sitting in
    // each other's registers, and a function whose parameters are, must move them in an
    // order that loses none: reversed, rotated, swapped in pairs, passed twice, with a
    // fifth and sixth argument, mixed with floats, through a function pointer, and as tail
    // calls. Every helper guards a call to itself so that none is folded into its caller.
    let src = r#"
use std.io

var sink: i64 = 0

fn g(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return g(d, c, b, a) + 1 }
    sink += 1
    return a + b * 10 + c * 100 + d * 1000
}

fn g6(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64 {
    if sink < 0 { return g6(f, e, d, c, b, a) + 1 }
    sink += 1
    return a + b * 10 + c * 100 + d * 1000 + e * 10000 + f * 100000
}

fn gf(a: f64, b: i64, c: f64, d: i64) -> i64 {
    if sink < 0 { return gf(c, d, a, b) + 1 }
    sink += 1
    return (a as i64) + b * 10 + (c as i64) * 100 + d * 1000
}

// Each of these returns the call directly, so it becomes a tail call.
fn rev(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return rev(a, b, c, d) + 0 * sink }
    return g(d, c, b, a)
}
fn rot(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return rot(a, b, c, d) + 0 * sink }
    return g(b, c, d, a)
}
fn swap2(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return swap2(a, b, c, d) + 0 * sink }
    return g(b, a, d, c)
}
fn dup(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return dup(a, b, c, d) + 0 * sink }
    return g(d, d, a, a)
}
fn same(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return same(a, b, c, d) + 0 * sink }
    return g(a, b, c, d)
}

// These use the result afterwards, so they are ordinary calls.
fn rev_n(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return rev_n(a, b, c, d) + 0 * sink }
    return g(d, c, b, a) + 1
}
fn rot_n(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return rot_n(a, b, c, d) + 0 * sink }
    return g(c, d, a, b) + 1
}
fn two(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return two(a, b, c, d) + 0 * sink }
    return g(b, a, d, c) + g(d, c, b, a)
}
fn six(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return six(a, b, c, d) + 0 * sink }
    return g6(d, c, b, a, b, c) + 1
}
fn six_t(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64 {
    if sink < 0 { return six_t(a, b, c, d, e, f) + 0 * sink }
    return g6(f, e, d, c, b, a)
}
fn mixf(a: i64, b: f64, c: i64, d: f64) -> i64 {
    if sink < 0 { return mixf(a, b, c, d) + 0 * sink }
    return gf(d, c, b, a) + 1
}
fn shift(a: i64, b: i64, c: i64, d: i64) -> i64 {
    if sink < 0 { return shift(a, b, c, d) + 0 * sink }
    return g(b << a, d / c, a % c, c >> a) + 1
}
fn via(p: fn(i64, i64, i64, i64) -> i64, a: i64, b: i64, c: i64) -> i64 {
    if sink < 0 { return via(p, a, b, c) + 0 * sink }
    return p(c, b, a, 7) + 1
}
fn via_t(p: fn(i64, i64, i64, i64) -> i64, a: i64, b: i64, c: i64) -> i64 {
    if sink < 0 { return via_t(p, a, b, c) + 0 * sink }
    return p(c, b, a, 7)
}

up fn main() -> i64 {
    io.println_i64(rev(1, 2, 3, 4))
    io.println_i64(rot(1, 2, 3, 4))
    io.println_i64(swap2(1, 2, 3, 4))
    io.println_i64(dup(1, 2, 3, 4))
    io.println_i64(same(1, 2, 3, 4))
    io.println_i64(rev_n(1, 2, 3, 4))
    io.println_i64(rot_n(1, 2, 3, 4))
    io.println_i64(two(1, 2, 3, 4))
    io.println_i64(six(1, 2, 3, 4))
    io.println_i64(six_t(1, 2, 3, 4, 5, 6))
    io.println_i64(mixf(1, 2.0, 3, 4.0))
    io.println_i64(shift(1, 2, 3, 9))
    io.println_i64(via(g, 1, 2, 3))
    io.println_i64(via_t(g, 1, 2, 3))
    io.println_i64(sink)
    return 0
}
"#;
    let dir = write_project("arg_order", &[("main.str", src)]);
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let exe_path = dir.join("arg_order.exe");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe_path).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(0));
    // g(a, b, c, d) = a + 10b + 100c + 1000d, so each result spells out the order received.
    let expected = "1234
1432
3412
1144
4321
1235
2144
4646
321235
123456
1235
1135
7124
7123
15
";
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), expected);

    // A function that passes its four parameters straight on needs no moves at all:
    // they arrive in the registers the next call wants them in.
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    let start = text.find("_same>:").expect("function `same` in the disassembly");
    let body = &text[start + "_same>:".len()..];
    let body = &body[..body.find(">:").unwrap_or(body.len())];
    // The function ends with the guarded call to itself, a jump over the rest, and then
    // the forwarding call, which is the final jump. Look at what lies between the two jumps.
    let lines: Vec<&str> = body.lines().collect();
    let last = lines.iter().rposition(|l| l.contains(" jmp ")).expect("a tail jump");
    let before = lines[..last].iter().rposition(|l| l.contains(" jmp ")).expect("the guard's jump");
    for line in &lines[before + 1..last] {
        let moves_a_value = line.contains(" mov r") && !line.contains("rbp") && !line.contains("rsp");
        assert!(!moves_a_value, "unexpected move when forwarding parameters: {line}");
    }
}

#[test]
fn test_float_and_integer_conversions_saturate_and_respect_unsigned() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A float converted to an integer type is truncated toward zero. A value the type
    // cannot hold becomes the type's nearest limit, and NaN becomes zero. `u64` converts
    // to and from floats as an unsigned number. Rust's `as` follows the same rule, so the
    // expected output is computed here with it.
    let floats: [f64; 36] = [
        0.0, // replaced at run time by NaN
        0.0, // replaced at run time by negative infinity
        0.0, // replaced at run time by infinity
        -1e30,
        1e30,
        -9.3e18,
        9.3e18,
        9223372036854775807.0,
        1.8e19,
        18446744073709551616.0,
        2e19,
        -0.5,
        0.5,
        -1.0,
        3.9,
        127.0,
        127.9,
        128.0,
        -128.0,
        -128.9,
        -129.0,
        255.9,
        256.0,
        32767.5,
        32768.0,
        -32769.0,
        65535.9,
        65536.0,
        2147483647.0,
        2147483648.0,
        -2147483649.0,
        4294967295.0,
        4294967296.0,
        -9223372036854775808.0,
        9007199254740993.0,
        -0.0,
    ];
    let unsigned: [u64; 12] = [
        0,
        1,
        9223372036854775807,
        9223372036854775808,
        9223372036854775809,
        9223372036854776832,
        18446744073709551615,
        18446744073709550591,
        18446744073709549568,
        9007199254740993,
        13835058055282163712,
        4294967296,
    ];
    fn row(x: f64) -> String {
        let s = x as f32;
        let cells: [i64; 16] = [
            x as i8 as i64,
            x as u8 as i64,
            x as i16 as i64,
            x as u16 as i64,
            x as i32 as i64,
            x as u32 as i64,
            x as i64,
            x as u64 as i64,
            s as i8 as i64,
            s as u8 as i64,
            s as i16 as i64,
            s as u16 as i64,
            s as i32 as i64,
            s as u32 as i64,
            s as i64,
            s as u64 as i64,
        ];
        cells.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" ")
    }
    let mut expected = String::new();
    for (i, &x) in floats.iter().enumerate() {
        let x = match i {
            0 => f64::NAN,
            1 => f64::NEG_INFINITY,
            2 => f64::INFINITY,
            _ => x,
        };
        expected.push_str(&row(x));
        expected.push('\n');
    }
    for &u in &unsigned {
        expected.push_str(&format!("{} {}\n", (u as f64) as u64 as i64, (u as f32) as u64 as i64));
    }
    // The same conversions on values the compiler can see, which it works out itself.
    expected.push_str(&format!(
        "{} {} {} {} {} {} {} {}\n",
        300.0f64 as u8 as i64,
        -300.0f64 as i8 as i64,
        -1.0f64 as u64 as i64,
        1e30f64 as i64,
        -1e30f64 as i32 as i64,
        1.8e19f64 as u64 as i64,
        (18446744073709551615u64 as f64) as u64 as i64,
        (9223372036854775809u64 as f32) as u64 as i64,
    ));

    let float_list: Vec<String> = floats.iter().map(|x| format!("{x:?}")).collect();
    let unsigned_list: Vec<String> = unsigned.iter().map(|u| u.to_string()).collect();
    let src = format!(
        r#"
use std.io

var xs: [36]f64 = [{}]
var us: [12]u64 = [{}]
var zero: f64 = 0.0

fn cell(v: i64) {{
    io.print_i64(v)
    io.print(" ")
}}

up fn main() -> i64 {{
    xs[0] = zero / zero
    xs[1] = (0.0 - 1.0) / zero
    xs[2] = 1.0 / zero
    loop x in xs[0..xs.len] {{
        let s = x as f32
        cell((x as i8) as i64)
        cell((x as u8) as i64)
        cell((x as i16) as i64)
        cell((x as u16) as i64)
        cell((x as i32) as i64)
        cell((x as u32) as i64)
        cell(x as i64)
        cell((x as u64) as i64)
        cell((s as i8) as i64)
        cell((s as u8) as i64)
        cell((s as i16) as i64)
        cell((s as u16) as i64)
        cell((s as i32) as i64)
        cell((s as u32) as i64)
        cell(s as i64)
        io.println_i64((s as u64) as i64)
    }}
    loop u in us[0..us.len] {{
        cell(((u as f64) as u64) as i64)
        io.println_i64(((u as f32) as u64) as i64)
    }}
    let big: u64 = 18446744073709551615
    let odd: u64 = 9223372036854775809
    cell((300.0 as u8) as i64)
    cell(((0.0 - 300.0) as i8) as i64)
    cell(((0.0 - 1.0) as u64) as i64)
    cell(1e30 as i64)
    cell(((0.0 - 1e30) as i32) as i64)
    cell((1.8e19 as u64) as i64)
    cell(((big as f64) as u64) as i64)
    io.println_i64(((odd as f32) as u64) as i64)
    return 0
}}
"#,
        float_list.join(", "),
        unsigned_list.join(", ")
    );
    let (code, stdout) = compile_and_run_snippet("float_int_conversions", &src);
    assert_eq!(code, 0);
    let actual: Vec<&str> = stdout.lines().map(|l| l.trim_end()).collect();
    let wanted: Vec<&str> = expected.lines().collect();
    assert_eq!(actual.len(), wanted.len(), "line count\n{stdout}");
    for (i, (a, w)) in actual.iter().zip(&wanted).enumerate() {
        assert_eq!(a, w, "row {i}");
    }
}

#[test]
fn test_functions_with_large_frames_grow_the_stack_safely() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A function whose locals take a page or more has to touch its stack pages in order
    // before using them. Without that, the first write to the far end of a large local
    // lands beyond the stack and the program dies with an access violation.
    let (code, stdout) = compile_and_run_snippet(
        "large_frames",
        r#"
use std.io

// One frame much larger than the 64 KB of stack that exists when the program starts.
fn wide(n: i64) -> i64 {
    var buf: [200000]u8 = [0; 200000]
    buf[0] = n as u8
    buf[100000] = (n + 1) as u8
    buf[199999] = (n + 3) as u8
    return (buf[0] as i64) + (buf[100000] as i64) + (buf[199999] as i64)
}

// Many frames a little larger than a page: about 600 KB of stack in all. The array is
// cleared from its low end, which is the far end of each new frame.
fn deep(n: i64) -> i64 {
    var pad: [6000]u8 = [0; 6000]
    pad[0] = n as u8
    pad[5999] = 1
    if n == 0 { return 0 }
    return deep(n - 1) + (pad[0] as i64) + (pad[5999] as i64)
}

// The page touching happens on entry, before the parameters are put away, so it must
// not disturb any of them: four in registers, two on the stack, and a float.
fn mixed(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64, x: f64, levels: i64) -> i64 {
    if levels > 0 { return mixed(a, b, c, d, e, f, x, levels - 1) + 0 }
    var buf: [10000]u8 = [0; 10000]
    buf[9999] = 9
    return a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + (x as i64) * 7 + (buf[9999] as i64)
}

up fn main() -> i64 {
    io.println_i64(wide(1))
    io.println_i64(deep(100))
    io.println_i64(mixed(1, 2, 3, 4, 5, 6, 7.0, 3))
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{stdout}");
    // wide(1) = 1 + 2 + 4. deep(100) = (1 + 2 + ... + 100) + 100. mixed = 1+4+9+16+25+36+49+9.
    assert_eq!(stdout, "7\n5150\n149\n");
}

#[test]
fn test_decimal_literals_above_the_signed_range() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A decimal literal from 2^63 up to 2^64 - 1 is a `u64` and can be written as one, in a
    // local, a module-level table, and an expression. `-9223372036854775808` is the lowest
    // `i64`. Expected values are computed here.
    let top = u64::MAX;
    let mid = 1u64 << 63;
    let table = [mid, mid + 1, top];
    let expected = format!(
        "{}\n{}\n{}\n{}\n{}\nabove\n{}\n{}\n{}\n",
        (top / 3) as i64,
        (mid / 2) as i64,
        ((table[0] / 2) + (table[1] / 4)) as i64,
        (table[2] % 1000) as i64,
        ((1 + mid) % 10) as i64,
        i64::MIN + i64::MAX,
        i64::MIN / 2,
        (top as f64) as u64 as i64,
    );
    let (code, stdout) = compile_and_run_snippet(
        "big_decimal_literals",
        r#"
use std.io

var table: [3]u64 = [9223372036854775808, 9223372036854775809, 18446744073709551615]
var lowest: i64 = -9223372036854775808

fn half(x: u64, levels: i64) -> u64 {
    if levels > 0 { return half(x, levels - 1) + 0 }
    return x / 2
}

up fn main() -> i64 {
    let top: u64 = 18446744073709551615
    let mid: u64 = 9223372036854775808
    io.println_i64((top / 3) as i64)
    io.println_i64(half(mid, 1) as i64)
    io.println_i64(((table[0] / 2) + (table[1] / 4)) as i64)
    io.println_i64((table[2] % 1000) as i64)
    var x: u64 = 1
    x = x + 9223372036854775808
    io.println_i64((x % 10) as i64)
    if x > 9223372036854775808 { io.println("above") } else { io.println("not above") }
    io.println_i64(lowest + 9223372036854775807)
    let m: i64 = -9223372036854775808
    io.println_i64(m / 2)
    io.println_i64(((top as f64) as u64) as i64)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, expected);

    // Anywhere a `u64` is not what is wanted, the literal is refused, and the message
    // names the type it does not fit.
    let no_type = check_snippet_error(
        "big_literal_untyped",
        "up fn main() -> i64 {\n    let x = 9223372036854775808\n    return 0\n}\n",
    );
    assert!(no_type.contains("does not fit in `i64`"), "{no_type}");
    let narrow = check_snippet_error(
        "big_literal_narrow",
        "up fn main() -> i64 {\n    let x: i32 = 9223372036854775808\n    return 0\n}\n",
    );
    assert!(narrow.contains("does not fit in `i32`"), "{narrow}");
    let negated = check_snippet_error(
        "big_literal_negated_narrow",
        "up fn main() -> i64 {\n    let x: i32 = -9223372036854775808\n    return 0\n}\n",
    );
    assert!(negated.contains("does not fit in `i32`"), "{negated}");
    let huge = check_snippet_error(
        "big_literal_huge",
        "up fn main() -> i64 {\n    let x: u64 = 18446744073709551616\n    return 0\n}\n",
    );
    assert!(huge.contains("too large for any integer type"), "{huge}");
}

#[test]
fn test_integer_literals_must_fit_their_type() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A literal at either end of its type's range is accepted, in any base. Reinterpreting
    // bits is still possible, but has to be asked for with `as`.
    let (code, stdout) = compile_and_run_snippet(
        "literal_limits",
        r#"
use std.io

var table: [4]u8 = [0, 127, 128, 255]
var lows: [4]i8 = [-128, -1, 0, 127]

fn pick(v: u8) -> i64 {
    return match v {
        0 => 10
        255 => 20
        1..=127 => 30
        _ => 40
    }
}

up fn main() -> i64 {
    let a: u8 = 255
    let b: i8 = -128
    let c: i8 = 127
    let d: u16 = 65535
    let e: i16 = -32768
    let f: u32 = 4294967295
    let g: i32 = -2147483648
    let h: i32 = 0x7FFFFFFF
    let k: u32 = 0xFFFFFFFF
    let m: i64 = -9223372036854775808
    let n: u64 = 0xFFFFFFFFFFFFFFFF
    let p: u8 = 0b11111111
    io.println_i64((a as i64) + (b as i64) + (c as i64) + (d as i64) + (e as i64))
    io.println_i64((f as i64) + (g as i64) + (h as i64) + (k as i64))
    io.println_i64(m / 2 + (n as i64) + (p as i64))
    // Asking for the bits: the value is written as a wider number and cast.
    let bits32: i32 = 0x80000000 as i32
    let bits8: i8 = 0xFF as i8
    io.println_i64((bits32 as i64) + (bits8 as i64))
    // A literal takes its type from the other side of an operator.
    var x: u8 = 250
    x = x + 5
    io.println_i64(x as i64)
    io.println_i64(pick(table[0]) + pick(table[3]) + pick(table[2]) + (lows[0] as i64))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    let first = 255i64 - 128 + 127 + 65535 - 32768;
    let second = 4294967295i64 - 2147483648 + 0x7FFFFFFF + 0xFFFFFFFF;
    let third = i64::MIN / 2 + (u64::MAX as i64) + 255;
    let fourth = (0x80000000u32 as i32) as i64 + (0xFFu8 as i8) as i64;
    // pick(0) = 10, pick(255) = 20, pick(128) = 40, and the lowest `i8` is -128.
    assert_eq!(stdout, format!("{first}\n{second}\n{third}\n{fourth}\n255\n{}\n", 10 + 20 + 40 - 128));

    // Each of these used to compile and store a different number from the one written.
    let rejected = [
        ("let x: u8 = 256", "256 does not fit in `u8`, which holds 0 to 255"),
        ("let x: i8 = 128", "128 does not fit in `i8`, which holds -128 to 127"),
        ("let x: i8 = -129", "-129 does not fit in `i8`"),
        ("let x: u16 = 65536", "65536 does not fit in `u16`"),
        ("let x: i32 = 2147483648", "2147483648 does not fit in `i32`"),
        ("let x: u32 = -1", "-1 does not fit in `u32`, which holds 0 to 4294967295"),
        ("let x: u64 = -1", "-1 does not fit in `u64`"),
        ("let x: i32 = 0x80000000", "to keep the same bits, write `2147483648 as i32`"),
        ("let x: i8 = 0xFF", "to keep the same bits, write `255 as i8`"),
        ("let x: u8 = 0x1FF", "511 does not fit in `u8`"),
        ("let x: i64 = 0xFFFFFFFFFFFFFFFF", "18446744073709551615 does not fit in `i64`"),
        ("let x = 0x8000000000000000", "9223372036854775808 does not fit in `i64`"),
        ("let y: u8 = 1\n    let x = y + 256", "256 does not fit in `u8`"),
        ("let y: u8 = 1\n    let x = y == 300", "300 does not fit in `u8`"),
        ("let x = narrow(300)", "300 does not fit in `u8`"),
        ("let y: u8 = 1\n    let x = match y { 300 => 1, _ => 2 }", "pattern 300 can never match a `u8`"),
        ("let y: u8 = 1\n    let x = match y { 0..=256 => 1, _ => 2 }", "pattern 256 can never match a `u8`"),
        ("let y: u32 = 1\n    let x = match y { -1 => 1, _ => 2 }", "pattern -1 can never match a `u32`"),
    ];
    for (i, (line, wanted)) in rejected.iter().enumerate() {
        let src = format!(
            "fn narrow(v: u8) -> u8 {{\n    return v\n}}\n\nup fn main() -> i64 {{\n    {line}\n    return 0\n}}\n"
        );
        let message = check_snippet_error(&format!("literal_rejected_{i}"), &src);
        assert!(message.contains(wanted), "`{line}` gave: {message}");
    }
}

#[test]
fn test_a_number_with_no_type_of_its_own_is_refused_where_it_does_not_fit() {
    // Kept in Rust: each must not build. What does is in `tests/untyped.str`.
    let top = "let N = 300\nlet S: f64 = 0.5\nlet P = 2.5\ntype V = [3]f32\nfn V.first(v: V) -> f32 { return v[0] }\n";
    for (i, (line, wanted)) in [
        ("let x: u8 = N", "`N` is 300, which does not fit in `u8`, which holds 0 to 255"),
        ("let x: f32 = 1.0\n    let y = x * S", "operator '*' type mismatch: f32 vs f64"),
        ("let x: i32 = 1\n    let y = P * x", "operator '*' type mismatch: f64 vs i32"),
        ("let n = 3\n    let x: i32 = 1 + n", "type mismatch"),
        ("let v: V = [1.0, 2.0, 3.0]\n    let x = v.first()", "`V` is only another name for `[3]f32`: for a type of its own, with methods, write `type V = distinct [3]f32`"),
        ("let v: [3]f32 = [1.0, 2.0, 3.0]\n    let x = v as [2]f64", "cannot cast [3]f32 to [2]f64"),
        ("let v: [2]bool = [true, false]\n    let x = v as [2]i32", "cannot cast [2]bool to [2]i32"),
    ]
    .iter()
    .enumerate()
    {
        let message = check_snippet_error(&format!("untyped_rejected_{i}"), &format!("{top}\nup fn main() -> i64 {{\n    {line}\n    return 0\n}}\n"));
        assert!(message.contains(wanted), "`{line}` gave: {message}");
    }
}

#[test]
fn test_arithmetic_on_arrays_is_refused_where_it_means_nothing() {
    // Kept in Rust: each must not build. What does is in `tests/arrays_of_numbers.str`.
    let top = "use std.math\ntype V = distinct [3]f32\nfn mine(x: f64) -> f64 { return x + math.PI }\nlet M: [2][2]f32 = [[1.0, 2.0], [3.0, 4.0]]\n";
    for (i, (line, wanted)) in [
        ("let x = M * M", "operator '*' is for arrays of numbers, and [2][2]f32 is an array of arrays; the product of a matrix and a matrix or a vector is `math.mul(a, b)`"),
        ("let x = M + M", "operator '+' is for arrays of numbers, and [2][2]f32 is an array of arrays"),
        ("let x = [1.0, 2.0] + [1.0, 2.0, 3.0]", "operator '+' type mismatch: [2]f64 vs [3]f64"),
        ("let x = [1, 2] * [1.0, 2.0]", "operator '*' type mismatch: [2]i64 vs [2]f64"),
        ("let n: i32 = 3\n    let x = [1, 2] * n", "operator '*' type mismatch: [2]i64 vs i32"),
        ("let x = [1.0, 2.0] < [3.0, 4.0]", "operator '<' does not compare arrays ([2]f64); compare their elements"),
        ("let x = [1.0, 2.0] % 2.0", "operator '%' requires integer operands, found [2]f64"),
        ("let x = [1.0, 2.0] +% 2.0", "operator '+%' requires integer operands, found [2]f64"),
        ("let x = [true, false] & [true, true]", "operator '&' requires integer operands, found [2]bool"),
        ("let x = [1, 2] / 0", "division by zero: the divisor is always 0"),
        ("let x = [1, 2] << 64", "shift amount 64 is out of range for `i64`"),
        ("let v: V = [1.0, 2.0, 3.0]\n    let a: [3]f32 = [1.0, 2.0, 3.0]\n    let x = v + a", "operator '+' type mismatch: V vs [3]f32"),
        ("let v = [1.0, 2.0]\n    let x = v.z", "`z` is past the end of [2]f64, which has 2 elements"),
        ("let v = [1.0, 2.0]\n    let x = v.xg", "`xg` mixes the letters of a place, `x y z w`, and of a colour, `r g b a`"),
        ("let v = [1.0, 2.0, 3.0, 4.0, 5.0]\n    let x = v.xy", "letters name the elements of an array of two, three or four numbers"),
        ("let x = M.x", "letters name the elements of an array of two, three or four numbers"),
        ("let v = [1.0, 2.0]\n    let x = v.width", "cannot access field 'width' on type [2]f64"),
        ("var v = [1.0, 2.0]\n    v.xx = [1.0, 2.0]", "cannot assign to `xx`: `x` is in it twice"),
        ("let v = [1.0, 2.0]\n    v.yx = [1.0, 2.0]", "cannot assign to part of immutable binding 'v'"),
        ("var v = [1.0, 2.0]\n    v.yx = [1.0, 2.0, 3.0]", "assignment type mismatch: expected [2]f64, found [3]f64"),
        ("let v: [2]f32 = [1.0, 2.0]\n    let w: [2]f64 = [1.0, 2.0]\n    let x = math.min(v, w)", "argument 2 type mismatch: expected f32 or [2]f32, found [2]f64"),
        ("let x = math.min([1.0, 2.0], [1.0, 2.0, 3.0])", "argument 2 type mismatch: expected f64 or [2]f64, found [3]f64"),
        ("let x = math.ldexp([1.0, 2.0], 3)", "argument 1 type mismatch: expected f64, found [2]f64"),
        ("let x = math.frexp([1.0, 2.0])", "argument 1 type mismatch: expected f64, found [2]f64"),
        ("let x = mine([1.0, 2.0])", "argument 1 type mismatch: expected f64, found [2]f64"),
        ("let x = math.sin(M)", "argument 1 type mismatch: expected a number or an array of numbers, found [2][2]f32"),
        ("var v = [1.0, 2.0]\n    v *= [1.0, 2.0, 3.0]", "operator '*' type mismatch: [2]f64 vs [3]f64"),
    ]
    .iter()
    .enumerate()
    {
        let message = check_snippet_error(&format!("arrays_rejected_{i}"), &format!("{top}\nup fn main() -> i64 {{\n    {line}\n    return 0\n}}\n"));
        assert!(message.contains(wanted), "`{line}` gave: {message}");
    }
}

#[test]
fn test_a_pointer_to_one_thing_and_a_row_are_not_mixed_up() {
    // Kept in Rust: each must not build. What does is in `tests/pointers.str`.
    let top = "type V3 = distinct [3]f32\ntype R = { n: i64, v: [3]f32 }\ntype Totals = interface { fn total(self) -> i64 }\nfn R.total(self: *R) -> i64 { return self.n }\nfn row(p: ^f32) -> f32 { return p[0] }\nfn one(p: *f32) -> f32 { return p.* }\nfn rows(p: ^[3]f32) -> f32 { return p[1][0] }\nfn first[T](p: ^T) -> T { return p[0] }";
    let cases = [
        // A `*` does not step: there is nothing in a number or a record to count.
        ("var x: f32 = 1.0\n    let p = &x\n    let y = p[1]", "`p` points to one f32, so there is nothing to count along; a pointer into a row of them is a `^f32`"),
        ("var r = R { n: 1, v: [0.0; 3] }\n    let p = &r\n    let y = p[1].n", "`p` points to one R, so there is nothing to count along"),
        ("var x: f32 = 1.0\n    let p = &x\n    let s = p[0..1]", "`p` points to one f32"),
        ("var x: f32 = 1.0\n    let p = &x\n    let q = ^p[1]", "`p` points to one f32"),
        // One is not given for the other.
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let y = row(&a[0])", "expected ^f32, found *f32; a `*` is to one thing, and a `^` is into a row of them: `^a[i]` is the row that starts at an item"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let y = one(^a[0])", "expected *f32, found ^f32; a `^` is into a row, and a `*` is to one thing: `&p[i]` is one item of it"),
        // One array where a row of them is wanted would be read past its end.
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let y = rows(&a)", "expected ^[3]f32, found *[3]f32; a `*` is to one thing"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let y = first(&a[0])", "expected ^f32, found *f32"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p: ?*f32 = a[0..].ptr", "expected ?*f32, found ^f32"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let y = ^a[0] == &a[0]", "type mismatch"),
        // A row is made of what is in one.
        ("var x: f32 = 1.0\n    let p = ^x", "`x` is not an item of a row, which `^` needs, as in `^a[i]`; `&x` is a pointer to it alone"),
        ("var r = R { n: 1, v: [0.0; 3] }\n    let p = ^r.n", "`r.n` is not an item of a row"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = ^a[4]", "4 is past the end of an array of 3 elements"),
        // It has no whole, no fields and no length.
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = ^a[0]\n    let y = p.*", "a ^f32 is a row: its first item is `p[0]`"),
        ("var a: [2]R = [R { n: 1, v: [0.0; 3] }; 2]\n    let p = ^a[0]\n    let y = p.n", "a ^R is a row, which has no 'n'; its first item is `p[0]`"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = ^a[0]\n    let y = p.len", "a ^f32 is a row, which has no 'len'"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = ^a[0]\n    let y = p[1..]", "a row does not know where it ends"),
        ("var a: [2]R = [R { n: 1, v: [0.0; 3] }; 2]\n    let p = ^a[0]\n    let y = p.total()", "expected *R, found ^R; a `^` is into a row, and a `*` is to one thing: `&p[i]` is one item of it"),
        // An interface has its methods, and any function in scope that takes one.
        ("var r = R { n: 1, v: [0.0; 3] }\n    let w: Totals = &r\n    let y = w.totall()", "interface 'Totals' has no method 'totall', and no function of that name is in scope"),
        // Each thing is written one way.
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = &a\n    let y = p.*[1]", "brackets go through a pointer without the `.*`: write `p[..]`"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = &a\n    let y = p.*.x", "a dot goes through a pointer without the `.*`: write `p.x`"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = &a\n    p.*.xy = [1.0, 2.0]", "write `p.xy`"),
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = &a\n    let y = p.*.len", "write `p.len`"),
        ("var r = R { n: 1, v: [0.0; 3] }\n    let p = &r\n    let y = p.*.n", "write `p.n`"),
        // An index written out is checked through the pointer as it is on the array.
        ("var a: [3]f32 = [1.0, 2.0, 3.0]\n    let p = &a\n    let y = p[3]", "index 3 is out of bounds for an array of 3 elements"),
    ];
    for (i, (line, wanted)) in cases.iter().enumerate() {
        let message = check_snippet_error(&format!("pointers_rejected_{i}"), &format!("{top}\nup fn main() -> i64 {{\n    {line}\n    return 0\n}}\n"));
        assert!(message.contains(wanted), "case {i} `{line}`: wanted `{wanted}`, got: {message}");
    }
}

#[test]
fn test_rows_are_formatted_as_they_are_written() {
    let source = "fn f(p: ^u8, q: ?^?*[4]u8) -> ^[3]f32 {\n    let a = ^s.items[i + 1]\n    let b = ^p[0] as ^u16\n    let c = x ^ y\n    return ^a[0]\n}\n";
    let once = strata::fmt::format_source(source, "rows.str").expect("it parses");
    assert_eq!(once, source);
}

#[test]
fn test_a_generic_function_that_does_not_check_is_refused_every_time() {
    // BUG 385. Kept in Rust: each must not build. The first reading of an argument failed unseen, and the
    // second found the function there, with nothing in it.
    let top = "fn bad[T](x: T) -> T { return nope(x) }\nfn empty[T](x: T) -> T { if x == x { return x } }\nfn first[T](x: T, y: T) -> T { return x }\nfn one[T](x: T) -> T { return x }\n";
    for (i, (line, wanted)) in [
        ("let x = first(bad(3), bad(4))", "undefined symbol 'nope'"),
        ("let x = one(bad(3))", "undefined symbol 'nope'"),
        ("let x = first(empty(3), empty(4))", "return"),
        ("let x = one(one(bad(2.5)))", "undefined symbol 'nope'"),
    ]
    .iter()
    .enumerate()
    {
        let message = check_snippet_error(&format!("bug385_{i}"), &format!("{top}\nup fn main() -> i64 {{\n    {line}\n    return 0\n}}\n"));
        assert!(message.contains(wanted), "`{line}` gave: {message}");
    }
}

#[test]
fn test_wrapping_operators() {
    // Kept in Rust: it checks the formatter on source text.
    // `+%`, `-%` and `*%` are arithmetic that is meant to wrap round on overflow, with the
    // compound forms `+%=`, `-%=` and `*%=`. Expected values are computed here.
    let hash = (0xcbf29ce484222325u64 ^ 97).wrapping_mul(0x100000001b3);
    let mut seed = 0x9E3779B97F4A7C15u64;
    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    seed = seed.wrapping_sub(0xFFFFFFFFFFFFFFF0);
    let expected = format!(
        "4\n255\n254\n{}\n{}\n{}\n14\n5\n{}\n{}\n{}\n",
        hash as i64,
        i32::MAX.wrapping_add(1),
        i64::MAX.wrapping_add(1),
        seed as i64,
        (40000u16).wrapping_mul(3),
        (-100i8).wrapping_sub(100),
    );
    let src = r#"
use std.io

var start: u8 = 250
var top32: i32 = 2147483647
var top64: i64 = 9223372036854775807

up fn main() -> i64 {
    var a: u8 = start
    a = a +% 10
    io.println_i64(a as i64)
    a -%= 5
    io.println_i64(a as i64)
    a *%= 2
    io.println_i64(a as i64)
    let basis: u64 = 0xcbf29ce484222325
    io.println_i64(((basis ^ 97) *% 0x100000001b3) as i64)
    io.println_i64((top32 +% 1) as i64)
    io.println_i64(top64 +% 1)
    // The wrapping forms sit at the same level as the plain ones.
    io.println_i64(2 +% 3 *% 4)
    io.println_i64(10 -% 2 -% 3)
    var seed: u64 = 0x9E3779B97F4A7C15
    seed = seed *% 6364136223846793005 +% 1442695040888963407
    seed -%= 0xFFFFFFFFFFFFFFF0
    io.println_i64(seed as i64)
    let wide: u16 = 40000
    io.println_i64((wide *% 3) as i64)
    let low: i8 = -100
    io.println_i64((low -% 100) as i64)
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("wrapping_operators", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, expected);

    // The formatter writes them back as they were written.
    let formatted = format_source(src, "main.str").unwrap();
    for piece in ["a +% 10", "a -%= 5", "a *%= 2", "2 +% 3 *% 4", "10 -% 2 -% 3"] {
        assert!(formatted.contains(piece), "formatter lost `{piece}`:\n{formatted}");
    }
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);

    // A float has no wrapping to ask for.
    let float_op = check_snippet_error(
        "wrapping_float_operator",
        "up fn main() -> i64 {\n    let x = 1.5 +% 2.0\n    return 0\n}\n",
    );
    assert!(float_op.contains("the wrapping operator `+%` needs integer operands"), "{float_op}");
    let float_assign = check_snippet_error(
        "wrapping_float_assign",
        "up fn main() -> i64 {\n    var x: f64 = 1.5\n    x *%= 2.0\n    return 0\n}\n",
    );
    assert!(float_assign.contains("a wrapping assignment needs an integer on the left"), "{float_assign}");
}

#[test]
fn test_debug_builds_stop_on_integer_overflow() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // In a `--debug` build a plain `+`, `-` or `*` that overflows its integer type stops
    // the program and says where. The wrapping forms never stop.
    let run_debug = |name: &str, src: &str| -> (i32, String, String) {
        let dir = std::env::temp_dir().join(format!("strata_ovf_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src_path = dir.join("main.str");
        let exe_path = dir.join("main.exe");
        fs::write(&src_path, src).unwrap();
        let out = strata::compile_file_debug(&src_path, Some(std_dir())).expect("compile_file_debug");
        fs::write(&exe_path, &out.link.exe_bytes).unwrap();
        let res = std::process::Command::new(&exe_path).output().unwrap();
        let _ = fs::remove_dir_all(&dir);
        (
            res.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&res.stdout).to_string(),
            String::from_utf8_lossy(&res.stderr).to_string(),
        )
    };

    // Each line is an operation on values the compiler cannot see through. The ones in
    // `stops` overflow; the ones in `passes` sit exactly at a limit and must not stop.
    let stops: [(&str, &str, &str, &str); 20] = [
        ("u8", "250", "a + 10", "`+` on u8"),
        ("u8", "5", "a - 6", "`-` on u8"),
        ("u8", "16", "a * 16", "`*` on u8"),
        ("i8", "100", "a + 28", "`+` on i8"),
        ("i8", "-100", "a - 29", "`-` on i8"),
        ("i8", "-64", "a * 3", "`*` on i8"),
        ("u16", "65535", "a + 1", "`+` on u16"),
        ("i16", "-32768", "a - 1", "`-` on i16"),
        ("u32", "65536", "a * 65536", "`*` on u32"),
        ("i32", "2147483647", "a + 1", "`+` on i32"),
        ("i32", "-2147483648", "a - 1", "`-` on i32"),
        ("i64", "9223372036854775807", "a + 1", "`+` on i64"),
        ("i64", "-9223372036854775808", "a - 1", "`-` on i64"),
        ("i64", "4611686018427387904", "a * 2", "`*` on i64"),
        ("i64", "-1", "a * (0 - 9223372036854775807 - 1)", "`*` on i64"),
        ("i64", "-9223372036854775808", "a * (0 - 1)", "`*` on i64"),
        ("u64", "18446744073709551615", "a + 1", "`+` on u64"),
        ("u64", "0", "a - 1", "`-` on u64"),
        ("u64", "4294967296", "a * 4294967296", "`*` on u64"),
        ("u64", "3", "a * 6148914691236517206", "`*` on u64"),
    ];
    for (i, (ty, start, expr, wanted)) in stops.iter().enumerate() {
        let src = format!(
            "use std.io\nvar seed: {ty} = {start}\nup fn main() -> i64 {{\n    let a: {ty} = seed\n    let r = {expr}\n    io.println_i64(r as i64)\n    return 0\n}}\n"
        );
        let (code, out, err) = run_debug(&format!("stop{i}"), &src);
        assert_eq!(code, 1, "`{expr}` on {ty} = {start} should stop; printed {out:?} and {err:?}");
        assert!(err.contains("integer overflow in") && err.contains(wanted), "`{expr}`: {err}");
        assert!(err.contains("main.str:5"), "the message should name the file and line: {err}");
        assert!(out.is_empty(), "nothing should be printed after the overflow: {out}");
    }

    let passes: [(&str, &str, &str, i64); 14] = [
        ("u8", "250", "a + 5", 255),
        ("u8", "5", "a - 5", 0),
        ("u8", "15", "a * 17", 255),
        ("i8", "100", "a + 27", 127),
        ("i8", "-100", "a - 28", -128),
        ("i8", "-64", "a * 2", -128),
        ("i32", "-1073741824", "a * 2", -2147483648),
        ("i64", "9223372036854775806", "a + 1", i64::MAX),
        ("i64", "-9223372036854775807", "a - 1", i64::MIN),
        ("i64", "4611686018427387904", "a * (0 - 2)", i64::MIN),
        ("i64", "-1", "a * 9223372036854775807", -i64::MAX),
        ("i64", "0", "a * (0 - 9223372036854775807 - 1)", 0),
        ("u64", "18446744073709551614", "a + 1", -1),
        ("u64", "3", "a * 6148914691236517205", -1),
    ];
    for (i, (ty, start, expr, result)) in passes.iter().enumerate() {
        let src = format!(
            "use std.io\nvar seed: {ty} = {start}\nup fn main() -> i64 {{\n    let a: {ty} = seed\n    let r = {expr}\n    io.println_i64(r as i64)\n    return 0\n}}\n"
        );
        let (code, out, err) = run_debug(&format!("pass{i}"), &src);
        assert_eq!(code, 0, "`{expr}` on {ty} = {start} fits and should not stop: {err}");
        assert_eq!(out.trim(), result.to_string(), "`{expr}` on {ty} = {start}");
    }

    // Compound assignment is checked the same way, and names its own operator.
    let compound = "use std.io\nvar seed: u8 = 200\nup fn main() -> i64 {\n    var a: u8 = seed\n    a += 100\n    io.println_i64(a as i64)\n    return 0\n}\n";
    let (code, _, err) = run_debug("compound", compound);
    assert_eq!(code, 1);
    assert!(err.contains("`+=` on u8") && err.contains("write `+%=`"), "{err}");

    // The wrapping forms are never checked.
    let wrapping = r#"
use std.io
var seed: u8 = 250
var big: u64 = 0xcbf29ce484222325

up fn main() -> i64 {
    var a: u8 = seed
    a = a +% 10
    a -%= 5
    a *%= 2
    io.println_i64(a as i64)
    io.println_i64(((big ^ 97) *% 0x100000001b3) as i64)
    return 0
}
"#;
    let (code, out, err) = run_debug("wrapping", wrapping);
    assert_eq!(code, 0, "{err}");
    let hash = (0xcbf29ce484222325u64 ^ 97).wrapping_mul(0x100000001b3) as i64;
    assert_eq!(out.replace("\r\n", "\n"), format!("254\n{hash}\n"));

    // A check must not cost a function its tail call: a debug build of a deep recursion
    // would run out of stack where the release build does not. Each of the three kinds
    // of check sits in one of these.
    let deep = r#"
use std.io

var table: [4]i64 = [1, 2, 3, 4]

fn sum(n: i64, acc: i64) -> i64 {
    if n == 0 { return acc }
    return sum(n - 1, acc + n)
}

fn walk(n: i64, acc: i64) -> i64 {
    if n == 0 { return acc }
    return walk(n - 1, acc + table[n & 3])
}

fn follow(p: *i64, n: i64, acc: i64) -> i64 {
    if n == 0 { return acc }
    return follow(p, n - 1, acc + p.*)
}

up fn main() -> i64 {
    io.println_i64(sum(2000000, 0))
    io.println_i64(walk(2000000, 0))
    io.println_i64(follow(&table[1], 2000000, 0))
    return 0
}
"#;
    let (code, out, err) = run_debug("deep", deep);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.replace("\r\n", "\n"), "2000001000000\n5000000\n4000000\n");
}

#[test]
fn test_overflow_the_compiler_can_see_is_an_error() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A plain `+`, `-` or `*` on numbers written in the source is worked out by the
    // compiler. If the exact answer does not fit the type, it is refused, in every kind of
    // build. The wrapping forms say the wrap is intended and are accepted.
    let rejected = [
        ("let x: u8 = 200 + 100", "`200 + 100` is 300, which does not fit in `u8` (0 to 255); write `+%`"),
        ("let x: u8 = 5 - 6", "`5 - 6` is -1, which does not fit in `u8`"),
        ("let x: i8 = 64 * 2", "`64 * 2` is 128, which does not fit in `i8` (-128 to 127); write `*%`"),
        ("let x: i32 = 2147483647 + 1", "is 2147483648, which does not fit in `i32`"),
        ("let x: i64 = 9223372036854775807 * 2", "is 18446744073709551614, which does not fit in `i64`"),
        ("let x: u64 = 0 - 1", "`0 - 1` is -1, which does not fit in `u64`"),
        ("let x: u64 = 18446744073709551615 + 1", "is 18446744073709551616, which does not fit in `u64`"),
        ("let x: u8 = 2 * 100 + 100", "`200 + 100` is 300"),
        ("let x: u16 = 300 * 300", "`300 * 300` is 90000, which does not fit in `u16`"),
        ("let y: u8 = 1\n    let x = y + (250 + 10)", "`250 + 10` is 260"),
        ("let x = takes(250 + 10)", "`250 + 10` is 260, which does not fit in `u8`"),
    ];
    for (i, (line, wanted)) in rejected.iter().enumerate() {
        let src = format!(
            "fn takes(v: u8) -> u8 {{\n    return v\n}}\n\nup fn main() -> i64 {{\n    {line}\n    return 0\n}}\n"
        );
        let message = check_snippet_error(&format!("const_overflow_{i}"), &src);
        assert!(message.contains(wanted), "`{line}` gave: {message}");
    }

    let (code, stdout) = compile_and_run_snippet(
        "const_arithmetic_that_fits_or_wraps",
        r#"
use std.io

var seed: u8 = 200

up fn main() -> i64 {
    let a: u8 = 250 + 5
    let b: u8 = 200 +% 100
    let c: i8 = 64 *% 2
    let d: u64 = 0 -% 1
    let e: i32 = 2147483647 +% 1
    let f: i64 = 0 - 9223372036854775807 - 1
    let g: u16 = 255 * 257
    // Not known until the program runs, so it is a debug build's job to catch it.
    let h: u8 = seed +% 100
    io.println_i64((a as i64) + (b as i64) + (c as i64) + (g as i64) + (h as i64))
    io.println_i64((d as i64) + (e as i64))
    io.println_i64(f)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    let first = 255i64 + 44 - 128 + 65535 + 44;
    let second = -1i64 + i32::MIN as i64;
    assert_eq!(stdout, format!("{first}\n{second}\n{}\n", i64::MIN));
}

#[test]
fn test_self_tail_calls_that_pass_slices_strings_and_structs() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A function that ends by calling itself, passing a slice, string or struct, runs as a
    // loop: two million levels deep here, far more than the stack could hold as real calls.
    // The answers are computed in Rust.
    let mut spin = (1i64, 2i64, 3i64);
    for _ in 0..1_500_000 {
        spin = (spin.1, spin.2, spin.0 + 1);
    }
    let expected = format!(
        "5000000\n10000000\n{}\n-2000000\n10\n11\n",
        spin.0 + spin.1 * 2 + spin.2 * 3
    );
    let src = r#"
use std.io

type P = { a: i64, b: i64, c: i64 }

var table: [4]i64 = [1, 2, 3, 4]
var seed: i64 = 7

fn walk(xs: []i64, n: i64, acc: i64) -> i64 {
    if n == 0 { return acc }
    return walk(xs, n - 1, acc + xs[n & 3])
}

fn count(s: str, n: i64, acc: i64) -> i64 {
    if n == 0 { return acc }
    return count(s, n - 1, acc + s.len)
}

fn spin(p: P, n: i64) -> i64 {
    if n == 0 { return p.a + p.b * 2 + p.c * 3 }
    return spin(P { a: p.b, b: p.c, c: p.a + 1 }, n - 1)
}

// The two slices change places on every call. If the hand-over lost one of them, both
// would end up the same and the total would not alternate.
fn alt(a: []i64, b: []i64, n: i64, acc: i64) -> i64 {
    if n == 0 { return acc }
    return alt(b, a, n - 1, acc + a[0] - b[1])
}

// A pointer to a local is different: each level must keep its own `x`, so these stay
// real calls. Reusing the frame would make `p` point at the current level's `x`.
fn chain(p: *i64, n: i64) -> i64 {
    var x: i64 = n * 10
    if n == 0 { return p.* }
    return chain(&x, n - 1)
}

fn both(xs: []i64, p: *i64, n: i64) -> i64 {
    var x: i64 = n * 10 + xs[0]
    if n == 0 { return p.* }
    return both(xs, &x, n - 1)
}

up fn main() -> i64 {
    io.println_i64(walk(table[0..4], 2000000, 0))
    io.println_i64(count("hello", 2000000, 0))
    io.println_i64(spin(P { a: 1, b: 2, c: 3 }, 1500000))
    io.println_i64(alt(table[0..2], table[2..4], 2000000, 0))
    io.println_i64(chain(&seed, 3))
    io.println_i64(both(table[0..4], &seed, 3))
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("self_tail_aggregates", src);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(stdout, expected);

    // The same holds in a debug build, where the slice index and the pointer are checked.
    let dir = std::env::temp_dir().join(format!("strata_tail_dbg_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src_path = dir.join("main.str");
    let exe_path = dir.join("main.exe");
    fs::write(&src_path, src).unwrap();
    let out = strata::compile_file_debug(&src_path, Some(std_dir())).expect("compile_file_debug");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let res = std::process::Command::new(&exe_path).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(res.status.code(), Some(0), "{}", String::from_utf8_lossy(&res.stderr));
    assert_eq!(String::from_utf8_lossy(&res.stdout).replace("\r\n", "\n"), expected);
}

/// A program's syntax tree as text, with source positions removed, and its comments.
#[cfg(test)]
fn shape_of(src: &str, name: &str) -> (String, Vec<String>) {
    let (tokens, comments) = strata::lexer::Lexer::new(src, 0, name).tokenize_with_comments().expect("lex");
    let ast = strata::parser::Parser::new(tokens, name).parse_module().expect("parse");
    let debug = format!("{ast:?}");
    let mut shape = String::with_capacity(debug.len());
    let mut rest = debug.as_str();
    while let Some(at) = rest.find("Span {") {
        shape.push_str(&rest[..at]);
        let close = rest[at..].find('}').expect("end of a span");
        rest = &rest[at + close + 1..];
    }
    shape.push_str(rest);
    (shape, comments.into_iter().map(|c| c.text.trim_end().to_string()).collect())
}

#[test]
fn test_formatter_keeps_parentheses_that_matter_and_every_comment() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"// File header.
// Second line of it.

use std.io // console output

/// A point in the plane.
type P = {
    x: i64, // across
    // the other way
    y: i64,
    // nothing after this
}

type Shade =
    // darkest first
    | Dark
    | Mid // in between
    | Light

/* A block comment
   over two lines. */
fn area(p: P) -> i64 {
    // width times height
    let a = (p.x + 1) * (p.y - 1) // trailing
    let b = a - (p.x - 1)
    let c = -(a + b)
    let d = !(a > b)
    let e = (a / 2) as u8
    let f = (a as u8) + 1
    let g = -(a as i64)
    let h = (a + b) * 2 +% (c *% (a -% b))
    let k = a - b - c
    let m = (&p).x + (p).y
    if (P { x: 1, y: 2 }).x == 1 {
        // inside the if
        io.println("one")
    } else {
        io.println("other") // after other
        // end of else
    }
    match a {
        // first arm
        1 => io.println("1") // one
        _ => io.println("many")
        // end of match
    }
    return a + b + (if d { 1 } else { 0 }) + (e as i64) + (f as i64) + g + h + k + m + c
    // end of function
}

up fn main() -> i64 {
    io.println_i64(area(P { x: 3, y: 5 }))
    return 0
}
// End of file.
"#;
    let formatted = format_source(src, "main.str").unwrap();

    // Parentheses the meaning depends on are kept, and so are those written round an operand
    // that is itself an operator's expression (BUG 347); those round a name are dropped.
    for kept in [
        "let a = (p.x + 1) * (p.y - 1) // trailing",
        "let b = a - (p.x - 1)",
        "let c = -(a + b)",
        "let d = !(a > b)",
        "let e = (a / 2) as u8",
        "let f = (a as u8) + 1",
        "let g = -(a as i64)",
        "let h = (a + b) * 2 +% (c *% (a -% b))",
        "let k = a - b - c",
        "let m = (&p).x + p.y",
        "if (P { x: 1, y: 2 }.x == 1) {",
        "(if d { 1 } else { 0 })",
    ] {
        assert!(formatted.contains(kept), "expected `{kept}` in:\n{formatted}");
    }
    // Comments stay with what they describe.
    for kept in [
        "// File header.\n// Second line of it.\n\nuse std.io // console output\n",
        "/// A point in the plane.\ntype P = {\n    x: i64, // across\n    // the other way\n    y: i64,\n    // nothing after this\n}",
        "    // darkest first\n    | Dark\n    | Mid // in between\n    | Light",
        "/* A block comment\n   over two lines. */\nfn area(p: P) -> i64 {\n    // width times height\n",
        "        // inside the if\n        io.println(\"one\")\n",
        "        io.println(\"other\") // after other\n        // end of else\n    }",
        "        // first arm\n        1 => io.println(\"1\") // one\n",
        "        // end of match\n    }",
        "    // end of function\n}",
        "\n// End of file.\n",
    ] {
        assert!(formatted.contains(kept), "expected {kept:?} in:\n{formatted}");
    }

    // Formatting changes neither the program nor its comments, and is stable.
    assert_eq!(shape_of(src, "a").0, shape_of(&formatted, "b").0);
    assert_eq!(shape_of(src, "a").1, shape_of(&formatted, "b").1);
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);
    let (code_a, out_a) = compile_and_run_snippet("fmt_original", src);
    let (code_b, out_b) = compile_and_run_snippet("fmt_formatted", &formatted);
    assert_eq!((code_a, out_a.as_str()), (0, "one\nmany\n49\n"));
    assert_eq!((code_b, out_b), (code_a, out_a));
}

#[test]
fn test_formatter_preserves_every_source_file_in_the_repository() {
    // Kept in Rust: it runs the formatter over every source file in the repository.
    // The parser is called here directly, on a test thread's 2 MB stack. In a debug build
    // its frames are large enough that the deepest example reaches the quarter of that the
    // parser allows itself, and is refused as too deeply nested. `strata` itself parses with
    // the room `with_room` gives it, so this test does too.
    strata::stack::with_room(formatter_preserves_every_source_file);
}

fn formatter_preserves_every_source_file() {
    // Every Strata source file here is formatted, and the result must be the same program
    // (the same syntax tree, positions aside), carry the same comments in the same order,
    // and format to itself. The generated Windows bindings are left out for time.
    fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n == "windows" || n == "build" || n == "target") {
                    continue;
                }
                collect(&path, out);
            } else if path.extension().is_some_and(|e| e == "str") {
                out.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for top in ["std", "kit", "examples", "tests"] {
        collect(&root.join(top), &mut files);
    }
    files.sort();
    assert!(files.len() > 100, "found only {} source files", files.len());

    let mut problems = Vec::new();
    for path in &files {
        let name = path.strip_prefix(root).unwrap().display().to_string();
        let src = fs::read_to_string(path).unwrap();
        let formatted = match format_source(&src, &name) {
            Ok(f) => f,
            Err(e) => {
                problems.push(format!("{name}: does not format: {}", e.message));
                continue;
            }
        };
        let before = shape_of(&src, &name);
        let tokens = strata::lexer::Lexer::new(&formatted, 0, &name).tokenize_with_comments();
        let reparsed = tokens.and_then(|(t, _)| strata::parser::Parser::new(t, &name).parse_module());
        if let Err(e) = reparsed {
            problems.push(format!("{name}: formatted text does not parse: {} (line {})", e.message, e.span.line));
            continue;
        }
        let after = shape_of(&formatted, &name);
        if before.0 != after.0 {
            let at = before.0.bytes().zip(after.0.bytes()).position(|(a, b)| a != b).unwrap_or(0);
            let from = at.saturating_sub(120);
            problems.push(format!(
                "{name}: formatting changed the program near: ...{}... became ...{}...",
                &before.0[from..(at + 80).min(before.0.len())],
                &after.0[from..(at + 80).min(after.0.len())]
            ));
        } else if before.1 != after.1 {
            problems.push(format!("{name}: comments changed ({} before, {} after)", before.1.len(), after.1.len()));
        } else if format_source(&formatted, &name).ok().as_deref() != Some(formatted.as_str()) {
            problems.push(format!("{name}: formatting the result again changes it"));
        }
    }
    assert!(problems.is_empty(), "{} of {} files:\n{}", problems.len(), files.len(), problems.join("\n"));
}

#[test]
fn test_formatter_keeps_string_bytes() {
    // Kept in Rust: it checks the formatter on source text.
    // A string is a sequence of bytes, and comes back as it was spelled: text written as
    // UTF-8 as that text, and an escape as that escape, also where escapes together spell
    // valid text (BUG 347). The bytes are the same.
    let src = "use std.io\n\nup fn main() -> i64 {\n    let text = \"caf\u{e9} \u{2014} \u{65e5}\u{672c}\u{8a9e}\"\n    let mixed = \"tab\\there \\x1b[0m caf\\xC3\\xA9 \\xFF\\x00 end\"\n    io.println(text)\n    io.println_i64(text.len + mixed.len)\n    return 0\n}\n";
    let formatted = format_source(src, "main.str").unwrap();
    assert!(formatted.contains("let text = \"caf\u{e9} \u{2014} \u{65e5}\u{672c}\u{8a9e}\""), "{formatted}");
    assert!(formatted.contains("\"tab\\there \\x1b[0m caf\\xC3\\xA9 \\xFF\\x00 end\""), "{formatted}");
    assert_eq!(shape_of(src, "a").0, shape_of(&formatted, "b").0);
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);
    let (code_a, out_a) = compile_and_run_snippet("fmt_bytes_original", src);
    let (code_b, out_b) = compile_and_run_snippet("fmt_bytes_formatted", &formatted);
    assert_eq!(code_a, 0);
    assert_eq!((code_b, out_b), (code_a, out_a));
}

#[test]
fn test_character_literals_take_byte_escapes() {
    // Kept in Rust: it checks the formatter on source text.
    // A character literal accepts `\xHH`, as a string does, so any byte can be written
    // without putting a raw control code in the source.
    let src = r#"use std.io

up fn main() -> i64 {
    let esc: u8 = '\x1b'
    let high: u8 = '\xE9'
    let top: u8 = '\xFF'
    let lower: u8 = '\x7f'
    let zero: u8 = '\x00'
    let letter: u8 = '\x41'
    io.println_i64((esc as i64) + (high as i64) * 2 + (top as i64) * 3 + (lower as i64) * 5 + (zero as i64) * 7)
    if letter == 'A' { io.println("same letter") }
    return match esc {
        '\x1b' => 0
        _ => 1
    }
}
"#;
    let (code, stdout) = compile_and_run_snippet("char_escapes", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, format!("{}\nsame letter\n", 0x1b + 0xE9 * 2 + 0xFF * 3 + 0x7f * 5));

    // The formatter writes an unprintable character as its escape and a printable one as
    // itself, and the program is the same either way.
    let formatted = format_source(src, "main.str").unwrap();
    for kept in ["'\\x1B'", "'\\xE9'", "'\\xFF'", "'\\x7F'", "let zero: u8 = '\\0'", "let letter: u8 = 'A'"] {
        assert!(formatted.contains(kept), "expected {kept} in:\n{formatted}");
    }
    assert_eq!(shape_of(src, "a").0, shape_of(&formatted, "b").0);
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);

    // A control code typed straight into the source comes back as an escape.
    let raw = "up fn main() -> i64 {\n    let esc: u8 = '\u{1b}'\n    return 0\n}\n";
    let tidy = format_source(raw, "main.str").unwrap();
    assert!(tidy.contains("let esc: u8 = '\\x1B'"), "{tidy}");
    assert_eq!(shape_of(raw, "a").0, shape_of(&tidy, "b").0);

    let bad = check_snippet_error("char_bad_escape", "up fn main() -> i64 {\n    let c: u8 = '\\xZ1'\n    return 0\n}\n");
    assert!(bad.contains("invalid \\xHH hex escape in character literal"), "{bad}");
}

/// An empty folder for one test.
fn locate_test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("strata_locate_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run the compiler in `dir`. Returns its exit code, standard output and error output.
fn strata_in(dir: &Path, home: Option<&Path>, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_strata"));
    cmd.args(args).current_dir(dir).env_remove("STRATA_HOME");
    // A test that runs one file more than once sees each run in full: what `strata test`
    // caches is tried by tests of its own, which ask for it with `--cache`.
    if args.first() == Some(&"test") {
        cmd.args(["--no-cache"]);
        if args.contains(&"--cache") {
            cmd = Command::new(env!("CARGO_BIN_EXE_strata"));
            cmd.args(args.iter().filter(|a| **a != "--cache")).current_dir(dir).env_remove("STRATA_HOME");
        }
    }
    if let Some(home) = home {
        cmd.env("STRATA_HOME", home);
    }
    let out = cmd.output().expect("run strata");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

#[test]
fn test_library_code_never_comes_from_the_current_directory() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = locate_test_dir("planted");
    fs::write(
        dir.join("main.str"),
        "use std.io\n\nup fn main() -> i64 {\n    io.println(\"the real library\")\n    return 0\n}\n",
    )
    .unwrap();

    let (code, stdout, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!((code, stdout.as_str()), (0, "the real library\n"), "{stderr}");
    let (code, _, stderr) = strata_in(&dir, None, &["build", "main.str", "-o", "before.exe"]);
    assert_eq!(code, 0, "{stderr}");

    // A `std` and a `kit` folder beside the program, as a downloaded folder might hold. This
    // `println` prints nothing, so using it would show.
    fs::create_dir_all(dir.join("std")).unwrap();
    fs::write(dir.join("std").join("io.str"), "up fn println(s: str) {\n}\n").unwrap();
    fs::create_dir_all(dir.join("kit")).unwrap();

    let (code, stdout, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!((code, stdout.as_str()), (0, "the real library\n"), "{stderr}");

    // The same program is built whatever folder the command is run from.
    let (code, _, stderr) = strata_in(&dir, None, &["build", "main.str", "-o", "inside.exe"]);
    assert_eq!(code, 0, "{stderr}");
    let parent = dir.parent().unwrap();
    let from_above = format!("{}\\main.str", dir.file_name().unwrap().to_string_lossy());
    let outside = dir.join("outside.exe");
    let (code, _, stderr) =
        strata_in(parent, None, &["build", &from_above, "-o", &outside.display().to_string()]);
    assert_eq!(code, 0, "{stderr}");
    let before = fs::read(dir.join("before.exe")).unwrap();
    assert!(before == fs::read(dir.join("inside.exe")).unwrap(), "a planted folder changed the program");
    assert!(before == fs::read(&outside).unwrap(), "the program depends on where it was built from");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_library_names_resolve_only_in_the_library() {
    // Kept in Rust: it checks `strata check` as a user runs it.
    let dir = locate_test_dir("names");
    let src = dir.join("src");
    fs::create_dir_all(src.join("std")).unwrap();
    fs::create_dir_all(src.join("kit").join("zz_not_a_kit")).unwrap();
    fs::write(src.join("std").join("zz_not_in_library.str"), "up fn seven() -> i64 { return 7 }\n").unwrap();
    fs::write(src.join("kit").join("zz_not_a_kit").join("thing.str"), "up fn seven() -> i64 { return 7 }\n")
        .unwrap();

    // A project file cannot stand in for a library module, even one the library lacks.
    for name in ["std.zz_not_in_library", "kit.zz_not_a_kit.thing"] {
        let last = name.rsplit('.').next().unwrap();
        fs::write(
            src.join("main.str"),
            format!("use {name}\n\nup fn main() -> i64 {{\n    return {last}.seven()\n}}\n"),
        )
        .unwrap();
        let (code, _, stderr) = strata_in(&dir, None, &["check", "src\\main.str"]);
        assert_ne!(code, 0, "{name} was accepted");
        assert!(stderr.contains(&format!("cannot resolve module '{name}'")), "{stderr}");
    }

    // On its own, `kit` (or `std`) is an ordinary module name, as `strata new --kit` uses it.
    fs::write(src.join("kit.str"), "up fn seven() -> i64 { return 7 }\n").unwrap();
    fs::write(src.join("main.str"), "use kit\n\nup fn main() -> i64 {\n    return kit.seven()\n}\n").unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["run", "src\\main.str"]);
    assert_eq!(code, 7, "{stderr}");
    fs::write(src.join("main.str"), "use kit.seven\n\nup fn main() -> i64 {\n    return seven()\n}\n").unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["run", "src\\main.str"]);
    assert_eq!(code, 7, "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_error_messages_show_readable_paths() {
    // Kept in Rust: it checks how the compiler finds and builds projects.
    let dir = locate_test_dir("display");
    let elsewhere = locate_test_dir("display_elsewhere");
    fs::create_dir_all(dir.join("src")).unwrap();
    let file = dir.join("src").join("bad.str");
    fs::write(&file, "up fn main() -> i64 {\n    return x\n}\n").unwrap();

    // Inside the current directory: the path from there.
    let (code, _, stderr) = strata_in(&dir, None, &["check", "src\\bad.str"]);
    assert_ne!(code, 0);
    assert!(stderr.starts_with("src\\bad.str:2:12: error: undefined symbol 'x'"), "{stderr}");
    assert!(stderr.contains("    return x"), "the source line is still shown: {stderr}");

    // Outside it: the full path, in its plain form.
    let full = strata::locate::plain(&fs::canonicalize(&file).unwrap()).display().to_string();
    assert!(!full.starts_with("\\\\?\\"), "{full}");
    let (code, _, stderr) = strata_in(&elsewhere, None, &["check", &file.display().to_string()]);
    assert_ne!(code, 0);
    assert!(stderr.starts_with(&format!("{full}:2:12: error:")), "{stderr}");
    assert!(stderr.contains("    return x"), "{stderr}");

    // An error in an imported file is named the same way.
    fs::write(dir.join("src").join("helper.str"), "up fn seven() -> i64 {\n    return y\n}\n").unwrap();
    fs::write(dir.join("src").join("main.str"), "use helper\n\nup fn main() -> i64 {\n    return helper.seven()\n}\n")
        .unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["check", "src\\main.str"]);
    assert_ne!(code, 0);
    assert!(stderr.starts_with("src\\helper.str:2:12: error:"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&elsewhere);
}

#[test]
fn test_the_toolchain_folder_can_be_named_outright() {
    // Kept in Rust: it checks `strata check` as a user runs it.
    let dir = locate_test_dir("home");
    let home = dir.join("toolchain");
    fs::create_dir_all(home.join("std")).unwrap();
    fs::create_dir_all(home.join("kit").join("tiny")).unwrap();
    fs::write(home.join("std").join("answers.str"), "up fn forty() -> i64 { return 40 }\n").unwrap();
    fs::write(home.join("kit").join("tiny").join("two.str"), "up fn two() -> i64 { return 2 }\n").unwrap();
    fs::write(
        dir.join("main.str"),
        "use std.answers\nuse kit.tiny.two\n\nup fn main() -> i64 {\n    return answers.forty() + two.two()\n}\n",
    )
    .unwrap();

    // The named folder is used as given, for the standard library and for kits.
    let (code, _, stderr) = strata_in(&dir, Some(&home), &["run", "main.str"]);
    assert_eq!(code, 42, "{stderr}");

    // The real library has neither module.
    let (code, _, stderr) = strata_in(&dir, None, &["check", "main.str"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("cannot resolve module 'std.answers'"), "{stderr}");

    // A folder that is not a toolchain says so instead of searching elsewhere.
    let (code, _, stderr) = strata_in(&dir, Some(&dir.join("nothing_here")), &["check", "main.str"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("cannot resolve module 'std.answers': the library folder"), "{stderr}");
    assert!(stderr.contains("nothing_here\\std does not exist"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_compiler_with_no_libraries_says_so() {
    // Kept in Rust: it checks `strata check` as a user runs it.
    let dir = locate_test_dir("alone");
    // Only meaningful where no folder above the temporary directory happens to hold a `std`.
    if dir.ancestors().any(|d| d.join("std").is_dir()) {
        let _ = fs::remove_dir_all(&dir);
        return;
    }
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let copy = bin.join("strata.exe");
    fs::copy(env!("CARGO_BIN_EXE_strata"), &copy).unwrap();
    fs::write(dir.join("main.str"), "use std.io\n\nup fn main() -> i64 {\n    return 0\n}\n").unwrap();
    // A `std` folder in the current directory is not picked up to fill the gap.
    fs::create_dir_all(dir.join("work").join("std")).unwrap();
    fs::write(dir.join("work").join("std").join("io.str"), "").unwrap();

    let out = Command::new(&copy)
        .args(["check", "..\\main.str"])
        .current_dir(dir.join("work"))
        .env_remove("STRATA_HOME")
        .output()
        .expect("run the copied compiler");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("cannot resolve module 'std.io': this toolchain's libraries were not found (set STRATA_HOME"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_programs_do_not_carry_the_folders_they_were_built_in() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = locate_test_dir("carried");
    let src = dir.join("prog.str");
    fs::write(&src, "up fn main() -> i64 {\n    let n: i64 = 1\n    assert(n == 2)\n    return 0\n}\n").unwrap();
    let out = compile_file(&src, Some(std_dir())).expect("compile");
    let exe = dir.join("prog.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();

    let run = Command::new(&exe).output().expect("run");
    let stderr = String::from_utf8_lossy(&run.stderr).replace("\r\n", "\n");
    assert_eq!(run.status.code(), Some(1));
    assert_eq!(stderr, "prog.str:3: assert(n == 2) failed\n    n: 1\n");

    let folder = dir.file_name().unwrap().to_string_lossy().into_owned();
    let found = out.link.exe_bytes.windows(folder.len()).any(|w| w == folder.as_bytes());
    assert!(!found, "the program contains the name of the folder it was built in");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_one_build_request_covers_every_kind_of_build() {
    // Kept in Rust: it reads the PDB the compiler writes.
    use strata::driver::{BuildRequest, Product, build};
    let dir = locate_test_dir("request");
    let src = dir.join("main.str");
    // Overflows a `u8` at run time, on a value the compiler cannot see through.
    fs::write(
        &src,
        "use std.io\nvar seed: u8 = 250\nup fn main() -> i64 {\n    let a: u8 = seed\n    let r = a + 10\n    io.println_i64(r as i64)\n    return 0\n}\n",
    )
    .unwrap();
    let libraries = Some(strata::locate::Libraries::beside(&std_dir()));
    let request = |product: Product| BuildRequest {
        libraries: libraries.clone(),
        ..BuildRequest::new(&src, product)
    };
    // The subsystem field of a PE file: 3 is a console program, 2 a windowed one.
    let subsystem = |bytes: &[u8]| {
        let pe = u32::from_le_bytes(bytes[0x3c..0x40].try_into().unwrap()) as usize;
        u16::from_le_bytes(bytes[pe + 92..pe + 94].try_into().unwrap())
    };
    let run = |name: &str, bytes: &[u8]| {
        let exe = dir.join(name);
        fs::write(&exe, bytes).unwrap();
        let out = Command::new(&exe).output().expect("run");
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).into_owned())
    };

    // The existing entry points are settings of a request and give the same bytes.
    let program = build(&request(Product::Program)).unwrap();
    assert!(program.bytes().unwrap() == compile_file(&src, Some(std_dir())).unwrap().link.exe_bytes.as_slice());
    assert_eq!(subsystem(program.bytes().unwrap()), 3);
    let windowed = build(&request(Product::Windowed)).unwrap();
    assert!(windowed.bytes().unwrap() == compile_file_gui(&src, Some(std_dir())).unwrap().link.exe_bytes.as_slice());
    assert_eq!(subsystem(windowed.bytes().unwrap()), 2);
    let object = build(&request(Product::Object)).unwrap();
    assert!(object.bytes().unwrap() == compile_coff_obj(&src, Some(std_dir())).unwrap().as_slice());

    // A combination no entry point offered: a windowed program with run-time checks.
    let checked = build(&BuildRequest {
        checks: true,
        ..request(Product::Windowed)
    })
    .unwrap();
    assert_eq!(subsystem(checked.bytes().unwrap()), 2);
    assert_eq!(run("unchecked.exe", windowed.bytes().unwrap()).0, 0);
    let (code, stderr) = run("checked.exe", checked.bytes().unwrap());
    assert_ne!(code, 0, "the overflow should stop a checked build");
    assert!(stderr.contains("integer overflow in main") && stderr.contains("main.str:5"), "{stderr}");

    // Checks and debug information are separate settings.
    let checks_only = build(&BuildRequest {
        checks: true,
        ..request(Product::Program)
    })
    .unwrap();
    let with_debug_info = build(&BuildRequest {
        checks: true,
        debug_info: Some("main.pdb".to_string()),
        ..request(Product::Program)
    })
    .unwrap();
    assert!(checks_only.bytes().unwrap() != with_debug_info.bytes().unwrap());
    assert_ne!(run("checks_only.exe", checks_only.bytes().unwrap()).0, 0);
    assert!(
        with_debug_info.bytes().unwrap()
            == strata::compile_file_debug(&src, Some(std_dir())).unwrap().link.exe_bytes.as_slice()
    );

    // Checking makes nothing.
    let check = build(&request(Product::Check { needs_main: true })).unwrap();
    assert!(check.bytes().is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_build_reports_everything_it_read() {
    // Kept in Rust: it calls the compiler's own parts directly.
    use strata::driver::{BuildRequest, Product, build};
    let dir = locate_test_dir("inputs");
    fs::write(dir.join("helper.str"), "up fn seven() -> i64 {\n    return 7\n}\n").unwrap();
    fs::write(
        dir.join("main.str"),
        "use std.io\nuse helper.seven\n\nup fn main() -> i64 {\n    io.println_i64(seven())\n    return 0\n}\n",
    )
    .unwrap();
    let request = BuildRequest {
        libraries: Some(strata::locate::Libraries::beside(&std_dir())),
        ..BuildRequest::new(dir.join("main.str"), Product::Program)
    };
    let result = build(&request).unwrap();

    // Every file read is listed once, with a hash of its contents.
    for file in [dir.join("main.str"), dir.join("helper.str"), std_dir().join("io.str")] {
        let id = fs::canonicalize(&file).unwrap();
        let listed: Vec<u64> = result.inputs.files.iter().filter(|(f, _)| *f == id).map(|(_, h)| *h).collect();
        assert_eq!(listed, [strata::module::content_hash(&fs::read(&file).unwrap())], "{}", file.display());
    }
    assert_ne!(strata::module::content_hash(b"a"), strata::module::content_hash(b"b"));

    // `use helper.seven` could have meant a module `helper/seven.str`. That place was looked in
    // and is remembered, because a file appearing there changes what the import means.
    let would_be = strata::locate::plain(&fs::canonicalize(&dir).unwrap()).join("helper").join("seven.str");
    assert!(
        result.inputs.missed.iter().any(|m| strata::locate::plain(m) == would_be),
        "{:?}",
        result.inputs.missed
    );
    assert!(result.inputs.missed.iter().all(|m| m.is_absolute() && !m.exists()));

    // Building again with nothing changed reads the same things and gives the same bytes.
    let again = build(&request).unwrap();
    assert!(again.inputs == result.inputs);
    assert!(again.bytes().unwrap() == result.bytes().unwrap());

    // With that file created, no file read before has changed, and the program is different.
    fs::create_dir_all(dir.join("helper")).unwrap();
    fs::write(&would_be, "up fn eight() -> i64 {\n    return 8\n}\n").unwrap();
    let changed = match build(&request) {
        Ok(after) => after.bytes().unwrap() != result.bytes().unwrap(),
        Err(_) => true,
    };
    assert!(changed);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_command_line_options_work_in_any_position() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = locate_test_dir("cli_options");
    // Overflows a `u8` at run time: a checked build stops, an unchecked one returns 0.
    fs::write(
        dir.join("main.str"),
        "var seed: u8 = 250\nup fn main() -> i64 {\n    let a: u8 = seed\n    let r = a + 10\n    if r == 4 { return 0 }\n    return 3\n}\n",
    )
    .unwrap();

    // `--debug` before the file used to be taken for the file's name.
    for args in [["run", "--debug", "main.str"], ["run", "main.str", "--debug"]] {
        let (code, _, stderr) = strata_in(&dir, None, &args);
        assert_ne!(code, 0, "{args:?}");
        assert!(stderr.contains("integer overflow in main"), "{args:?}: {stderr}");
    }
    let (code, _, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!(code, 0, "{stderr}");

    // The same build, however its options are ordered.
    let orders: [&[&str]; 3] = [
        &["build", "main.str", "-o", "a.exe", "--debug", "--gui"],
        &["build", "--gui", "--debug", "-o", "b.exe", "main.str"],
        &["build", "-o", "c.exe", "main.str", "--gui", "--debug"],
    ];
    for args in orders {
        let (code, _, stderr) = strata_in(&dir, None, args);
        assert_eq!(code, 0, "{args:?}: {stderr}");
    }
    let a = fs::read(dir.join("a.exe")).unwrap();
    assert!(a == fs::read(dir.join("b.exe")).unwrap() && a == fs::read(dir.join("c.exe")).unwrap());
    // A windowed program with checks: a combination that did not exist before.
    let pe = u32::from_le_bytes(a[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(u16::from_le_bytes(a[pe + 92..pe + 94].try_into().unwrap()), 2);
    assert_ne!(Command::new(dir.join("a.exe")).status().unwrap().code(), Some(0));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_run_passes_arguments_after_two_dashes_to_the_program() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = locate_test_dir("cli_args");
    fs::write(
        dir.join("main.str"),
        "use std.io\nuse std.mem\nuse std.vec\nuse std.env\n\nup fn main() -> i64 {\n    var arena = mem.Arena.pages(65536)\n    defer arena.destroy()\n    var argv = env.args(&arena)\n    defer argv.free()\n    loop i in 1..argv.len {\n        io.println(argv.ptr[i])\n    }\n    return argv.len - 1\n}\n",
    )
    .unwrap();
    // Everything after `--` is the program's, including what looks like an option of `run`.
    let (code, stdout, stderr) = strata_in(&dir, None, &["run", "main.str", "--", "--debug", "two words", "-o"]);
    assert_eq!((code, stdout.as_str()), (3, "--debug\ntwo words\n-o\n"), "{stderr}");
    let (code, stdout, _) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!((code, stdout.as_str()), (0, ""));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_command_line_reports_and_exit_statuses() {
    // Kept in Rust: it checks what each command prints and the status it ends with, as a user runs it.
    let dir = locate_test_dir("cli_report");
    fs::write(
        dir.join("main.str"),
        "up fn main() -> i64 {\n    let used: i64 = 5\n    let dead: i64 = 99\n    return used\n}\n",
    )
    .unwrap();
    fs::write(dir.join("bad.str"), "up fn main() -> i64 {\n    return x\n}\n").unwrap();

    // Status lines go to the error stream and say what was made; standard output stays empty.
    let (code, stdout, stderr) = strata_in(&dir, None, &["build", "main.str"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(stderr.contains("  Building  main.str\n"), "{stderr}");
    assert!(stderr.contains("  Finished  main.exe (") && stderr.contains(" bytes) in "), "{stderr}");
    assert!(dir.join("main.exe").is_file());
    // A warning reads like an error: where, then what.
    assert!(stderr.contains("main.str:3:5: warning: unused variable 'dead'"), "{stderr}");

    // `--quiet` hides the status lines and nothing else.
    let (code, stdout, stderr) = strata_in(&dir, None, &["build", "--quiet", "main.str"]);
    assert_eq!((code, stdout.as_str()), (0, ""));
    assert!(!stderr.contains("Building") && !stderr.contains("Finished"), "{stderr}");
    assert!(stderr.contains("warning: unused variable 'dead'"), "{stderr}");

    // `run` and `test` print only what the program prints.
    let (code, stdout, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!((code, stdout.as_str(), stderr.as_str()), (5, "", ""));

    // 1: the work failed.
    let (code, stdout, stderr) = strata_in(&dir, None, &["build", "bad.str"]);
    assert_eq!((code, stdout.as_str()), (1, ""));
    assert!(stderr.contains("bad.str:2:12: error: undefined symbol 'x'"), "{stderr}");
    assert!(!stderr.contains("Finished") && !dir.join("bad.exe").exists(), "{stderr}");
    assert_eq!(strata_in(&dir, None, &["build", "no_such_file.str"]).0, 1);

    // 2: the command was not understood. It says what, and how the command is written.
    let (code, _, stderr) = strata_in(&dir, None, &["build", "main.str", "--bogus"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("'strata build' has no option '--bogus'"), "{stderr}");
    assert!(stderr.contains("usage: strata build [file.str] [-o <out>]"), "{stderr}");
    let (code, _, stderr) = strata_in(&dir, None, &["frobnicate"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("strata has no command 'frobnicate'"), "{stderr}");
    assert_eq!(strata_in(&dir, None, &["check"]).0, 2);
    assert_eq!(strata_in(&dir, None, &["build", "main.str", "--gui", "--dll"]).0, 2);
    assert_eq!(strata_in(&dir, None, &[]).0, 2);

    // The help lists every command, and asking for it is not an error.
    let (code, stdout, _) = strata_in(&dir, None, &["help"]);
    assert_eq!(code, 0);
    for command in ["new", "build", "run", "test", "check", "fmt", "lint", "doc", "bench", "lsp", "symbols", "ir",
        "disasm", "dump", "inspect", "link", "ar"]
    {
        assert!(stdout.contains(&format!("  strata {command}")), "{command}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_project_builds_into_its_build_folder_and_knows_when_it_is_up_to_date() {
    // Kept in Rust: it checks how the compiler finds and builds projects.
    use strata::project::{Built, Mode, Project};
    let dir = locate_test_dir("project_build");
    let manifest = strata::project::scaffold_project(&dir, "demo_app").expect("scaffold");
    let project = Project::load(&manifest).expect("load");
    let libraries = || Some(strata::locate::Libraries::beside(&std_dir()));
    let main = dir.join("src").join("main.str");
    let helper = dir.join("src").join("helper.str");
    fs::write(&helper, "up fn seven() -> i64 {\n    return 7\n}\n").unwrap();
    fs::write(
        &main,
        "use std.io\nuse helper\n\nup fn main() -> i64 {\n    io.println(\"Hello from demo_app!\")\n    return helper.seven()\n}\n",
    )
    .unwrap();
    // Builds, and reports whether anything was compiled.
    let build = |mode: Mode| {
        let mut compiled = false;
        let built = project.build(mode, libraries(), &mut || compiled = true).expect("build");
        (built, compiled)
    };
    let rebuilt_to = |built: &Built| match built {
        Built::Rebuilt { output, bytes, .. } => {
            assert!(*bytes > 1000);
            output.clone()
        }
        other => panic!("expected a rebuild, got {other:?}"),
    };

    let (first, compiled) = build(Mode::Release);
    let exe = rebuilt_to(&first);
    assert!(compiled);
    let root = strata::locate::plain(&fs::canonicalize(&dir).unwrap());
    assert_eq!(exe, root.join("build").join("release").join("demo_app.exe"));
    let run = Command::new(&exe).output().expect("run demo_app.exe");
    assert_eq!(run.status.code(), Some(7));
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), "Hello from demo_app!\n");

    // Nothing changed: nothing is compiled. This is what never happened before (BUGS.md 19).
    let (second, compiled) = build(Mode::Release);
    assert!(matches!(second, Built::UpToDate { ref output } if *output == exe) && !compiled, "{second:?}");

    // A file written again with the same contents is not a change; a real edit is, in the
    // entry file or in a file it imports.
    let text = fs::read(&main).unwrap();
    fs::write(&main, &text).unwrap();
    assert!(matches!(build(Mode::Release).0, Built::UpToDate { .. }));
    fs::write(&helper, "up fn seven() -> i64 {\n    return 8\n}\n").unwrap();
    assert_eq!(rebuilt_to(&build(Mode::Release).0), exe);
    assert_eq!(Command::new(&exe).output().unwrap().status.code(), Some(8));
    assert!(matches!(build(Mode::Release).0, Built::UpToDate { .. }));

    // Debug is a separate output with its own record; building it leaves release up to date.
    let debug_exe = rebuilt_to(&build(Mode::Debug).0);
    assert_eq!(debug_exe, root.join("build").join("debug").join("demo_app.exe"));
    assert!(fs::read(&debug_exe).unwrap() != fs::read(&exe).unwrap());
    assert!(matches!(build(Mode::Release).0, Built::UpToDate { .. }));
    assert!(matches!(build(Mode::Debug).0, Built::UpToDate { .. }));

    // An output that is gone, or is no longer what was built, is built again.
    fs::remove_file(&exe).unwrap();
    assert_eq!(rebuilt_to(&build(Mode::Release).0), exe);
    fs::write(&exe, b"not the program").unwrap();
    assert_eq!(rebuilt_to(&build(Mode::Release).0), exe);

    // A file appearing where an import was looked for: `use helper` is tried beside the
    // importing file first, and this folder holds no `helper/` module yet.
    fs::write(&main, "use helper.seven\n\nup fn main() -> i64 {\n    return seven()\n}\n").unwrap();
    assert_eq!(rebuilt_to(&build(Mode::Release).0), exe);
    assert!(matches!(build(Mode::Release).0, Built::UpToDate { .. }));
    fs::create_dir_all(dir.join("src").join("helper")).unwrap();
    fs::write(dir.join("src").join("helper").join("seven.str"), "up fn other() -> i64 {\n    return 1\n}\n").unwrap();
    let mut compiled = false;
    let _ = project.build(Mode::Release, libraries(), &mut || compiled = true);
    assert!(compiled, "a new file changed what an import means, and the build did not notice");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_kit_project_is_every_module_under_src() {
    // Kept in Rust: it checks how the compiler finds and builds projects.
    use strata::project::{Built, Manifest, Mode, Project, TargetKind};
    let dir = locate_test_dir("project_kit");
    let manifest = strata::project::scaffold_kit(&dir, "demo_kit").expect("scaffold kit");
    let package = Manifest::load(&manifest).expect("load manifest").package.unwrap();
    assert_eq!((package.kind, package.entry), (TargetKind::Kit, None));
    let project = Project::load(&manifest).expect("load");
    let libraries = || Some(strata::locate::Libraries::beside(&std_dir()));
    let core = dir.join("src").join("core.str");
    assert!(core.is_file());

    // A kit has no `main`; building it checks its modules and writes no file.
    let built = project.build(Mode::Release, libraries(), &mut || {}).expect("build kit");
    assert!(matches!(&built, Built::Checked(checked) if checked.modules == 1), "{built:?}");
    assert!(!dir.join("build").exists());

    // Every module is checked, including one that nothing else in the kit imports.
    let extra = dir.join("src").join("shapes").join("area.str");
    fs::create_dir_all(extra.parent().unwrap()).unwrap();
    fs::write(&extra, "up fn square(side: i64) -> i64 {\n    return side * nope\n}\n").unwrap();
    let err = project.build(Mode::Release, libraries(), &mut || {}).unwrap_err().to_string();
    assert!(err.contains("undefined symbol 'nope'") && err.contains("area.str:2:"), "{err}");
    fs::write(&extra, "up fn square(side: i64) -> i64 {\n    return side * side\n}\n").unwrap();
    let built = project.build(Mode::Release, libraries(), &mut || {}).expect("build kit");
    assert!(matches!(&built, Built::Checked(checked) if checked.modules == 2), "{built:?}");

    // The files with tests are the ones `strata test` runs.
    let with_tests: Vec<_> = project.test_files().unwrap().iter().map(|p| p.file_name().unwrap().to_owned()).collect();
    assert_eq!(with_tests, ["core.str"]);
    let tests = strata::compile_tests(&core, Some(std_dir())).expect("compile kit tests");
    let exe = dir.join("kit_tests.exe");
    fs::write(&exe, &tests.link.exe_bytes).unwrap();
    assert_eq!(Command::new(&exe).output().unwrap().status.code(), Some(0));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_manifest_cannot_be_misread_or_reach_outside_its_folder() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    let dir = locate_test_dir("project_manifest");
    let project = dir.join("inner").join("app");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("src").join("main.str"), "up fn main() -> i64 {\n    return 0\n}\n").unwrap();
    fs::write(dir.join("outside.str"), "up fn main() -> i64 {\n    return 0\n}\n").unwrap();
    let build_with = |manifest: &str| {
        fs::write(project.join("strata.toml"), manifest).unwrap();
        strata_in(&project, None, &["build"])
    };

    // A misspelt setting is an error with its line, not a setting silently dropped.
    let (code, _, stderr) = build_with("[package]\nname = \"app\"\nkidn = \"gui\"\n");
    assert_eq!(code, 1);
    assert!(stderr.contains("strata.toml:3: unknown setting `kidn` in [package]"), "{stderr}");

    // The output used to go wherever the manifest said. That setting is gone.
    let (code, _, stderr) = build_with("[package]\nname = \"app\"\nout = \"../../escaped/outside.exe\"\n");
    assert_eq!(code, 1);
    assert!(stderr.contains("strata.toml:3: `out` is no longer a setting"), "{stderr}");
    assert!(!dir.join("escaped").exists());

    // Nor can the entry be a file outside the project.
    for entry in ["../../outside.str", &dir.join("outside.str").display().to_string().replace('\\', "/")] {
        let (code, _, stderr) = build_with(&format!("[package]\nname = \"app\"\nentry = \"{entry}\"\n"));
        assert_eq!(code, 1, "{entry}");
        assert!(stderr.contains("strata.toml:3: `entry`: must"), "{entry}: {stderr}");
    }
    assert!(!project.join("build").exists(), "nothing should have been built");

    // And a manifest that is in order builds.
    let (code, _, stderr) = build_with("[package]\nname = \"app\"\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(project.join("build").join("release").join("app.exe").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_commands_understand_a_project_from_anywhere_inside_it() {
    // Kept in Rust: it checks how the compiler finds and builds projects.
    let dir = locate_test_dir("project_commands");
    if dir.ancestors().skip(1).any(|d| d.join("strata.toml").is_file()) {
        let _ = fs::remove_dir_all(&dir);
        return;
    }
    // With no file and no project, the command says what it needs.
    let (code, _, stderr) = strata_in(&dir, None, &["build"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("no file was given, and there is no strata.toml here or in a folder above"), "{stderr}");

    let (code, _, stderr) = strata_in(&dir, None, &["new", "app"]);
    assert_eq!(code, 0, "{stderr}");
    let app = dir.join("app");
    let src = app.join("src");
    fs::write(
        src.join("util.str"),
        "up fn double(n: i64) -> i64 {\n    return n + n\n}\n\ntest \"double\" {\n    assert(double(4) == 8)\n}\n",
    )
    .unwrap();
    let exe = app.join("build").join("release").join("app.exe");

    // From the project's folder: built once, then up to date.
    let (code, stdout, stderr) = strata_in(&app, None, &["build"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(stderr.contains("  Building  app (release)\n"), "{stderr}");
    assert!(stderr.contains("  Finished  build\\release\\app.exe ("), "{stderr}");
    assert!(exe.is_file());
    let (code, _, stderr) = strata_in(&app, None, &["build"]);
    assert_eq!(code, 0);
    assert_eq!(stderr, "Up to date  build\\release\\app.exe\n");

    // From a folder inside it, the same project is found. The output is above the current
    // folder now, so it is shown in full.
    let full = strata::locate::plain(&fs::canonicalize(&exe).unwrap()).display().to_string();
    let (code, _, stderr) = strata_in(&src, None, &["build"]);
    assert_eq!((code, stderr), (0, format!("Up to date  {full}\n")));
    let (code, stdout, stderr) = strata_in(&src, None, &["run"]);
    assert_eq!((code, stdout.as_str(), stderr.as_str()), (0, "Hello from app!\n", ""));
    let (code, stdout, stderr) = strata_in(&src, None, &["check"]);
    assert_eq!((code, stdout.as_str()), (0, "OK: app passed typecheck and bottom-up visibility checks\n"), "{stderr}");
    let (code, stdout, stderr) = strata_in(&src, None, &["test"]);
    assert_eq!((code, stdout.as_str()), (0, "test double ... ok\n1 test(s) passed.\n"), "{stderr}");
    assert_eq!(stderr, "   Testing  util.str\n");

    // A debug build is its own output; it used to be impossible for a project.
    let (code, _, stderr) = strata_in(&app, None, &["build", "--debug"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("  Building  app (debug)\n"), "{stderr}");
    assert!(app.join("build").join("debug").join("app.exe").is_file());
    assert_eq!(strata_in(&app, None, &["run", "--debug"]).1, "Hello from app!\n");

    // From outside, by naming the folder or the manifest.
    for named in ["app", "app\\strata.toml"] {
        let (code, _, stderr) = strata_in(&dir, None, &["build", named]);
        assert_eq!((code, stderr.as_str()), (0, "Up to date  app\\build\\release\\app.exe\n"), "{named}");
    }
    // What a project builds to is the manifest's to say.
    let (code, _, stderr) = strata_in(&app, None, &["build", "-o", "elsewhere.exe"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("'-o' is for building one file"), "{stderr}");

    // One file is still built on its own, beside itself, inside a project or not.
    let (code, _, stderr) = strata_in(&src, None, &["build", "main.str", "--quiet"]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(src.join("main.exe").is_file());

    // A kit has nothing to run, and says so.
    assert_eq!(strata_in(&dir, None, &["new", "--kit", "shapes"]).0, 0);
    let kit = dir.join("shapes");
    let (code, _, stderr) = strata_in(&kit, None, &["run"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("shapes is a kit, which has nothing to run"), "{stderr}");
    let (code, _, stderr) = strata_in(&kit, None, &["build"]);
    assert_eq!(code, 0);
    assert!(stderr.contains("  Checking  kit shapes\n") && stderr.contains("kit shapes: 1 module checked in "), "{stderr}");
    let (code, stdout, _) = strata_in(&kit, None, &["check"]);
    assert_eq!((code, stdout.as_str()), (0, "OK: kit shapes (1 module) passed typecheck and bottom-up visibility checks\n"));
    let (code, stdout, _) = strata_in(&kit, None, &["test"]);
    assert_eq!((code, stdout.as_str()), (0, "test add ... ok\n1 test(s) passed.\n"));
    let _ = fs::remove_dir_all(&dir);
}

/// Write a file for a tooling test, making its folders.
fn tooling_put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Run the compiler in `dir` with `store` as the kit store, so a test never touches the real one.
fn strata_with_store(dir: &Path, store: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_strata"))
        .args(args)
        .current_dir(dir)
        .env_remove("STRATA_HOME")
        .env("STRATA_KITSTORE", store)
        .output()
        .expect("run strata");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

#[test]
fn test_a_workspace_uses_its_member_kits_as_they_are_on_disk() {
    // Kept in Rust: it checks `strata check`, `strata test` as a user runs them.
    let ws = locate_test_dir("workspace");
    let store = ws.join("empty_store");
    let run = |dir: &Path, args: &[&str]| strata_with_store(dir, &store, args);
    tooling_put(&ws.join("strata.toml"), "[workspace]\nmembers = [\"app\", \"Kits/Shapes\"]\n");
    tooling_put(&ws.join("app").join("strata.toml"), "[package]\nname = \"app\"\n");
    tooling_put(
        &ws.join("app").join("src").join("main.str"),
        "use std.io\nuse kit.shapes.area\n\nup fn main() -> i64 {\n    io.println_i64(area.square(6))\n    return 0\n}\n",
    );
    let kit = ws.join("kits").join("shapes");
    tooling_put(&kit.join("strata.toml"), "[package]\nname = \"shapes\"\nkind = \"kit\"\n");
    let area = kit.join("src").join("area.str");
    tooling_put(
        &area,
        "up fn square(side: i64) -> i64 {\n    return side * side\n}\n\ntest \"square\" {\n    assert(square(3) > 0)\n}\n",
    );
    let exe = ws.join("build").join("app").join("release").join("app.exe");

    // In the root, a command applies to every member. All build into one build folder there.
    let (code, _, stderr) = run(&ws, &["build"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("  Building  app (release)\n") && stderr.contains("  Checking  kit shapes\n"), "{stderr}");
    assert!(stderr.contains("  Finished  build\\app\\release\\app.exe ("), "{stderr}");
    assert!(exe.is_file() && !ws.join("app").join("build").exists());
    assert_eq!(String::from_utf8_lossy(&Command::new(&exe).output().unwrap().stdout).trim(), "36");
    let (_, _, stderr) = run(&ws, &["build"]);
    assert!(stderr.contains("Up to date  build\\app\\release\\app.exe\n") && !stderr.contains("Building"), "{stderr}");

    // The kit is used as it is on disk: an edit to it is seen at once, with nothing to install.
    tooling_put(
        &area,
        "up fn square(side: i64) -> i64 {\n    return side * side * 2\n}\n\ntest \"square\" {\n    assert(square(3) > 0)\n}\n",
    );
    let (code, _, stderr) = run(&ws, &["build", "-p", "app"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("  Building  app (release)\n") && !stderr.contains("kit shapes"), "{stderr}");

    // Inside a member, a command applies to that member; its output is still the workspace's.
    let (code, stdout, stderr) = run(&ws.join("app").join("src"), &["run"]);
    assert_eq!((code, stdout.as_str()), (0, "72\n"), "{stderr}");
    // In the root, `run` runs the one member that is a program.
    assert_eq!(run(&ws, &["run"]).1, "72\n");
    let (code, stdout, stderr) = run(&ws, &["test"]);
    assert_eq!((code, stdout.as_str()), (0, "test square ... ok\n1 test(s) passed.\n"), "{stderr}");
    let (code, stdout, _) = run(&ws, &["check"]);
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "OK: app passed typecheck and bottom-up visibility checks\nOK: kit shapes (1 module) passed typecheck and bottom-up visibility checks\n"
    );
    let (code, _, stderr) = run(&ws, &["build", "-p", "nope"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("there is no member named 'nope' here; there is: app, shapes"), "{stderr}");

    // A package the workspace does not list is not part of it, though it sits inside.
    tooling_put(&ws.join("other").join("strata.toml"), "[package]\nname = \"other\"\n");
    tooling_put(
        &ws.join("other").join("src").join("main.str"),
        "use kit.shapes.area\n\nup fn main() -> i64 {\n    return area.square(1)\n}\n",
    );
    let (code, _, stderr) = run(&ws.join("other"), &["build"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("cannot resolve module 'kit.shapes.area'"), "{stderr}");

    // A kit's name comes from one place only: a member cannot take a shipped kit's name.
    tooling_put(&ws.join("strata.toml"), "[workspace]\nmembers = [\"app\", \"kits/shapes\", \"kits/text\"]\n");
    tooling_put(&ws.join("kits").join("text").join("strata.toml"), "[package]\nname = \"text\"\nkind = \"kit\"\n");
    tooling_put(&ws.join("kits").join("text").join("src").join("core.str"), "up fn one() -> i64 {\n    return 1\n}\n");
    let (code, _, stderr) = run(&ws, &["build", "-p", "app"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("kit text ships with the toolchain"), "{stderr}");
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn test_kits_are_installed_into_a_store_and_packed_with_what_they_need() {
    // Kept in Rust: it checks `strata kit` as a user runs it.
    let dir = locate_test_dir("store");
    let store = dir.join("store");
    let run = |at: &Path, args: &[&str]| strata_with_store(at, &store, args);
    let own_version = "0.0.15a build 000098";

    let json = dir.join("kits").join("json");
    tooling_put(&json.join("strata.toml"), "[package]\nname = \"json\"\nversion = \"1.4.0\"\nkind = \"kit\"\n");
    tooling_put(&json.join("src").join("parse.str"), "up fn answer() -> i64 {\n    return 40\n}\n");
    let richtext = dir.join("kits").join("richtext");
    tooling_put(
        &richtext.join("strata.toml"),
        &format!("[package]\nname = \"richtext\"\nversion = \"{own_version}\"\nkind = \"kit\"\n\n[dependencies]\njson = \"1.4.0\"\n"),
    );
    tooling_put(
        &richtext.join("src").join("layout.str"),
        "use kit.json.parse\n\nup fn width() -> i64 {\n    return parse.answer() + 2\n}\n",
    );
    let app = dir.join("app");
    tooling_put(
        &app.join("strata.toml"),
        &format!("[package]\nname = \"app\"\n\n[dependencies]\nrichtext = \"{own_version}\"\n"),
    );
    tooling_put(&app.join("src").join("main.str"), "use kit.richtext.layout\n\nup fn main() -> i64 {\n    return layout.width()\n}\n");

    // A kit that is not installed is named, with who wants it.
    let (code, _, stderr) = run(&app, &["build"]);
    assert_eq!(code, 1);
    assert!(stderr.contains(&format!("kit richtext {own_version}, used by app, is not installed")), "{stderr}");

    // An install that would leave a kit without something it needs is refused whole.
    let (code, _, stderr) = run(&dir, &["kit", "install", "kits\\richtext"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("needs kit json 1.4.0, which is neither in the deps folder nor installed; nothing was installed"), "{stderr}");
    assert!(!store.join("richtext").exists());

    let (code, _, stderr) = run(&dir, &["kit", "install", "kits\\json"]);
    assert_eq!((code, stderr.as_str()), (0, " Installed  json 1.4.0\n"));
    assert!(store.join("json").join("1.4.0").join("src").join("parse.str").is_file());
    let (code, _, stderr) = run(&richtext, &["kit", "install"]);
    assert_eq!((code, stderr), (0, format!(" Installed  richtext {own_version}\n")));
    let (code, stdout, _) = run(&dir, &["kit", "list"]);
    assert_eq!((code, stdout), (0, format!("json 1.4.0\nrichtext {own_version}\n")));

    // The program names only `richtext`; what that needs in turn is found through it.
    assert_eq!(run(&app, &["run"]).0, 42);

    // Installing the same contents again changes nothing. Different contents under the same
    // version are refused: an installed version always means the same code.
    let (code, _, stderr) = run(&dir, &["kit", "install", "kits\\json"]);
    assert_eq!((code, stderr.as_str()), (0, " Unchanged  json 1.4.0 (already installed)\n"));
    tooling_put(&json.join("src").join("parse.str"), "up fn answer() -> i64 {\n    return 41\n}\n");
    let (code, _, stderr) = run(&dir, &["kit", "install", "kits\\json"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("kit json 1.4.0 is already installed with different contents"), "{stderr}");
    assert_eq!(run(&app, &["run"]).0, 42);

    // Packing writes the kit with everything it needs beside it, laid out like the store.
    let handover = dir.join("handover");
    let (code, _, stderr) = run(&dir, &["kit", "pack", "kits\\richtext", "-o", "handover"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("    Packed  json 1.4.0\n"), "{stderr}");
    assert!(handover.join("strata.toml").is_file() && handover.join("src").join("layout.str").is_file());
    let packed_json = handover.join("deps").join("json").join("1.4.0");
    assert!(fs::read_to_string(packed_json.join("src").join("parse.str")).unwrap().contains("return 40"));

    // Someone with an empty store installs that one folder and has everything, kept apart.
    let theirs = dir.join("their_store");
    let (code, _, stderr) = strata_with_store(&dir, &theirs, &["kit", "install", "handover"]);
    assert_eq!((code, stderr), (0, format!(" Installed  json 1.4.0\n Installed  richtext {own_version}\n")));
    assert!(theirs.join("json").join("1.4.0").join("strata.toml").is_file());
    assert!(!theirs.join("richtext").join(own_version).join("deps").exists());
    assert_eq!(strata_with_store(&app, &theirs, &["run"]).0, 42);

    // A program is packed the same way, and installing it installs what it needs.
    let (code, _, stderr) = run(&app, &["kit", "pack", "-o", "..\\app_bundle"]);
    assert_eq!(code, 0, "{stderr}");
    let third = dir.join("third_store");
    let (code, _, stderr) = strata_with_store(&dir, &third, &["kit", "install", "app_bundle"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(third.join("json").is_dir() && third.join("richtext").is_dir() && !third.join("app").exists());
    assert_eq!(strata_with_store(&dir.join("app_bundle"), &third, &["run"]).0, 42);

    // A program has one version of a kit. Two kits that want different versions are both named.
    tooling_put(&json.join("strata.toml"), "[package]\nname = \"json\"\nversion = \"2.0.0\"\nkind = \"kit\"\n");
    assert_eq!(run(&dir, &["kit", "install", "kits\\json"]).0, 0);
    let other = dir.join("kits").join("other");
    tooling_put(
        &other.join("strata.toml"),
        "[package]\nname = \"other\"\nversion = \"1.0\"\nkind = \"kit\"\n\n[dependencies]\njson = \"2.0.0\"\n",
    );
    tooling_put(&other.join("src").join("core.str"), "use kit.json.parse\n\nup fn n() -> i64 {\n    return parse.answer()\n}\n");
    assert_eq!(run(&dir, &["kit", "install", "kits\\other"]).0, 0);
    tooling_put(
        &app.join("strata.toml"),
        &format!("[package]\nname = \"app\"\n\n[dependencies]\nrichtext = \"{own_version}\"\nother = \"1.0\"\n"),
    );
    let (code, _, stderr) = run(&app, &["build"]);
    assert_eq!(code, 1);
    assert!(
        stderr.contains(&format!("kit other 1.0 uses kit json 2.0.0, but kit richtext {own_version} uses json 1.4.0")),
        "{stderr}"
    );

    // An installed kit cannot take the name of one that ships with the toolchain.
    let text = dir.join("kits").join("text");
    tooling_put(&text.join("strata.toml"), "[package]\nname = \"text\"\nversion = \"1.0\"\nkind = \"kit\"\n");
    tooling_put(&text.join("src").join("core.str"), "up fn one() -> i64 {\n    return 1\n}\n");
    let (code, _, stderr) = run(&dir, &["kit", "install", "kits\\text"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("text is a kit that ships with the toolchain"), "{stderr}");
    assert!(!store.join("text").exists());

    // `strata where` says where all of this is.
    let (code, stdout, _) = run(&app, &["where"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("    store  ") && stdout.contains("store (from STRATA_KITSTORE)\n"), "{stdout}");
    assert!(stdout.contains("  project  app 0.1.0 in ") && stdout.contains("toolchain  "), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_file_in_a_project_sees_what_the_project_sees() {
    // Kept in Rust: it checks `strata lint`, `strata check` as a user runs them.
    let ws = locate_test_dir("file_in_project");
    let store = ws.join("empty_store");
    let run = |dir: &Path, args: &[&str]| strata_with_store(dir, &store, args);
    tooling_put(&ws.join("strata.toml"), "[workspace]\nmembers = [\"app\", \"shapes\"]\n");
    tooling_put(&ws.join("app").join("strata.toml"), "[package]\nname = \"app\"\n");
    let source = "use std.io\nuse kit.shapes.area\n\nup fn main() -> i64 {\n    io.println_i64(area.square(6))\n    return 0\n}\n";
    tooling_put(&ws.join("app").join("src").join("main.str"), source);
    tooling_put(&ws.join("shapes").join("strata.toml"), "[package]\nname = \"shapes\"\nkind = \"kit\"\n");
    tooling_put(&ws.join("shapes").join("src").join("area.str"), "up fn square(side: i64) -> i64 {\n    return side * side\n}\n");

    // One file of the project, named outright, resolves its imports as the project's build does:
    // checked, linted (which is what the editor support runs) and run.
    let (code, _, stderr) = run(&ws, &["check", "app\\src\\main.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = run(&ws, &["lint", "app\\src\\main.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, stdout, stderr) = run(&ws.join("app").join("src"), &["run", "main.str"]);
    assert_eq!((code, stdout.as_str()), (0, "36\n"), "{stderr}");

    // The same file outside any project has the toolchain's libraries and nothing more.
    let loose = locate_test_dir("file_in_project_loose");
    if !loose.ancestors().any(|d| d.join("strata.toml").is_file()) {
        tooling_put(&loose.join("main.str"), source);
        let (code, _, stderr) = run(&loose, &["check", "main.str"]);
        assert_eq!(code, 1);
        assert!(stderr.contains("cannot resolve module 'kit.shapes.area'"), "{stderr}");
    }
    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&loose);
}

#[test]
fn test_example_bench_sieve() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/bench_sieve.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.contains("primes <= 1,000,000: 78498\n"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn test_example_vec_and_sort() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/vec_and_sort.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "asc : -5, 3, 7, 7, 18, 42, 99\ndesc: 99, 42, 18, 7, 7, 3, -5\npopped last: -5\n"
    );
}

#[test]
fn test_example_file_io() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/file_io.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "bytes written: 29\nread back    : Strata Systems Language: 2026\ncontent verified!\nparsed int   : -12345\n"
    );
}

#[test]
fn test_native_windows_dll_export_and_import_roundtrip() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_dll_rt_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    // 1. Compile examples/mathlib.str into a real native Windows PE32+ DLL
    let dll_out = compile_dll(
        &repo_root().join("examples/mathlib.str"),
        "mathlib.dll",
        Some(std_dir()),
    )
    .expect("compile dll");
    assert_eq!(dll_out.link.exports, vec!["add_squares", "factorial"]);
    let dll_path = dir.join("mathlib.dll");
    fs::write(&dll_path, &dll_out.link.exe_bytes).unwrap();

    // 2. Compile a Strata EXE that imports & calls functions from mathlib.dll!
    let app_src = dir.join("caller.str");
    fs::write(
        &app_src,
        r#"
use std.io

extern "mathlib.dll" fn add_squares(a: i64, b: i64) -> i64
extern "mathlib.dll" fn factorial(n: i64) -> i64

up fn main() -> i64 {
    io.println_i64(add_squares(3, 4))
    io.println_i64(factorial(6))
    return 0
}
"#,
    )
    .unwrap();
    let app_out = compile_file(&app_src, Some(std_dir())).expect("compile caller exe");
    let exe_path = dir.join("caller.exe");
    fs::write(&exe_path, &app_out.link.exe_bytes).unwrap();

    // 3. Execute caller.exe (Windows loader resolves mathlib.dll from the same directory!)
    let output = Command::new(&exe_path).output().expect("run caller.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "25\n720\n");
}

#[test]
fn test_coff_obj_and_gui_subsystem_headers() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let obj_bytes = compile_coff_obj(&repo_root().join("examples/mathlib.str"), Some(std_dir()))
        .expect("compile coff obj");
    assert_eq!(u16::from_le_bytes([obj_bytes[0], obj_bytes[1]]), 0x8664); // AMD64
    // .text, .rdata, .data, and the unwind data .xdata and .pdata
    assert_eq!(u16::from_le_bytes([obj_bytes[2], obj_bytes[3]]), 5);

    let gui = compile_file_gui(&repo_root().join("examples/hello.str"), Some(std_dir()))
        .expect("compile gui exe");
    // Optional header starts at 0x98, Subsystem is at opt + 68 = 0xDC
    let subsys = u16::from_le_bytes([gui.link.exe_bytes[0xDC], gui.link.exe_bytes[0xDD]]);
    assert_eq!(subsys, 2); // IMAGE_SUBSYSTEM_WINDOWS_GUI
}

#[test]
fn test_union_exhaustiveness_and_caret_diagnostics() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_exh_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        "type Color = | Red | Green | Blue\nup fn main() -> i64 {\n    let c = Color.Red\n    match c {\n        Color.Red => return 1\n    }\n    return 0\n}\n",
    )
    .unwrap();
    let err = check_file(&src, Some(std_dir())).unwrap_err();
    let rendered = err.to_string();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("non-exhaustive match")
            && err.message.contains("Green")
            && err.message.contains("Blue"),
        "unexpected error: {err}"
    );
    assert!(
        rendered.contains(" | ") && rendered.contains('^'),
        "expected caret diagnostic, got:\n{rendered}"
    );
}

#[test]
fn test_formatter_idempotent() {
    // Kept in Rust: it checks the formatter on source text.
    let messy = "use   std.io\ntype   Pt={x:i64,y:i64}\nup fn main()->i64{\nlet p=Pt{x:1,y:2}\nreturn p.x+p.y\n}\n";
    let fmt1 = format_source(messy, "test.str").expect("fmt1");
    let fmt2 = format_source(&fmt1, "test.str").expect("fmt2");
    assert_eq!(fmt1, fmt2);
    assert!(fmt1.contains("type Pt = {\n    x: i64,\n    y: i64,\n}"));
}

#[test]
fn test_example_hashmap_and_if_expr() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/hashmap.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "alice=95 bob=91 missing=-1 rank=high\nlen=3\n"
    );
}

#[test]
fn test_bitwise_compound_assigns_and_if_expr_scalar() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "bit_assign_if",
        r#"
use std.io

up fn main() -> i64 {
    var x: i64 = 1
    x <<= 4
    x |= 5
    x ^= 1
    x &= 0xFF
    x >>= 1
    let pick = if x == 10 { 100 } else { 0 }
    io.println_i64(x + pick)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "110\n");
}

#[test]
fn test_match_expr_and_or_patterns() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "match_expr_or",
        r#"
use std.io

type Token =
    | Plus
    | Minus
    | Num(i64)
    | Eof

fn classify(n: i64) -> str {
    return match n {
        1 | 2 | 3 => "small"
        4 | 5 => "medium"
        _ => "large"
    }
}

up fn main() -> i64 {
    let t1 = Token.Minus
    let t2 = Token.Num(42)
    let score = match t1 {
        Token.Plus | Token.Minus => 10
        Token.Num(v) => v
        Token.Eof => 0
    }
    let score2 = match t2 {
        Token.Plus | Token.Minus => 10
        Token.Num(v) => v
        Token.Eof => 0
    }
    io.println(classify(2))
    io.println(classify(5))
    io.println(classify(99))
    io.println_i64(score + score2)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "small\nmedium\nlarge\n52\n");
}

#[test]
fn test_const_array_len_alignof_offsetof() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "const_arr_layout",
        r#"
use std.io

let BUF_LEN = 4
type Header = {
    tag: u8,
    len: i64,
    flags: u32,
}

up fn main() -> i64 {
    var arr: [BUF_LEN]i64 = [10, 20, 30, 40]
    var sum: i64 = 0
    loop x in arr[0..arr.len] {
        sum += x
    }
    io.println_i64(sum)
    io.println_i64(alignof(Header))
    io.println_i64(offsetof(Header, tag))
    io.println_i64(offsetof(Header, len))
    io.println_i64(offsetof(Header, flags))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "100\n8\n0\n8\n16\n");
}

#[test]
fn test_struct_default_fields_and_partial_init() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let (code, stdout) = compile_and_run_snippet(
        "struct_defaults",
        r#"
use std.io

type ServerConfig = {
    host: str = "127.0.0.1",
    port: u16 = 8080,
    max_conns: i64 = 128,
}

up fn main() -> i64 {
    let c1 = ServerConfig {}
    let c2 = ServerConfig { port: 443 }
    io.print(c1.host)
    io.print(":")
    io.print_i64(c1.port as i64)
    io.print(" ")
    io.print(c2.host)
    io.print(":")
    io.print_i64(c2.port as i64)
    io.print(" max=")
    io.println_i64(c2.max_conns)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "127.0.0.1:8080 127.0.0.1:443 max=128\n");

    // Verify missing required field (no default) is rejected
    let dir = std::env::temp_dir().join(format!("strata_req_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        "type User = { name: str, age: i64 = 0 }\nup fn main() -> i64 { let u = User {}\n return u.age }\n",
    )
    .unwrap();
    let err = check_file(&src, Some(std_dir())).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("missing required field 'name'"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_multi_object_coff_linking_native_exe() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    let dir = std::env::temp_dir().join(format!("strata_coff_link_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    // 1. Compile examples/mathlib.str to COFF .obj
    let lib_obj = compile_coff_obj(&repo_root().join("examples/mathlib.str"), Some(std_dir()))
        .expect("compile mathlib.obj");

    // 2. Compile a separate app.str calling extern "obj" functions into app.obj
    let app_src = dir.join("app.str");
    fs::write(
        &app_src,
        r#"
use std.io

extern "obj" fn add_squares(a: i64, b: i64) -> i64
extern "obj" fn factorial(n: i64) -> i64

up fn main() -> i64 {
    io.println_i64(add_squares(3, 4))
    io.println_i64(factorial(6))
    return 0
}
"#,
    )
    .unwrap();
    let app_obj = compile_coff_obj(&app_src, Some(std_dir())).expect("compile app.obj");

    // 3. Link both COFF .obj files with Strata's own multi-object COFF linker
    let exe_bytes = strata::linker::link_coff_objects(&[&app_obj, &lib_obj])
        .expect("link coff objects");
    let exe_path = dir.join("linked.exe");
    fs::write(&exe_path, &exe_bytes).unwrap();

    // 4. Execute the linked native Windows .exe
    let output = Command::new(&exe_path).output().expect("run linked.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "25\n720\n");
}

#[test]
fn test_std_env_args_vars_cwd_pid() {
    // Kept in Rust: the program is started with arguments, which only the harness can give it.
    let dir = std::env::temp_dir().join(format!("strata_env_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
use std.io
use std.mem
use std.vec
use std.env

up fn main() -> i64 {
    var arena = mem.Arena.pages(65536)
    defer arena.destroy()

    var argv = env.args(&arena)
    defer argv.free()

    io.println_i64(argv.len)
    loop i in 1..argv.len {
        io.println(argv.ptr[i])
    }

    let val = env.get("STRATA_TEST_VAR", &arena) catch { return 9 }
    io.println(if val != null { val } else { "missing" })

    let miss = env.get("STRATA_NONEXISTENT_XYZ", &arena) catch { return 9 }
    io.println(if miss != null { miss } else { "not_found" })

    let cur = env.cwd(&arena) catch ""
    if cur.len > 0 && env.pid() > 0 {
        io.println("cwd_pid_ok")
    }
    return 0
}
"#,
    )
    .unwrap();
    let out = compile_file(&src, Some(std_dir())).expect("compile std.env test");
    let exe = dir.join("env_test.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();

    let output = Command::new(&exe)
        .args(["--flag", "hello world", "123"])
        .env("STRATA_TEST_VAR", "native_win64")
        .output()
        .expect("run env_test.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert_eq!(
        stdout,
        "4\n--flag\nhello world\n123\nnative_win64\nnot_found\ncwd_pid_ok\n"
    );
}

#[test]
fn test_mem2reg_promotes_locals_and_folds_constants() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_m2r_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
up fn main() -> i64 {
    let a = 15
    let b = 27
    return a + b
}
"#,
    )
    .unwrap();
    let out = compile_file(&src, Some(std_dir())).expect("compile mem2reg test");
    let ir_text = out.ir.dump();
    // Mem2Reg + constant folding should eliminate all Load/Store and fold `15 + 27` -> `42`!
    assert!(!ir_text.contains("Load {"), "expected Mem2Reg to remove Load:\n{ir_text}");
    assert!(!ir_text.contains("Store {"), "expected Mem2Reg to remove Store:\n{ir_text}");
    assert!(ir_text.contains("val: 42"), "expected folded constant 42:\n{ir_text}");

    let exe = dir.join("m2r.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let status = Command::new(&exe).status().expect("run m2r.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(status.code(), Some(42));
}

#[test]
fn test_strength_reduction_and_cmp_jcc_fusion() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_sr_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
use std.io

up fn calc(x: i64, u: u64) -> i64 {
    let a = x * 8       // ShlImm(3)
    let b = x * 10      // MulImm(10)
    let c = (u / 4) as i64 // ShrImm(2)
    return a + b + c
}

up fn main() -> i64 {
    io.println_i64(calc(5, 40))
    return 0
}
"#,
    )
    .unwrap();
    let dll_out = strata::compile_dll(&src, "sr.dll", Some(std_dir())).expect("compile_dll sr");
    let ir_text = dll_out.ir.dump();
    assert!(ir_text.contains("ShlImm"), "expected ShlImm:\n{ir_text}");
    assert!(ir_text.contains("MulImm"), "expected MulImm:\n{ir_text}");
    assert!(ir_text.contains("ShrImm"), "expected ShrImm:\n{ir_text}");

    let out = compile_file(&src, Some(std_dir())).expect("compile strength reduction test");

    let exe = dir.join("sr.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let output = Command::new(&exe).output().expect("run sr.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "100\n");
}

#[test]
fn test_small_function_inlining_and_constant_fold() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_inl_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
fn square(x: i64) -> i64 {
    return x * x
}

up fn main() -> i64 {
    return square(7) + 1
}
"#,
    )
    .unwrap();
    let out = compile_file(&src, Some(std_dir())).expect("compile inline test");
    let ir_text = out.ir.dump();
    // `square` should be inlined into `main`, folded to 50, and tree-shaken away!
    assert_eq!(out.ir.functions.len(), 1, "expected square to be inlined & pruned:\n{ir_text}");
    assert!(ir_text.contains("val: 50"), "expected cross-fn constant fold to 50:\n{ir_text}");

    let exe = dir.join("inl.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let status = Command::new(&exe).status().expect("run inl.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(status.code(), Some(50));
}

#[test]
fn test_builtin_x86_64_disassembler() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let out = compile_file(&repo_root().join("examples/hello.str"), Some(std_dir()))
        .expect("compile hello.str");
    let asm = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    assert!(asm.contains("<_start>:"), "missing _start label");
    assert!(asm.contains("<main>:"), "missing main label");
    assert!(asm.contains("push rbp"), "missing push rbp");
    assert!(asm.contains("kernel32.dll!ExitProcess"), "missing IAT annotation");
    assert!(asm.contains("str \"Hello from Strata"), "missing string annotation");
    assert!(!asm.contains("db 0x"), "unexpected undecoded byte in disasm:\n{asm}");
}

#[test]
fn test_example_self_hosting_lexer() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_lexer.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "total=25 kw=4 id=10 op=2 punct=8\n");
}

#[test]
fn test_packed_struct_layout_and_byte_access() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "packed_struct",
        r#"
use std.io

type Packet = packed {
    magic: u8,
    port: u16,
    seq: u64,
    flags: u8,
}

up fn main() -> i64 {
    let p = Packet {
        magic: 0xAA,
        port: 0x1234,
        seq: 9876543210,
        flags: 0x55,
    }
    let raw = (&p) as ^u8
    io.println_i64(sizeof(Packet))
    io.println_i64(alignof(Packet))
    io.println_i64(offsetof(Packet, port))
    io.println_i64(offsetof(Packet, seq))
    io.println_i64(offsetof(Packet, flags))
    io.println_i64(p.seq as i64)
    io.println_i64(raw[0] as i64)
    io.println_i64(raw[11] as i64)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "12\n1\n1\n3\n11\n9876543210\n170\n85\n");
}

#[test]
fn test_pe64_aslr_base_relocations_and_global_str() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_aslr_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
use std.io

let BANNER: str = "ASLR-relocated global string!"

up fn main() -> i64 {
    io.println(BANNER)
    return 0
}
"#,
    )
    .unwrap();
    let out = compile_file(&src, Some(std_dir())).expect("compile ASLR test");
    // Optional header at 0x98: DllCharacteristics at opt+70 = 0xDE, DataDir[5] at opt+112+40 = 0x130
    let dll_chars = u16::from_le_bytes([out.link.exe_bytes[0xDE], out.link.exe_bytes[0xDF]]);
    assert_eq!(dll_chars, 0x8160, "expected HIGH_ENTROPY_VA | DYNAMIC_BASE | NX_COMPAT");
    let reloc_rva = u32::from_le_bytes(out.link.exe_bytes[0x130..0x134].try_into().unwrap());
    let reloc_size = u32::from_le_bytes(out.link.exe_bytes[0x134..0x138].try_into().unwrap());
    assert!(reloc_rva > 0 && reloc_size >= 12, "expected valid .reloc directory");

    let exe = dir.join("aslr_test.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let output = Command::new(&exe).output().expect("run aslr_test.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "ASLR-relocated global string!\n");
}

#[test]
fn test_builtin_unit_test_runner_and_assert() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_ut_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    // 1. Passing unit tests (note: no `main()` needed!)
    let ok_src = dir.join("math_tests.str");
    fs::write(
        &ok_src,
        r#"
fn add(a: i64, b: i64) -> i64 {
    return a + b
}

test "addition" {
    assert(add(2, 3) == 5)
    assert(add(-10, 10) == 0)
}

test "multiplication" {
    let x = 6 * 7
    assert(x == 42)
}
"#,
    )
    .unwrap();
    let out = strata::compile_tests(&ok_src, Some(std_dir())).expect("compile passing tests");
    let exe = dir.join("math_tests.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let res = Command::new(&exe).output().expect("run math_tests.exe");
    assert_eq!(res.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&res.stdout).replace("\r\n", "\n");
    assert_eq!(
        stdout,
        "test addition ... ok\ntest multiplication ... ok\n2 test(s) passed.\n"
    );

    // 2. Failing assertion exits with code 1 and says what failed on stderr
    let fail_src = dir.join("fail_test.str");
    fs::write(
        &fail_src,
        "test \"boom\" {\n    assert(1 == 2)\n}\n",
    )
    .unwrap();
    let fout = strata::compile_tests(&fail_src, Some(std_dir())).expect("compile failing test");
    let fexe = dir.join("fail_test.exe");
    fs::write(&fexe, &fout.link.exe_bytes).unwrap();
    let fres = Command::new(&fexe).output().expect("run fail_test.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(fres.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&fres.stderr);
    assert!(
        stderr.contains("assert(1 == 2) failed"),
        "expected the failed assert in stderr, got: {stderr}"
    );
}

#[test]
fn test_example_self_hosting_parser_and_evaluator() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_eval.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "eval result = 26\n");
}

#[test]
fn test_check_requires_main_only_for_programs() {
    // Kept in Rust: it checks how the compiler finds and builds projects.
    let root = std::env::temp_dir().join(format!("strata_mainreq_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let no_main = "up fn helper() -> i64 { return 1 }\n";

    // The entry of an `exe` project is a program, so it needs `main`.
    let app = strata::project::scaffold_project(&root.join("app"), "app").expect("scaffold app");
    let app_entry = app.parent().unwrap().join("src").join("main.str");
    fs::write(&app_entry, no_main).unwrap();
    let kind = strata::project::entry_project_kind(&app_entry);
    assert_eq!(kind, Some(strata::project::TargetKind::Exe));
    let err = strata::check_file_with_warnings_mode(&app_entry, Some(std_dir()), kind.unwrap().needs_main())
        .unwrap_err();
    assert!(err.message.contains("must define a 'main'"), "unexpected error: {err}");

    // A kit entry and a file outside any project are checked as library modules.
    let kit = strata::project::scaffold_kit(&root.join("kit"), "kit").expect("scaffold kit");
    let kit_entry = kit.parent().unwrap().join("src").join("core.str");
    let kind = strata::project::entry_project_kind(&kit_entry);
    assert_eq!(kind, Some(strata::project::TargetKind::Kit));
    assert!(!kind.unwrap().needs_main());
    strata::check_file_with_warnings_mode(&kit_entry, Some(std_dir()), false).expect("kit checks");

    let loose = root.join("loose.str");
    fs::write(&loose, no_main).unwrap();
    assert_eq!(strata::project::entry_project_kind(&loose), None);
    strata::check_file_with_warnings_mode(&loose, Some(std_dir()), false).expect("loose file checks");

    // The bundled kits check on their own.
    strata::check_file_with_warnings_mode(&repo_root().join("kit/ds/lru.str"), Some(std_dir()), false)
        .expect("bundled kit checks");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_anonymous_fn_literals_and_inline_sort_callback() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "anon_fn_lit",
        r#"
use std.io
use std.sort

up fn main() -> i64 {
    let double = fn(x: i64) -> i64 {
        return x * 2
    }
    var arr: [5]i64 = [3, 1, 5, 2, 4]
    let s = arr[0..5]
    sort.quicksort(s, fn(a: i64, b: i64) -> i64 {
        return b - a
    })
    io.print_i64(double(s[0]))
    io.print(" ")
    io.println_i64(s[4])
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "10 1\n");
}

#[test]
fn test_sqrt_of_f64_is_f64_where_an_f32_is_wanted() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_sqrt_f32_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"use std.math
up fn main() -> i64 {
    let wide: f64 = 2.0
    let narrow: f32 = math.sqrt(wide)
    return narrow as i64
}
"#,
    )
    .unwrap();
    let err = check_file(&src, Some(std_dir())).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("expected f32, found f64"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_ide_json_diagnostics_and_symbol_outline() {
    // Kept in Rust: it checks what the compiler tells editors about a source file.
    let src = "use std.io\ntype Pt = { x: i64, y: i64 }\nup fn main() -> i64 { return 0 }\n";
    let syms = strata::ide::extract_symbols_json(src, "demo.str").expect("symbols");
    assert!(syms.contains("\"name\":\"Pt\",\"kind\":\"struct\",\"vis\":\"local\""));
    assert!(syms.contains("\"name\":\"main\",\"kind\":\"fn\",\"vis\":\"up\""));

    let dir = std::env::temp_dir().join(format!("strata_ide_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.str");
    fs::write(&bad, "up fn main() -> i64 {\n    let x = 1\n    x = 2\n    return x\n}\n").unwrap();
    let err = check_file(&bad, Some(std_dir())).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    let diag_json = strata::ide::diagnostic_to_json(&err);
    assert!(diag_json.contains("\"ok\":false"));
    assert!(diag_json.contains("\"line\":3"));
    assert!(diag_json.contains("cannot assign to immutable binding"));
}

#[test]
fn test_example_http_server() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/http_server.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "HTTP 200 OK: {\"status\":\"ok\",\"engine\":\"Strata\"}\n");
}

#[test]
fn test_tuple_types_and_destructuring() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tuples",
        r#"
use std.io

fn divmod(a: i64, b: i64) -> (i64, i64) {
    return (a / b, a % b)
}

fn describe(n: i64) -> (str, i64, bool) {
    return ("val", n * 2, n > 10)
}

up fn main() -> i64 {
    let (q, r) = divmod(17, 5)
    io.print_i64(q)
    io.print(",")
    io.print_i64(r)
    io.print(" ")

    let t = describe(12)
    io.print(t.0)
    io.print("=")
    io.print_i64(t.1)
    io.print(" ")

    var (label, _, big) = describe(7)
    label = "ok"
    io.print(label)
    io.print("=")
    io.println(if big { "big" } else { "small" })
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "3,2 val=24 ok=small\n");
}

#[test]
fn test_optional_values_where_std_opt_was() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // `?T` does what `std.opt.Option[T]` did: presence, a default, chaining
    // and `match`; and a generic union is still built from the type expected of it.
    let (code, stdout) = compile_and_run_snippet(
        "optional_values",
        r#"
use std.io

type Box[T] =
    | Full(T)
    | Empty

fn find_positive(n: i64) -> ?i64 {
    if n > 0 {
        return n
    }
    return null
}

fn safe_half(n: i64) -> ?i64 {
    if n % 2 == 0 {
        return n / 2
    }
    return null
}

fn shown(b: Box[str]) -> str {
    return match b {
        Box.Full(s) => s
        Box.Empty => "empty"
    }
}

up fn main() -> i64 {
    let a = find_positive(20)
    let b = find_positive(-5)
    assert(b == null)

    let v1 = if a != null { a } else { 0 }
    let v2 = if b != null { b } else { 99 }

    // Chained: a, plus 4, halved, kept if over 10.
    var kept: i64 = -1
    if a != null {
        let half = safe_half(a + 4)
        if half != null && half > 10 { kept = half }
    }
    let odd = safe_half(7)
    let described = match odd {
        null => "none"
        v => "some"
    }

    let direct: Box[str] = Box.Full("hi")
    let empty: Box[str] = Box.Empty

    io.print_i64(v1)
    io.print(",")
    io.print_i64(v2)
    io.print(",")
    io.print_i64(kept)
    io.print(" ")
    io.print(described)
    io.print(" ")
    io.print(shown(direct))
    io.print("/")
    io.println(shown(empty))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "20,99,12 none hi/empty\n");
}

#[test]
fn test_example_pe_inspect_self_exe() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/pe_inspect.str"));
    assert_eq!(code, 0);
    assert!(stdout.contains("PE32+ Inspector (Strata Self-Hosted)"));
    assert!(stdout.contains("Machine: AMD64 (0x8664)"));
    assert!(stdout.contains("Format: PE32+ (64-bit)"));
    assert!(stdout.contains("Subsystem: CONSOLE"));
    assert!(stdout.contains("ASLR+NX: true (0x8160)"));
    assert!(stdout.contains("ImageBase: 0x140000000"));
    assert!(
        stdout.contains("Sections (4): .text .rdata .data .reloc"),
        "unexpected stdout:\n{stdout}"
    );
}

#[test]
fn test_sse2_xmm_regalloc_float_loop_and_calls() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "xmm_regalloc",
        r#"
use std.io
use std.fmt
use std.mem

// Uses multiple float locals & calls to verify callee-saved XMM6..XMM11 preservation
fn clobber_xmms(a: f64, b: f64) -> f64 {
    var x = a * 1.5
    var y = b + 2.5
    var z = (x - y) * 0.5
    return x + y + z
}

fn integrate_squares(n: i64) -> f64 {
    var sum: f64 = 0.0
    var step: f64 = 0.5
    var cur: f64 = 1.0
    var bias: f64 = 0.25
    var i: i64 = 0
    loop i < n {
        // Call inside loop exercises callee-saved XMM6..XMM11 across calls
        let c = clobber_xmms(cur, bias)
        sum = sum + cur * cur + step + c * 0.0
        cur = cur + 1.0
        i += 1
    }
    return sum + bias
}

up fn main() -> i64 {
    let res = integrate_squares(10)
    // sum_{k=1}^{10} (k^2 + 0.5) + 0.25 = 385 + 5.0 + 0.25 = 390.25
    var sb = fmt.StringBuilder.new(&mem.heap)
    defer sb.free()
    sb.push_f64(res, 2)
    io.println(sb.as_str())
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "390.25\n");
}

#[test]
fn test_example_self_pe_gen() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_pe_gen.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Generated 1536-byte PE32+ exe -> exit code 42\n");
}

#[test]
fn test_lvn_cse_and_copy_propagation() {
    // Kept in Rust: it checks the IR and the optimizer directly.
    let src = r#"
use std.io

up fn poly(x: i64, y: i64) -> i64 {
    if x < 0 {
        return 0
    }
    // Commutative & identical pure subexpressions should be deduplicated by LVN/CSE
    let a = (x * 7 + y) * (y + 7 * x)
    let b = (x * 7 + y) + (y + x * 7)
    return a + b
}

up fn main() -> i64 {
    let r = poly(3, 5)
    io.println_i64(r)
    return 0
}
"#;
    let dir = std::env::temp_dir().join(format!("strata_cse_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "cse.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    // Verify `poly` was optimized down to a single `MulImm(x, 7)` (not 4!)
    let poly_ir = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("poly"))
        .expect("poly fn");
    let mul7_count = poly_ir
        .blocks
        .iter()
        .flat_map(|b| b.instrs.iter())
        .filter(|ins| matches!(ins, strata::ir::Instr::MulImm { imm: 7, .. }))
        .count();
    assert_eq!(mul7_count, 1, "expected LVN/CSE to deduplicate x*7 to 1 MulImm, got {mul7_count}");

    let (code, stdout) = compile_and_run_snippet("lvn_cse", src);
    assert_eq!(code, 0);
    // x=3, y=5 -> 3*7+5 = 26 -> a = 26*26 = 676, b = 26+26 = 52 -> 728
    assert_eq!(stdout, "728\n");
}

#[test]
fn test_docgen_markdown_and_bottom_up_visibility() {
    // Kept in Rust: it checks the documentation the compiler generates.
    let src = r#"//! Vector math stratum.
//! Provides 2D points and distance helpers.

use std.math
up use std.io

/// Private helper (must NOT appear in default `up` API docs).
fn sq(x: f64) -> f64 {
    return x * x
}

/// A 2D point in Cartesian space.
up type Vec2 = {
    x: f64,
    y: f64,
}

/// Computes Euclidean distance between two points.
up fn dist(a: Vec2, b: Vec2) -> f64 {
    return math.sqrt(sq(a.x - b.x) + sq(a.y - b.y))
}
"#;
    let md = strata::docgen::generate_markdown(src, "vec2.str", "vec2", false).expect("docgen");
    assert!(md.contains("# Module `vec2`"));
    assert!(md.contains("Vector math stratum."));
    assert!(md.contains("`up use std.io`"));
    assert!(md.contains("### `Vec2`"));
    assert!(md.contains("A 2D point in Cartesian space."));
    assert!(md.contains("up fn dist(a: Vec2, b: Vec2) -> f64"));
    assert!(md.contains("Computes Euclidean distance between two points."));
    // Bottom-up visibility: private `sq` is excluded by default
    assert!(!md.contains("fn sq("));

    // With include_private = true, private helpers are included
    let md_all = strata::docgen::generate_markdown(src, "vec2.str", "vec2", true).expect("docgen all");
    assert!(md_all.contains("fn sq(x: f64) -> f64"));
}

#[test]
fn test_example_self_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Self-compiled ") && stdout.ends_with(" bytes x86_64 -> exit code 52\n"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn test_hardware_bit_scan_intrinsics_runtime_and_const_fold() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "hw_bitscan",
        r#"
use std.io
use std.math
use std.bits

fn dyn_bits(x: u64) -> (i64, i64, i64) {
    if x == 9999999 {
        return (0, 0, 0)
    }
    return (bits.popcnt(x), bits.ctz(x), bits.clz(x))
}

up fn main() -> i64 {
    // Runtime hardware popcnt/bsf/bsr (including 0 edge cases!)
    let (p0, t0, l0) = dyn_bits(0)
    assert(p0 == 0 && t0 == 64 && l0 == 64)

    let (p1, t1, l1) = dyn_bits(0x8000000000000000)
    assert(p1 == 1 && t1 == 63 && l1 == 0)

    let (p2, t2, l2) = dyn_bits(0x00000000000000F0)
    assert(p2 == 4 && t2 == 4 && l2 == 56)

    // Constant-folded via std.bits
    let all: u64 = 0xFFFFFFFFFFFFFFFF
    assert(bits.popcnt(all) == 64)
    assert(bits.ctz(1024) == 10)
    assert(bits.clz(1) == 63)

    io.print_i64(p2)
    io.print(",")
    io.print_i64(t2)
    io.print(",")
    io.println_i64(l2)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "4,4,56\n");
}

#[test]
fn test_tail_call_optimization_deep_recursion() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_deep",
        r#"
use std.io

// 1,000,000 recursive calls would overflow Windows's 1 MB stack without TCO!
fn sum_tail(n: i64, acc: i64) -> i64 {
    if n <= 0 {
        return acc
    }
    return sum_tail(n - 1, acc + n)
}

// Tests parallel parameter swap (b, a % b) in tail call!
fn gcd_tail(a: i64, b: i64) -> i64 {
    if b == 0 {
        return a
    }
    return gcd_tail(b, a % b)
}

up fn main() -> i64 {
    let s = sum_tail(1000000, 0)
    let g = gcd_tail(1071, 462)
    assert(s == 500000500000)
    assert(g == 21)
    io.print_i64(s)
    io.print(" gcd=")
    io.println_i64(g)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "500000500000 gcd=21\n");
}

#[test]
fn test_tail_call_through_if_and_match_expressions() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_if_match",
        r#"
use std.io

// 10M frames would overflow the 1 MB stack unless both forms become loops.
fn count_if(n: i64, acc: i64) -> i64 {
    return if n == 0 { acc } else { count_if(n - 1, acc + 1) }
}

fn count_match(n: i64, acc: i64) -> i64 {
    return match n {
        0 => acc
        _ => count_match(n - 1, acc + 2)
    }
}

up fn main() -> i64 {
    io.print_i64(count_if(10000000, 0))
    io.print(" ")
    io.println_i64(count_match(10000000, 0))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "10000000 20000000\n");
}

#[test]
fn test_tail_call_snode_mutual_recursion() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_snode",
        r#"
use std.io

snode parity {
    fn even(n: u64) -> bool {
        if n == 0 { return true }
        return odd(n - 1)
    }
    fn odd(n: u64) -> bool {
        if n == 0 { return false }
        return even(n - 1)
    }
}

snode rotate {
    fn ra(n: i64) -> i64 {
        if n == 0 { return 0 }
        return rb(n - 1)
    }
    fn rb(n: i64) -> i64 {
        if n == 0 { return 1 }
        return rc(n - 1)
    }
    fn rc(n: i64) -> i64 {
        if n == 0 { return 2 }
        return ra(n - 1)
    }
}

up fn main() -> i64 {
    // Without sibling tail calls these overflow at roughly 8,000 frames.
    assert(even(10000000))
    assert(!even(10000001))
    io.print_i64(ra(3000001))
    io.print(" ")
    io.println_i64(ra(3000002))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "1 2\n");
}

#[test]
fn test_tail_call_float_and_struct_return_cycles() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_float_struct",
        r#"
use std.io

snode halves {
    fn fa(n: i64, acc: f64) -> f64 {
        if n == 0 { return acc }
        return fb(n - 1, acc + 0.5)
    }
    fn fb(n: i64, acc: f64) -> f64 {
        if n == 0 { return acc }
        return fa(n - 1, acc + 0.5)
    }
}

type Triple = { a: i64, b: i64, c: i64 }

// Struct results are written through the caller's result pointer, which is passed along.
snode triples {
    fn ta(n: i64, acc: i64) -> Triple {
        if n == 0 { return Triple { a: acc, b: 1, c: 2 } }
        return tb(n - 1, acc + 1)
    }
    fn tb(n: i64, acc: i64) -> Triple {
        if n == 0 { return Triple { a: acc, b: 3, c: 4 } }
        return ta(n - 1, acc + 1)
    }
}

up fn main() -> i64 {
    io.print_i64(fa(2000000, 0.0) as i64)
    let t = ta(1000001, 0)
    io.print(" ")
    io.print_i64(t.a)
    io.print(" ")
    io.print_i64(t.b)
    io.print(" ")
    io.println_i64(t.c)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "1000000 1000001 3 4\n");
}

#[test]
fn test_tail_call_stack_arguments() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_stack_args",
        r#"
use std.io

// Six arguments: two travel on the stack, in the caller's own incoming argument area.
snode wide {
    fn w1(n: i64, a: i64, b: i64, c: i64, d: i64, e: i64) -> i64 {
        if n == 0 { return a * 1000000 + b + c + d + e }
        return w2(n - 1, a + 1, b, c, d, e - 1)
    }
    fn w2(n: i64, a: i64, b: i64, c: i64, d: i64, e: i64) -> i64 {
        if n == 0 { return a * 1000000 + b + c + d + e }
        return w1(n - 1, a, b, c, d + 1, e)
    }
}

// Four parameters cannot host six arguments, so this stays an ordinary call.
fn six(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64 {
    return a + b * 10 + c * 100 + d * 1000 + e * 10000 + f * 100000
}
fn four(a: i64, b: i64, c: i64, d: i64) -> i64 {
    return six(a, b, c, d, 5, 6)
}

up fn main() -> i64 {
    io.print_i64(w1(1000000, 0, 7, 8, 0, 1000000))
    io.print(" ")
    io.println_i64(four(1, 2, 3, 4))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    // w1 runs 500,000 times (a: +500,000, e: -500,000) and w2 runs 500,000 times (d: +500,000).
    assert_eq!(stdout, "500001000015 654321\n");
}

#[test]
fn test_tail_call_indirect_interface_and_import() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_indirect",
        r#"
use std.io

extern "kernel32.dll" fn GetTickCount64() -> u64

snode hop {
    fn hop_a(n: i64) -> i64 {
        if n == 0 { return 1 }
        let next: fn(i64) -> i64 = hop_b
        return next(n - 1)
    }
    fn hop_b(n: i64) -> i64 {
        if n == 0 { return 2 }
        let next: fn(i64) -> i64 = hop_a
        return next(n - 1)
    }
}

type Stepper = interface {
    fn go(self, n: i64) -> i64
}
type Walker = { id: i64 }
fn Walker.go(self: *Walker, n: i64) -> i64 {
    if n == 0 { return self.id }
    let s: Stepper = self
    return s.go(n - 1)
}

// Recursive, so it is not inlined; the import call stays a tail jump through the IAT.
fn ticks(n: i64) -> u64 {
    if n > 0 { return ticks(n - 1) }
    return GetTickCount64()
}

up fn main() -> i64 {
    var w = Walker { id: 7 }
    assert(ticks(3) > 0)
    io.print_i64(hop_a(2000001))
    io.print(" ")
    io.println_i64(w.go(2000000))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "2 7\n");
}

#[test]
fn test_tail_call_keeps_frame_when_local_address_escapes() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_escape",
        r#"
use std.io

type Pair = { a: i64, b: i64 }

// Each call must see the previous call's local through p, so the frame cannot be reused.
fn via_field(n: i64, p: *i64) -> i64 {
    var s = Pair { a: n, b: n }
    if n == 0 { return p.* }
    return via_field(n - 1, &s.b)
}

fn via_element(n: i64, p: *i64) -> i64 {
    var arr: [2]i64 = [n, n]
    if n == 0 { return p.* }
    return via_element(n - 1, &arr[1])
}

// The address is kept as a number: a pointer to a local may not be stored in a global.
var saved: i64 = 0
fn via_global(n: i64) -> i64 {
    var x = n
    if n == 0 {
        if saved == 0 { return -1 }
        return (saved as *i64).*
    }
    saved = (&x) as i64
    return via_global(n - 1)
}

fn read_back(n: i64, p: *i64) -> i64 {
    if n == 0 { return p.* }
    return read_back(n - 1, p)
}
fn via_sibling(n: i64) -> i64 {
    var x = n
    return read_back(3, &x)
}

up fn main() -> i64 {
    var outside: i64 = 99
    io.print_i64(via_field(3, &outside))
    io.print(" ")
    io.print_i64(via_element(3, &outside))
    io.print(" ")
    io.print_i64(via_global(2))
    io.print(" ")
    io.println_i64(via_sibling(5))
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "1 1 1 5\n");
}

#[test]
fn test_tail_call_leaves_defer_and_conversions_in_place() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "tco_defer",
        r#"
use std.io

var cleanups: i64 = 0
fn cleanup() { cleanups += 1 }

// The deferred call runs after the recursive call returns, so this is not a tail call.
fn with_defer(n: i64) -> i64 {
    defer cleanup()
    if n == 0 { return 0 }
    return with_defer(n - 1)
}

fn narrow(x: i64) -> i64 { return x + 300 }
fn to_u8(x: i64) -> u8 { return narrow(x) as u8 }

up fn main() -> i64 {
    io.print_i64(with_defer(5))
    io.print(" ")
    io.print_i64(cleanups)
    io.print(" ")
    io.println_i64(to_u8(1) as i64)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "0 6 45\n");
}

#[test]
fn test_strata_bench_profiler_report() {
    // Kept in Rust: it checks the report `strata bench` makes.
    let sieve = repo_root().join("examples/bench_sieve.str");
    let rep = strata::bench::run_benchmark(&sieve, Some(std_dir()), 3).expect("bench");
    assert_eq!(rep.runs, 3);
    assert!(rep.text_bytes > 0 && rep.exe_bytes >= 1536);
    assert!(rep.min_ms <= rep.median_ms && rep.median_ms <= rep.max_ms);
    let formatted = strata::bench::format_report("bench_sieve.str", &rep);
    assert!(formatted.contains("Strata Benchmark: bench_sieve.str"));
    assert!(formatted.contains("Binary:"));
    assert!(formatted.contains("Runtime:  median"));
}

#[test]
fn test_indexed_slice_and_str_loop() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "indexed_loop",
        r#"
use std.io

up fn main() -> i64 {
    let nums: [4]i64 = [10, 20, 30, 40]
    var weighted: i64 = 0
    loop i, v in nums[0..nums.len] {
        weighted += (i + 1) * v
    }
    // 1*10 + 2*20 + 3*30 + 4*40 = 10 + 40 + 90 + 160 = 300
    assert(weighted == 300)

    let slice = nums[1..4]
    var sum: i64 = 0
    loop i, v in slice {
        sum += i + v
    }
    // (0+20) + (1+30) + (2+40) = 93
    assert(sum == 93)

    // Direct `str` byte iteration with index!
    let word = "ABC"
    var acc: i64 = 0
    loop i, ch in word {
        acc += i * 100 + (ch as i64)
    }
    // 0*100+65 + 1*100+66 + 2*100+67 = 498
    assert(acc == 498)

    io.print_i64(weighted)
    io.print(",")
    io.print_i64(sum)
    io.print(",")
    io.println_i64(acc)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "300,93,498\n");
}

#[test]
fn test_raw_hex_escape_and_utf8_string_literals() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "raw_hex_str",
        r#"
use std.io
use std.utf8

up fn main() -> i64 {
    // Exact raw binary bytes via \xHH (no UTF-8 double-encoding!)
    let bin = "\xFF\x00\xDE\xAD\xBE\xEF"
    assert(bin.len == 6)
    assert(bin[0] == 0xff && bin[1] == 0x00 && bin[2] == 0xde && bin[5] == 0xef)

    // Direct UTF-8 byte sequence via \xHH escapes validates cleanly with std.utf8!
    let utf = "A\xc3\xa9\xe2\x82\xac\xf0\x9f\x9a\x80"
    assert(utf.len == 10)
    assert(utf8.is_valid(utf))
    let cps = utf8.codepoint_count(utf) catch { -1 }
    assert(cps == 4)

    io.print("bin=")
    io.print_i64(bin.len)
    io.print(" utf=")
    io.print_i64(utf.len)
    io.print(" cps=")
    io.println_i64(cps)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "bin=6 utf=10 cps=4\n");
}

#[test]
fn test_register_coalescing_reduces_moves() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"
use std.io

fn accum(n: i64) -> i64 {
    var i: i64 = 0
    var s: i64 = 0
    loop i < n {
        s = s + i
        i = i + 1
    }
    return s
}

up fn main() -> i64 {
    io.println_i64(accum(100))
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("reg_coalesce", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "4950\n");

    // Verify Sieve .text size remains compact with coalesced register allocation
    let sieve = compile_file(&repo_root().join("examples/bench_sieve.str"), Some(std_dir()))
        .expect("compile sieve");
    // Of its own code, which is what the allocator's work shows in; what it prints with is `std`'s.
    let text = strata::codegen::disassemble_object(&sieve.obj, sieve.link.text_rva);
    let own = own_code(&text, &["count_primes"]).iter().filter(|l| !l.contains(" nop")).count();
    assert!(own <= 57, "expected the sieve's own code in 57 instructions, got {own}");
    // All of it: what a program that prints a few numbers carries.
    assert!(sieve.obj.text.len() <= 2898, "expected the sieve in 2898 bytes, got {}", sieve.obj.text.len());
}

#[test]
fn test_example_self_lang_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_lang.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Self-lang compiled ")
            && stdout.ends_with(" bytes x86_64 -> exit code 56\n"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn test_unit_union_cast_and_equality() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "unit_union_cast",
        r#"
use std.io

type State =
    | Idle
    | Running
    | Paused
    | Done

fn next_state(s: State) -> State {
    if s == State.Idle {
        return State.Running
    }
    if s == State.Running {
        return State.Done
    }
    return s
}

up fn main() -> i64 {
    let s0 = State.Idle
    let s1 = next_state(s0)
    let s2 = next_state(s1)

    assert(s0 == State.Idle)
    assert(s1 != State.Idle && s1 == State.Running)
    assert(s2 == State.Done)

    let d0 = s0 as i64
    let d1 = s1 as u32
    let d2 = State.Paused as u8
    let d3 = s2 as i64

    assert(d0 == 0 && d1 == 1 && d2 == 2 && d3 == 3)

    io.print_i64(d0)
    io.print(",")
    io.print_i64(d1 as i64)
    io.print(",")
    io.print_i64(d2 as i64)
    io.print(",")
    io.println_i64(d3)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "0,1,2,3\n");
}

#[test]
fn test_example_self_fn_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_fn_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Self-fn-compiler emitted ")
            && stdout.ends_with(" bytes x86_64 -> exit code 32\n"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn test_raw_string_literals() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r###"use std.io
use kit.text.regex
use std.str

up fn main() -> i64 {
    let r = 42
    assert(r == 42)

    let win_path = r"C:\Windows\System32"
    assert(win_path.len == 19)
    assert(win_path[2] == '\\' && win_path[10] == '\\')
    assert(str.eq(win_path, "C:\\Windows\\System32"))

    let pat = r"\d+\.\d+"
    let m = regex.find_str(pat, "Strata v1.23 ready")
    assert(m != null && str.eq(m, "1.23"))

    let quoted = r#"say "hi" \n"#
    assert(quoted.len == 11)
    assert(quoted[4] == '"' && quoted[9] == '\\' && quoted[10] == 'n')

    let hashed = r##"a "# b"##
    assert(hashed.len == 6)
    assert(hashed[2] == '"' && hashed[3] == '#')

    let multi = r"line1
line2"
    assert(multi.len == 11 && multi[5] == '\n')

    io.println(win_path)
    return 0
}
"###;

    // Verify formatter handles raw string literals cleanly and idempotently
    let fmt1 = strata::fmt::format_source(src, "raw_str.str").expect("format1");
    let fmt2 = strata::fmt::format_source(&fmt1, "raw_str.str").expect("format2");
    assert_eq!(fmt1, fmt2);

    let (code, stdout) = compile_and_run_snippet("test_raw_string_literals", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "C:\\Windows\\System32\n");
}

#[test]
fn test_dead_store_and_redundant_reload_elim() {
    // Kept in Rust: it checks the IR and the optimizer directly.
    let src = r#"use std.io

type Pair = {
    x: i64,
    y: i64,
}

fn mutate(p: *Pair) {
    p.x = 99
}

up fn compute(a: i64, b: i64) -> i64 {
    if a < 0 {
        return 0
    }
    var p = Pair { x: 1, y: 2 }
    // Dead stores to p.x overwritten before any read
    p.x = 10
    p.x = a + 3
    p.y = b + 5
    // Repeated loads of p.x and p.y should be forwarded from stores (0 loads!)
    let sum = p.x + p.x + p.y + p.y
    // Dead store right before return
    p.x = 777
    return sum
}

fn escaped_alias(a: i64) -> i64 {
    var p = Pair { x: a, y: 5 }
    mutate(&p)
    // Must reload p.x after mutate(&p) because p escaped!
    return p.x + p.y
}

up fn main() -> i64 {
    let r1 = compute(4, 6)
    let r2 = escaped_alias(10)
    // r1 = 7 + 7 + 11 + 11 = 36; r2 = 99 + 5 = 104
    assert(r1 == 36)
    assert(r2 == 104)
    io.print_i64(r1)
    io.print(",")
    io.println_i64(r2)
    return 0
}
"#;

    let dir = std::env::temp_dir().join(format!("strata_dse_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "dse.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    let comp_ir = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("compute"))
        .expect("compute fn");
    let load_count = comp_ir
        .blocks
        .iter()
        .flat_map(|b| b.instrs.iter())
        .filter(|ins| matches!(ins, strata::ir::Instr::Load { .. }))
        .count();
    let store_count = comp_ir
        .blocks
        .iter()
        .flat_map(|b| b.instrs.iter())
        .filter(|ins| matches!(ins, strata::ir::Instr::Store { .. }))
        .count();
    assert_eq!(
        load_count, 0,
        "expected store-to-load forwarding to eliminate all Loads in compute, got {load_count}"
    );
    assert_eq!(
        store_count, 0,
        "expected DSE to eliminate all dead Stores in compute, got {store_count}"
    );

    let (code, stdout) = compile_and_run_snippet("test_dse_rle", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "36,104\n");
}

#[test]
fn test_example_self_hello_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_hello_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Stage-2 boot:\nHello from Strata-compiled PE64!\nHello from Strata-compiled PE64!\nexit=7\n"
    );
}

#[test]
fn test_labeled_loops_break_continue_and_defer() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

up fn main() -> i64 {
    // Verify char literals still lex cleanly alongside labels
    let ch = 'x'
    assert(ch == 120)

    // 1. Labeled `break 'outer` + LIFO defer unwinding across nested loops
    var found_i: i64 = -1
    var found_j: i64 = -1
    var defer_count: i64 = 0
    'outer: loop i in 0..5 {
        defer defer_count += 10
        loop j in 0..5 {
            defer defer_count += 1
            if i == 2 && j == 3 {
                found_i = i
                found_j = j
                break 'outer
            }
        }
    }
    assert(found_i == 2 && found_j == 3)
    // i=0: 5 inner (+5) + 1 outer (+10) = 15
    // i=1: 5 inner (+5) + 1 outer (+10) = 15
    // i=2: j=0,1,2,3 (+4) + outer defer (+10) = 14 -> total = 44
    assert(defer_count == 44)

    // 2. Labeled `continue 'rows`
    var sum: i64 = 0
    'rows: loop r in 0..4 {
        loop c in 0..4 {
            if c == 2 {
                continue 'rows
            }
            sum += 1
        }
    }
    // 4 rows * 2 iterations (c=0, c=1) = 8
    assert(sum == 8)

    io.print_i64(found_i * 10 + found_j)
    io.print(",")
    io.print_i64(defer_count)
    io.print(",")
    io.println_i64(sum)
    return 0
}
"#;

    // Formatter round-trip check
    let fmt1 = strata::fmt::format_source(src, "labeled.str").expect("format1");
    let fmt2 = strata::fmt::format_source(&fmt1, "labeled.str").expect("format2");
    assert_eq!(fmt1, fmt2);
    assert!(fmt1.contains("'outer: loop"));
    assert!(fmt1.contains("break 'outer"));
    assert!(fmt1.contains("continue 'rows"));

    let (code, stdout) = compile_and_run_snippet("test_labeled_loops", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "23,44,8\n");

    // Verify unknown loop label is rejected cleanly
    let bad_dir = std::env::temp_dir().join(format!("strata_bad_lbl_{}", std::process::id()));
    fs::create_dir_all(&bad_dir).unwrap();
    let bad_path = bad_dir.join("main.str");
    fs::write(
        &bad_path,
        "up fn main() -> i64 {\n    'a: loop {\n        break 'nope\n    }\n    return 0\n}\n",
    )
    .unwrap();
    let err = compile_file(&bad_path, Some(std_dir()))
        .err()
        .expect("expected unknown loop label error");
    let _ = fs::remove_dir_all(&bad_dir);
    assert!(
        err.message.contains("unknown loop label 'nope'"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn test_example_self_extern_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_extern_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Dynamic IAT linked 4 kernel32 imports -> exit code 80\n");
}

#[test]
fn test_win64_seh_unwind_pdata_and_stack_backtrace() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"use std.io

extern "kernel32.dll" fn RtlCaptureStackBackTrace(
    frames_to_skip: u32,
    frames_to_capture: u32,
    backtrace: *u64,
    hash: ?*u32,
) -> u16

fn capture_bt(seed: i64) -> i64 {
    if seed < 0 {
        return 0
    }
    var frames: [16]u64 = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    let n = RtlCaptureStackBackTrace(0, 16, &frames[0], null) as i64
    // Verify Windows SEH unwinder walked through capture_bt -> level2 -> level1 -> main -> _start
    assert(n >= 4)
    assert(frames[0] != 0 && frames[1] != 0 && frames[2] != 0 && frames[3] != 0)
    return n
}

fn level2(x: i64) -> i64 {
    if x < 0 {
        return 0
    }
    let r = capture_bt(x + 1)
    return r + 100
}

fn level1(x: i64) -> i64 {
    if x < 0 {
        return 0
    }
    let r = level2(x + 1)
    return r + 1000
}

up fn main() -> i64 {
    let total = level1(1)
    assert(total >= 1104)
    io.println("seh_unwind_ok")
    return 0
}
"#;

    // 1. Inspect PE32+ Exception Directory [3] (at PE opt + 112 + 3 * 8)
    let dir = std::env::temp_dir().join(format!("strata_seh_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = compile_file(&path, Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);

    let exe = &out.link.exe_bytes;
    let pe_off = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
    let exc_dd_off = pe_off + 24 + 112 + 3 * 8;
    let pdata_rva = u32::from_le_bytes(exe[exc_dd_off..exc_dd_off + 4].try_into().unwrap());
    let pdata_size = u32::from_le_bytes(exe[exc_dd_off + 4..exc_dd_off + 8].try_into().unwrap());
    assert!(pdata_rva >= out.link.rdata_rva, "expected .pdata inside .rdata");
    assert!(
        pdata_size >= 48 && pdata_size % 12 == 0,
        "expected >= 4 RUNTIME_FUNCTION entries (48+ bytes), got {pdata_size}"
    );

    // 2. Run live on Windows and verify RtlCaptureStackBackTrace walks our frames!
    let (code, stdout) = compile_and_run_snippet("test_win64_seh_unwind", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "seh_unwind_ok\n");
}

#[test]
fn test_match_range_patterns() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

fn classify_char(c: u8) -> i64 {
    return match c {
        '0'..='9' => 1
        'a'..='z' | 'A'..='Z' | '_' => 2
        ' ' | '\t' | '\n' => 3
        _ => 0
    }
}

fn bucket(n: i64) -> i64 {
    var out: i64 = 0
    match n {
        -10..=-1 => out = -1
        0 => out = 0
        1..=100 => out = 1
        _ => out = 2
    }
    return out
}

up fn main() -> i64 {
    assert(classify_char('0') == 1 && classify_char('5') == 1 && classify_char('9') == 1)
    assert(classify_char('a') == 2 && classify_char('Z') == 2 && classify_char('_') == 2)
    assert(classify_char(' ') == 3 && classify_char('\n') == 3)
    assert(classify_char('!') == 0)

    assert(bucket(-10) == -1 && bucket(-1) == -1)
    assert(bucket(0) == 0)
    assert(bucket(1) == 1 && bucket(100) == 1)
    assert(bucket(-11) == 2 && bucket(101) == 2)

    io.println("match_range_ok")
    return 0
}
"#;

    let fmt1 = strata::fmt::format_source(src, "range_pat.str").expect("format1");
    let fmt2 = strata::fmt::format_source(&fmt1, "range_pat.str").expect("format2");
    assert_eq!(fmt1, fmt2);
    assert!(fmt1.contains("..="));

    let (code, stdout) = compile_and_run_snippet("test_match_range_patterns", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "match_range_ok\n");

    // Verify inverted range pattern is rejected cleanly
    let bad_dir = std::env::temp_dir().join(format!("strata_bad_range_{}", std::process::id()));
    fs::create_dir_all(&bad_dir).unwrap();
    let bad_path = bad_dir.join("main.str");
    fs::write(
        &bad_path,
        "up fn main() -> i64 {\n    let x: i64 = 5\n    return match x {\n        10..=5 => 1\n        _ => 0\n    }\n}\n",
    )
    .unwrap();
    let err = compile_file(&bad_path, Some(std_dir()))
        .err()
        .expect("expected invalid range pattern error");
    let _ = fs::remove_dir_all(&bad_dir);
    assert!(
        err.message.contains("invalid range pattern"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn test_example_self_multi_dll_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_multi_dll_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Multi-DLL linker bound 2 DLLs (3 symbols) -> exit code 86\n"
    );
}

#[test]
fn test_match_guard_clauses() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

type Val =
    | Num(i64)
    | Empty

fn classify_val(v: Val) -> i64 {
    return match v {
        Val.Num(n) if n > 100 => 3
        Val.Num(n) if n > 0 => 2
        Val.Num(n) => 1
        Val.Empty => 0
    }
}

fn describe_num(x: i64, boost: bool) -> i64 {
    var out: i64 = 0
    match x {
        1..=10 if x % 2 == 0 => out = 10
        1..=10 => out = 20
        _ if boost => out = 30
        _ => out = 40
    }
    return out
}

up fn main() -> i64 {
    assert(classify_val(Val.Num(250)) == 3)
    assert(classify_val(Val.Num(42)) == 2)
    assert(classify_val(Val.Num(-5)) == 1)
    assert(classify_val(Val.Empty) == 0)

    assert(describe_num(4, false) == 10)
    assert(describe_num(5, false) == 20)
    assert(describe_num(99, true) == 30)
    assert(describe_num(99, false) == 40)

    io.println("match_guards_ok")
    return 0
}
"#;

    let fmt1 = strata::fmt::format_source(src, "guards.str").expect("format1");
    let fmt2 = strata::fmt::format_source(&fmt1, "guards.str").expect("format2");
    assert_eq!(fmt1, fmt2);
    assert!(fmt1.contains("Val.Num(n) if n > 100 =>"));

    let (code, stdout) = compile_and_run_snippet("test_match_guard_clauses", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "match_guards_ok\n");

    // Verify guarded wildcard alone does NOT satisfy exhaustiveness
    let bad_dir = std::env::temp_dir().join(format!("strata_bad_guard_{}", std::process::id()));
    fs::create_dir_all(&bad_dir).unwrap();
    let bad_path = bad_dir.join("main.str");
    fs::write(
        &bad_path,
        "up fn main() -> i64 {\n    let x: i64 = 5\n    return match x {\n        _ if x > 0 => 1\n    }\n}\n",
    )
    .unwrap();
    let err = compile_file(&bad_path, Some(std_dir()))
        .err()
        .expect("expected non-exhaustive match error when only arm is guarded");
    let _ = fs::remove_dir_all(&bad_dir);
    assert!(
        err.message.contains("exhaustive"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn test_strata_inspect_pe64_exe_and_dll() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // 1. Inspect a freshly compiled Strata PE32+ EXE (with SEH .pdata, ASLR .reloc, kernel32 imports)
    let out = compile_file(&repo_root().join("examples/hello.str"), Some(std_dir())).expect("compile");
    let report = strata::inspect::inspect_pe64(&out.link.exe_bytes).expect("inspect exe");
    assert!(!report.is_dll);
    assert_eq!(report.machine, 0x8664);
    assert_eq!(report.subsystem, 3);
    assert_eq!(report.dll_characteristics, 0x8160);
    assert_eq!(report.sections.len(), 4);
    assert!(report.pdata_functions >= 2);
    assert!(
        report
            .imports
            .iter()
            .any(|(dll, syms)| dll.eq_ignore_ascii_case("kernel32.dll")
                && syms.iter().any(|s| s == "ExitProcess"))
    );

    let text = strata::inspect::format_report(&report, "hello.exe");
    assert!(text.contains("PE32+ EXE"));
    assert!(text.contains("HIGH_ENTROPY_VA"));
    assert!(text.contains("RUNTIME_FUNCTION"));
    assert!(text.contains("kernel32.dll"));

    // 2. Inspect a freshly compiled Strata PE32+ DLL (with exports)
    let dll_out = strata::compile_dll(
        &repo_root().join("examples/mathlib.str"),
        "mathlib.dll",
        Some(std_dir()),
    )
    .expect("dll");
    let dll_rep = strata::inspect::inspect_pe64(&dll_out.link.exe_bytes).expect("inspect dll");
    assert!(dll_rep.is_dll);
    assert!(dll_rep.exports.iter().any(|(name, _)| name == "add_squares"));
    assert!(dll_rep.exports.iter().any(|(name, _)| name == "factorial"));
    let dll_text = strata::inspect::format_report(&dll_rep, "mathlib.dll");
    assert!(dll_text.contains("PE32+ DLL"));
    assert!(dll_text.contains("Exports"));
    assert!(dll_text.contains("add_squares"));
}

#[test]
fn test_example_self_struct_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_struct_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Self-struct compiler emitted ")
            && stdout.ends_with(" bytes x86_64 -> exit code 92\n"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn test_const_expr_array_lengths() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

let ROWS: i64 = 3
let COLS: i64 = 4
let SHIFT: i64 = 5

type Header = {
    a: u64,
    b: u64,
}

type Packet = {
    grid: [ROWS * COLS]i64,
    mask: [1 << SHIFT]u8,
    raw_hdr: [sizeof(Header) + 4]u8,
}

up fn main() -> i64 {
    assert(sizeof([ROWS * 2 + 1]u8) == 7)
    assert(sizeof([ROWS * COLS]i64) == 96)
    assert(sizeof([1 << SHIFT]u8) == 32)
    assert(sizeof([sizeof(Header) + 4]u8) == 20)

    var buf: [ROWS * 2 + 1]i64 = [1, 2, 3, 4, 5, 6, 7]
    var sum: i64 = 0
    loop x in buf[0..buf.len] {
        sum += x
    }
    assert(sum == 28)

    io.print_i64(sizeof(Packet) as i64)
    io.print(",")
    io.println_i64(sum)
    return 0
}
"#;

    let fmt1 = strata::fmt::format_source(src, "const_arr.str").expect("format1");
    let fmt2 = strata::fmt::format_source(&fmt1, "const_arr.str").expect("format2");
    assert_eq!(fmt1, fmt2);
    assert!(fmt1.contains("[ROWS * COLS]i64"));

    let (code, stdout) = compile_and_run_snippet("test_const_expr_array_lengths", src);
    assert_eq!(code, 0);
    // Packet: grid(96) + mask(32) + raw_hdr(20) + 4 pad -> 152
    assert_eq!(stdout, "152,28\n");
}

#[test]
fn test_example_self_dag_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_dag_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "DAG order: base -> mid -> app -> exit code 98\n");
}

#[test]
fn test_std_dynlib() {
    // Kept in Rust: it builds a DLL and a program that loads it, two outputs of the compiler.
    // Compile examples/mathlib.str into a native Windows DLL first, then load & call it via std.dynlib!
    let dll_out = strata::compile_dll(
        &repo_root().join("examples/mathlib.str"),
        "dynmath.dll",
        Some(std_dir()),
    )
    .expect("compile mathlib.str DLL");
    let dll_path = std::env::temp_dir().join("strata_test_dynmath.dll");
    std::fs::write(&dll_path, &dll_out.link.exe_bytes).expect("write dynmath.dll");
    let dll_path_escaped = dll_path.to_string_lossy().replace('\\', "\\\\");

    let src = format!(
        r#"use std.dynlib
use std.env
use std.io

up fn main() -> i64 {{
    // 1. Load kernel32.dll dynamically and invoke GetCurrentProcessId
    var k32 = dynlib.open("kernel32.dll") catch {{ return 1 }}
    assert(k32.is_open())
    let p_pid = k32.sym("GetCurrentProcessId") catch {{ return 2 }}
    let get_pid = p_pid as fn() -> u32
    assert(get_pid() == env.pid())
    assert(k32.has_sym("ExitProcess"))
    assert(!k32.has_sym("NoSuchWin32Export_XYZ"))
    k32.close()
    assert(!k32.is_open())
    // Double-close is safe, and sym on closed handle returns ClosedHandle
    k32.close()
    var closed_ok = false
    let _: ?*u8 = k32.sym("ExitProcess") catch |e| {{
        if e == dynlib.DynErr.ClosedHandle {{ closed_ok = true }}
        null
    }}
    assert(closed_ok)

    // 2. Borrow already-loaded kernel32.dll & self_module
    var borrowed = dynlib.open_loaded("kernel32.dll") catch {{ return 3 }}
    assert(borrowed.is_open())
    borrowed.close()
    let me = dynlib.self_module() catch {{ return 4 }}
    assert(me.is_open())

    // 3. Load and invoke our own Strata-compiled native DLL!
    var mlib = dynlib.open("{dll_path_escaped}") catch {{ return 5 }}
    defer mlib.close()
    let p_add = mlib.sym("add_squares") catch {{ return 6 }}
    let p_fac = mlib.sym("factorial") catch {{ return 7 }}
    let add_sq = p_add as fn(i64, i64) -> i64
    let fac = p_fac as fn(i64) -> i64
    assert(add_sq(3, 4) == 25)
    assert(add_sq(5, 12) == 169)
    assert(fac(6) == 720)

    // 4. Error handling
    var err_count: i64 = 0
    let _ = dynlib.open("") catch |e| {{
        if e == dynlib.DynErr.EmptyName {{ err_count += 1 }}
        dynlib.DynLib {{ handle: null, owned: false }}
    }}
    let _ = dynlib.open("nonexistent_strata_lib_999.dll") catch |e| {{
        if e == dynlib.DynErr.LoadFailed {{ err_count += 1 }}
        dynlib.DynLib {{ handle: null, owned: false }}
    }}
    let _: ?*u8 = mlib.sym("missing_export") catch |e| {{
        if e == dynlib.DynErr.SymbolNotFound {{ err_count += 1 }}
        null
    }}
    assert(err_count == 3)

    io.println("dynlib_ok")
    return 0
}}
"#
    );

    let (code, stdout) = compile_and_run_snippet("test_std_dynlib", &src);
    let _ = std::fs::remove_file(&dll_path);
    assert_eq!(code, 0);
    assert_eq!(stdout, "dynlib_ok\n");
}

#[test]
fn test_cli_version_flag() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    let exe = env!("CARGO_BIN_EXE_strata");
    let out = std::process::Command::new(exe)
        .arg("--version")
        .output()
        .expect("run strata --version");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), format!("strata {}", env!("CARGO_PKG_VERSION")));
    assert_eq!(env!("CARGO_PKG_VERSION"), "1.8.5");
}

#[test]
fn test_cfg_jump_threading_and_block_compaction() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"use std.io

fn folded_cfg(x: i64) -> i64 {
    var r = x
    if true {
        r = r + 10
    } else {
        r = r + 999
    }
    if x > 5 {
    } else {
    }
    if false {
        return -1
    }
    return r * 2
}

up fn main() -> i64 {
    let a = folded_cfg(3)
    let b = folded_cfg(10)
    assert(a == 26 && b == 40)
    io.println("cfg_opt_ok")
    return 0
}
"#;

    // 1. Inspect optimized IR directly: `folded_cfg` should collapse to 1 single basic block!
    let tmp = std::env::temp_dir().join("strata_test_cfg_opt.str");
    std::fs::write(&tmp, src).expect("write tmp");
    let build = strata::compile_file(&tmp, Some(std_dir())).expect("compile cfg opt");
    let _ = std::fs::remove_file(&tmp);

    // Note: `folded_cfg` may even be inlined into `main`, so check either `folded_cfg` if present
    // or verify `main` itself has no empty trampoline blocks. Let's also test a non-inlined multi-stmt fn.
    if let Some(f) = build.ir.functions.iter().find(|f| f.name == "folded_cfg") {
        assert_eq!(
            f.blocks.len(),
            1,
            "expected folded_cfg to collapse into 1 block, got {}:\n{}",
            f.blocks.len(),
            build.ir.dump()
        );
    }

    // 2. Compile as a DLL so `up fn big_folded` is exported and not tree-shaken away;
    // verify all constant & degenerate branches collapse into 1 single basic block!
    let src_noinline = r#"up fn big_folded(x: i64) -> i64 {
    var a = x + 1
    var b = a * 2
    var c = b + 3
    var d = c - 4
    var e = d + 5
    var f = e * 3
    if true {
        f = f + 7
    } else {
        f = f + 1000
    }
    if x == 42 {
    } else {
    }
    if false {
        return 0
    }
    return f + a + b + c + d + e
}
"#;
    let tmp2 = std::env::temp_dir().join("strata_test_cfg_opt2.str");
    std::fs::write(&tmp2, src_noinline).expect("write tmp2");
    let build2 = strata::compile_dll(&tmp2, "cfgtest.dll", Some(std_dir())).expect("compile cfg opt2");
    let _ = std::fs::remove_file(&tmp2);

    let bf = build2
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("big_folded"))
        .expect("big_folded present in IR");
    assert_eq!(
        bf.blocks.len(),
        1,
        "expected big_folded to collapse to 1 block after jump threading & compaction, got {}:\n{}",
        bf.blocks.len(),
        build2.ir.dump()
    );

    // 3. Execute natively on Windows
    let (code, stdout) = compile_and_run_snippet("test_cfg_opt_run", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "cfg_opt_ok\n");
}

#[test]
fn test_example_self_stage2_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_stage2_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Stage-2 DAG: geom -> sysio -> app | exit=104\n");
}

#[test]
fn test_example_self_cli_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_cli_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Disk Stage-2: 3 files -> PE64 (3584B) -> exit=110\n");
}

#[test]
fn test_example_self_loop_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_loop_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Glob+Trie Stage-2: 2 modules -> exit=116\n");
}

#[test]
fn test_example_self_manifest_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_manifest_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Manifest Stage-2: demo_stage2 v1.2.0 (2 mods) -> exit=122\n");
}

#[test]
fn test_example_self_dll_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_dll_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Stage-2 DLL (2048B, 3 exports): square_sum(3,4)=25, add_mul(10,22)=128, answer()=128\n"
    );
}

#[test]
fn test_scientific_notation_float_literals() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

up fn main() -> i64 {
    let a = 1.5e-9
    let b = 2e6
    let c = 3.14E+2
    let d = 1_500.5e-3
    let e = 1e0
    assert(a > 1.4e-9 && a < 1.6e-9)
    assert(b == 2000000.0)
    assert(c > 313.99 && c < 314.01)
    assert(d > 1.5004 && d < 1.5006)
    assert(e == 1.0)
    assert(a * 1e9 > 1.49 && a * 1e9 < 1.51)
    io.println("sci_float_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_sci_floats", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "sci_float_ok\n");

    // Formatter idempotence
    let formatted1 = strata::fmt::format_source(src, "sci.str").expect("format 1");
    let formatted2 = strata::fmt::format_source(&formatted1, "sci.str").expect("format 2");
    assert_eq!(formatted1, formatted2);

    // Invalid exponent rejected cleanly
    let bad = "up fn main() -> i64 {\n    let x = 1.5e+\n    return 0\n}\n";
    let tmp = std::env::temp_dir().join("strata_bad_sci.str");
    std::fs::write(&tmp, bad).expect("write bad");
    let err = strata::compile_file(&tmp, Some(std_dir()))
        .err()
        .expect("should reject missing exponent digits");
    let _ = std::fs::remove_file(&tmp);
    assert!(
        err.message.contains("exponent"),
        "expected exponent error, got: {}",
        err.message
    );
}

#[test]
fn test_example_self_jit() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_jit.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Stage-2 W^X JIT: fib(10)=55, sum_squares(1..5)=55, combine=134\n"
    );
}

#[test]
fn test_octal_integer_literals() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

up fn main() -> i64 {
    let a: i64 = 0o755
    let b: i64 = 0O644
    let c: i64 = 0o0
    let d: i64 = 0o1_000
    let e: i64 = 0o777_777
    assert(a == 493)
    assert(b == 420)
    assert(c == 0)
    assert(d == 512)
    assert(e == 262143)
    assert((a & 0o700) == 0o700)
    assert((b | 0o111) == 0o755)
    io.println("octal_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_octal_literals", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "octal_ok\n");

    // Formatter idempotence
    let formatted1 = strata::fmt::format_source(src, "test_octal.str").expect("fmt1");
    let formatted2 = strata::fmt::format_source(&formatted1, "test_octal.str").expect("fmt2");
    assert_eq!(formatted1, formatted2);

    // Diagnostics on malformed octal literals
    let err_empty = strata::fmt::format_source("up fn main() -> i64 { return 0o }\n", "bad1.str")
        .expect_err("0o without digits must fail");
    assert!(
        err_empty.message.contains("expected octal digits after 0o"),
        "unexpected error: {}",
        err_empty.message
    );

    let err_digit8 = strata::fmt::format_source("up fn main() -> i64 { return 0o78 }\n", "bad2.str")
        .expect_err("0o78 must fail");
    assert!(
        err_digit8.message.contains("invalid octal digit"),
        "unexpected error: {}",
        err_digit8.message
    );

    let err_digit9 = strata::fmt::format_source("up fn main() -> i64 { return 0O19 }\n", "bad3.str")
        .expect_err("0O19 must fail");
    assert!(
        err_digit9.message.contains("invalid octal digit"),
        "unexpected error: {}",
        err_digit9.message
    );
}

#[test]
fn test_example_self_jit_callback() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_jit_callback.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Stage-2 W^X JIT Bridge: cubes=100, weighted=155, twice=311, anon=38\n"
    );
}

#[test]
fn test_array_repeat_initializers() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

let N: i64 = 8

type Pt = {
    x: i64,
    y: i64,
}

var eval_count: i64 = 0

fn make_val() -> i64 {
    eval_count += 1
    return 77
}

up fn main() -> i64 {
    // 1. Zero-fill fast path
    var zeros: [256]u8 = [0; 256]
    assert(zeros[0] == 0 && zeros[127] == 0 && zeros[255] == 0)

    // 2. Non-zero scalar repeat & const-expression count
    var neg: [64]i64 = [-1; 64]
    assert(neg[0] == -1 && neg[63] == -1)

    var arr: [N * 2]i64 = [42; N * 2]
    assert(arr[0] == 42 && arr[15] == 42)

    // 3. Float repeat
    var fs: [16]f64 = [3.5; 16]
    assert(fs[0] == 3.5 && fs[15] == 3.5)

    // 4. Struct aggregate repeat
    var pts: [10]Pt = [Pt { x: 7, y: 9 }; 10]
    assert(pts[0].x == 7 && pts[0].y == 9 && pts[9].x == 7 && pts[9].y == 9)

    // 5. Repeat expression evaluated exactly once
    var once: [5]i64 = [make_val(); 5]
    assert(eval_count == 1 && once[0] == 77 && once[4] == 77)

    io.println("array_repeat_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_array_repeat", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "array_repeat_ok\n");

    // Formatter idempotence
    let f1 = strata::fmt::format_source(src, "repeat.str").expect("fmt1");
    let f2 = strata::fmt::format_source(&f1, "repeat.str").expect("fmt2");
    assert_eq!(f1, f2);
    assert!(f1.contains("[0; 256]"));
    assert!(f1.contains("[42; N * 2]"));

    // Non-positive repeat count rejected
    let tmp = std::env::temp_dir().join("strata_bad_repeat_zero.str");
    std::fs::write(&tmp, "up fn main() -> i64 {\n    var a: [1]i64 = [0; 0]\n    return a[0]\n}\n").unwrap();
    let err = strata::compile_file(&tmp, Some(std_dir()))
        .err()
        .expect("zero repeat must fail");
    let _ = std::fs::remove_file(&tmp);
    assert!(
        err.message.contains("array repeat length must be positive"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn test_variadic_extern_calls() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io
use std.str

extern "user32.dll" fn wsprintfA(out: ^u8, fmt: ^u8, ...) -> i32

up fn main() -> i64 {
    var buf: [128]u8 = [0; 128]
    // 3 args (all in registers: RCX, RDX, R8, R9)
    let n1 = wsprintfA(^buf[0], "val=%d".ptr, 42 as i32)
    assert(n1 == 6)
    assert(str.eq(buf[0..6], "val=42"))

    // 6 args (spills onto Win64 stack slots [rsp+32], [rsp+40])
    let n2 = wsprintfA(
        ^buf[0],
        "%s:%d+%d=%d".ptr,
        "sum".ptr,
        10 as i32,
        25 as i32,
        35 as i32,
    )
    assert(n2 == 12)
    assert(str.eq(buf[0..12], "sum:10+25=35"))

    io.println("variadic_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_variadic_extern", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "variadic_ok\n");

    // Formatter idempotence preserves `...`
    let f1 = strata::fmt::format_source(src, "varargs.str").expect("fmt1");
    let f2 = strata::fmt::format_source(&f1, "varargs.str").expect("fmt2");
    assert_eq!(f1, f2);
    assert!(f1.contains("wsprintfA(out: ^u8, fmt: ^u8, ...) -> i32"));
}

#[test]
fn test_win64_byval_aggregate_extern_abi() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "test_win64_byval_agg",
        r#"use std.io

type POINT = {
    x: i32,
    y: i32,
}

type RECT = {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

type COORD = {
    x: i16,
    y: i16,
}

// 8-byte struct passed by value in RDX on Win64
extern "user32.dll" fn PtInRect(lprc: *RECT, pt: POINT) -> i32
// 4-byte struct returned by value in EAX/RAX on Win64
extern "kernel32.dll" fn GetLargestConsoleWindowSize(h: ?*u8) -> COORD

up fn main() -> i64 {
    var rc = RECT { left: 10, top: 20, right: 100, bottom: 200 }

    let inside = PtInRect(&rc, POINT { x: 50, y: 100 })
    let outside_x = PtInRect(&rc, POINT { x: 105, y: 100 })
    let outside_y = PtInRect(&rc, POINT { x: 50, y: 5 })
    assert(inside != 0)
    assert(outside_x == 0)
    assert(outside_y == 0)

    // Invalid handle returns COORD { x: 0, y: 0 } cleanly in EAX/RAX
    let c = GetLargestConsoleWindowSize(null)
    assert(c.x == 0 && c.y == 0)

    io.println("byval_agg_ok")
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "byval_agg_ok\n");
}

#[test]
fn test_forward_pointer_and_callback_types() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let (code, stdout) = compile_and_run_snippet(
        "test_fwd_ptr_types",
        r#"use std.io

// 1. Mutually recursive pointer structs
type NodeA = {
    val: i64,
    next: ?*NodeB = null,
}

type NodeB = {
    val: i64,
    prev: ?*NodeA = null,
}

// 2. Callback type alias referencing a forward struct behind a pointer
type Callback = fn(*Ctx, i64) -> i64

type Ctx = {
    scale: i64,
    cb: Callback,
}

fn apply_scale(c: *Ctx, x: i64) -> i64 {
    return c.scale * x
}

up fn main() -> i64 {
    var a = NodeA { val: 11 }
    var b = NodeB { val: 22 }
    a.next = &b
    b.prev = &a
    let an = a.next
    let bp = b.prev
    assert(an != null && bp != null)
    assert(an.val == 22)
    assert(bp.val == 11)
    let back = an.prev
    let fwd = bp.next
    assert(back != null && back.val == 11)
    assert(fwd != null && fwd.val == 22)

    var ctx = Ctx { scale: 6, cb: apply_scale }
    assert(ctx.cb(&ctx, 7) == 42)

    io.println("fwd_ptr_ok")
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "fwd_ptr_ok\n");

    // 3. Embedding a forward-declared type BY VALUE must still be rejected
    let tmp = std::env::temp_dir().join("strata_bad_fwd_byval.str");
    std::fs::write(
        &tmp,
        "type BadA = {\n    b: BadB,\n}\ntype BadB = {\n    x: i64,\n}\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let err = strata::compile_file(&tmp, Some(std_dir()))
        .err()
        .expect("by-value forward type must fail");
    let _ = std::fs::remove_file(&tmp);
    assert!(
        err.message.contains("cannot embed forward-declared type 'BadB' by value"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn test_f32_primitive_and_sse2_codegen() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "test_f32_primitive",
        r#"use std.io

let G_SCALE: f32 = 2.5

type Vec2f = {
    x: f32 = 0.0,
    y: f32 = 0.0,
}

fn fma5(a: f32, b: f32, c: f32, d: f32, e: f32) -> f32 {
    return a * b + c - d + e
}

up fn main() -> i64 {
    // 1. Exact 4-byte layout (matches Win32 D2D_POINT_2F / FLOAT)
    assert(sizeof(f32) == 4 && alignof(f32) == 4)
    assert(sizeof(Vec2f) == 8 && offsetof(Vec2f, y) == 4)

    // 2. Arithmetic, negation, comparisons
    var a: f32 = 1.5
    var b: f32 = 2.25
    let sum: f32 = a + b
    let diff: f32 = b - a
    let prod: f32 = a * G_SCALE
    let quot: f32 = prod / 1.5
    let neg: f32 = -a
    assert(sum == 3.75)
    assert(diff == 0.75)
    assert(prod == 3.75)
    assert(quot == 2.5)
    assert(neg == -1.5)
    assert(a < b && b > a && a <= 1.5 && b >= 2.25 && a != b)

    // 3. Casts: f32 <-> f64, i64 <-> f32
    let d64: f64 = prod as f64
    assert(d64 == 3.75)
    let back32: f32 = (7.5 as f64) as f32
    assert(back32 == 7.5)
    let from_int: f32 = 12 as f32
    let to_int: i64 = (from_int * 2.5) as i64
    assert(to_int == 30)

    // 4. Struct fields, arrays, and 5-arg Win64 XMM + stack ABI
    var v = Vec2f { x: 3.0, y: 4.0 }
    let len2: f32 = v.x * v.x + v.y * v.y
    assert(len2 == 25.0)

    var arr: [8]f32 = [1.25; 8]
    assert(arr[0] == 1.25 && arr[7] == 1.25)

    let r = fma5(2.0, 3.0, 4.0, 1.5, 0.5)
    assert(r == 9.0)

    io.println("f32_ok")
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "f32_ok\n");
}

#[test]
fn test_example_self_repl() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_file(&repo_root().join("examples/self_repl.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Stage-2 W^X JIT REPL: sq(7)=49, hypot2(3,4)=25, fact(6)+hypot2(5,12)=889\n"
    );
}

#[test]
fn test_multiblock_function_inlining() {
    // Kept in Rust: it checks the IR and the optimizer directly.
    let src = r#"use std.io

fn my_min(a: i64, b: i64) -> i64 {
    if a < b {
        return a
    }
    return b
}

fn my_clamp(x: i64, lo: i64, hi: i64) -> i64 {
    if x < lo {
        return lo
    }
    if x > hi {
        return hi
    }
    return x
}

up fn compute_clamped(x: i64, y: i64) -> i64 {
    return my_clamp(my_min(x, y), 10, 50)
}

up fn main() -> i64 {
    assert(compute_clamped(5, 20) == 10)
    assert(compute_clamped(30, 25) == 25)
    assert(compute_clamped(80, 90) == 50)
    assert(compute_clamped(-100, -5) == 10)
    io.println("multiblock_inline_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_multiblock_inline", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "multiblock_inline_ok\n");

    // Verify IR of `compute_clamped` has 0 remaining internal Call instructions!
    let tmp = std::env::temp_dir().join("strata_mb_inline_ir.str");
    std::fs::write(&tmp, src).unwrap();
    let out = strata::compile_dll(&tmp, "mb_inline.dll", Some(std_dir())).expect("compile_dll");
    let _ = std::fs::remove_file(&tmp);
    let f = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("compute_clamped"))
        .expect("compute_clamped in IR");
    let call_count: usize = f
        .blocks
        .iter()
        .flat_map(|b| b.instrs.iter())
        .filter(|i| matches!(i, strata::ir::Instr::Call { .. }))
        .count();
    assert_eq!(
        call_count, 0,
        "expected my_min and my_clamp to be completely inlined into compute_clamped"
    );
}

#[test]
fn test_debug_bounds_checking() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let run_debug = |name: &str, src: &str| -> (i32, String, String) {
        let dir = std::env::temp_dir().join(format!("strata_dbg_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src_path = dir.join("main.str");
        let exe_path = dir.join("main.exe");
        fs::write(&src_path, src).unwrap();
        let out = strata::compile_file_debug(&src_path, Some(std_dir())).expect("compile_file_debug");
        fs::write(&exe_path, &out.link.exe_bytes).unwrap();
        let res = std::process::Command::new(&exe_path).output().unwrap();
        let _ = fs::remove_dir_all(&dir);
        (
            res.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&res.stdout).to_string(),
            String::from_utf8_lossy(&res.stderr).to_string(),
        )
    };

    // 1. Valid in-bounds array & slice indexing passes
    let (c1, out1, err1) = run_debug(
        "ok",
        r#"use std.io
up fn main() -> i64 {
    var arr: [4]i64 = [10, 20, 30, 40]
    let s: []i64 = arr[1..4]
    assert(arr[0] == 10 && arr[3] == 40)
    assert(s[0] == 20 && s[2] == 40)
    io.println("bounds_ok")
    return 0
}
"#,
    );
    assert_eq!(c1, 0, "stderr: {err1}");
    assert_eq!(out1, "bounds_ok\n");

    // 2. Out-of-bounds array access traps with diagnostic
    let (c2, _, err2) = run_debug(
        "oob_arr",
        r#"up fn main() -> i64 {
    var arr: [4]i64 = [10, 20, 30, 40]
    var i: i64 = 4
    return arr[i]
}
"#,
    );
    assert_eq!(c2, 1);
    assert!(err2.contains("bounds check failed"), "stderr: {err2}");
    assert!(err2.contains("array bounds"), "stderr: {err2}");

    // 3. Negative slice index traps with diagnostic
    let (c3, _, err3) = run_debug(
        "neg_slice",
        r#"up fn main() -> i64 {
    var arr: [4]i64 = [10, 20, 30, 40]
    let s: []i64 = arr[0..4]
    var i: i64 = -1
    return s[i]
}
"#,
    );
    assert_eq!(c3, 1);
    assert!(err3.contains("bounds check failed"), "stderr: {err3}");
    assert!(err3.contains("slice bounds"), "stderr: {err3}");
}

#[test]
fn test_strata_lsp_server() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;

    fn frame(json: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{}", json.len(), json).into_bytes()
    }

    let mut input = Vec::new();
    // 1. initialize
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    ));
    // 2. didOpen with a syntax error
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///test.str","languageId":"strata","version":1,"text":"up fn broken( {\n"}}}"#,
    ));
    // 3. didChange fixing the document
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///test.str","version":2},"contentChanges":[{"text":"type Point = { x: i64, y: i64 }\nsnode group { fn zero() -> i64 { return 0 } }\nup fn main() -> i64 { return zero() }\n"}]}}"#,
    ));
    // 4. documentSymbol request
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///test.str"}}}"#,
    ));
    // 5. shutdown + exit
    input.extend(frame(r#"{"jsonrpc":"2.0","id":3,"method":"shutdown","params":null}"#));
    input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

    let mut reader = Cursor::new(input);
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");

    // Parse all outgoing LSP messages
    let mut out_reader = Cursor::new(out_bytes);
    let mut messages = Vec::new();
    while let Some(msg) = strata::lsp::read_lsp_message(&mut out_reader).expect("read_lsp") {
        messages.push(msg);
    }

    // The syntax error is shown as the edit makes it, before the replies that follow; the
    // fixed document's check comes after a pause, which `shutdown` cuts short, so it is shown
    // only if it was done first, and then has nothing to show.
    let (diagnostics, messages): (Vec<_>, Vec<_>) = messages.into_iter().partition(|m| m.contains("publishDiagnostics"));
    assert_eq!(messages.len(), 3, "expected 3 replies: {:?}", messages);
    assert!(diagnostics[0].contains("\"severity\":1"), "{diagnostics:?}");
    assert!(diagnostics[1..].iter().all(|d| d.contains("\"diagnostics\":[]")), "{diagnostics:?}");
    assert!(messages[0].contains("\"strata-lsp\"") && messages[0].contains("\"documentSymbolProvider\":true"));
    assert!(messages[1].contains("\"name\":\"Point\"") && messages[1].contains("\"name\":\"main\""));
    assert!(messages[1].contains("\"name\":\"group\"") && messages[1].contains("\"children\":[{\"name\":\"zero\""));
    assert!(messages[2].contains("\"id\":3") && messages[2].contains("\"result\":null"));
}

#[test]
fn test_example_self_typed_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_typed_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Stage-2 Typed Compiler: type_err_caught=1, exit=68\n");
}

#[test]
fn test_comptime_struct_field_reflection() {
    // Kept in Rust: it checks the formatter on source text. A record's fields are read from its
    // description (M345 retired `field_count`, `field_name`, `field_offset` and `field_size`),
    // when compiling too: in array lengths, and through a constant index.
    let src = r#"use std.io
use std.str

type Config = {
    flag: u8,
    port: i64,
    ratio: f32,
}

type PackedHdr = packed {
    tag: u8,
    len: i64,
    crc: u16,
}

let LAST_IDX: i64 = 2

fn reflect_first[T]() -> i64 {
    let t = type_info(T)
    let n = t.fields.len
    let off = t.fields[0].offset
    let sz = t.fields[0].info.size
    let nm = t.fields[0].name
    return n * 1000 + off * 100 + sz * 10 + nm.len
}

up fn main() -> i64 {
    // Regular aligned struct: u8 @ 0 (1B), i64 @ 8 (8B), f32 @ 16 (4B)
    let c = type_info(Config)
    assert(c.fields.len == 3)
    assert(str.eq(c.fields[0].name, "flag"))
    assert(str.eq(c.fields[1].name, "port"))
    assert(str.eq(c.fields[LAST_IDX].name, "ratio"))
    assert(c.fields[0].offset == 0)
    assert(c.fields[1].offset == 8)
    assert(c.fields[2].offset == 16)
    assert(c.fields[0].info.size == 1)
    assert(c.fields[1].info.size == 8)
    assert(c.fields[1 + 1].info.size == 4)

    // Packed struct: u8 @ 0 (1B), i64 @ 1 (8B), u16 @ 9 (2B)
    let h = type_info(PackedHdr)
    assert(h.fields.len == 3)
    assert(str.eq(h.fields[0].name, "tag"))
    assert(str.eq(h.fields[1].name, "len"))
    assert(str.eq(h.fields[2].name, "crc"))
    assert(h.fields[0].offset == 0)
    assert(h.fields[1].offset == 1)
    assert(h.fields[2].offset == 9)
    assert(h.fields[0].info.size == 1)
    assert(h.fields[1].info.size == 8)
    assert(h.fields[2].info.size == 2)

    // Array lengths read from a description, when compiling
    let names: [type_info(Config).fields.len]str = [
        c.fields[0].name,
        c.fields[1].name,
        c.fields[2].name,
    ]
    assert(str.eq(names[0], "flag") && str.eq(names[1], "port") && str.eq(names[2], "ratio"))
    let pad: [type_info(Config).fields[2].info.size]u8 = [0; type_info(Config).fields[2].info.size]
    assert(pad[0] == 0 && pad[3] == 0)

    // Generic monomorphized reflection:
    // Config: n=3, off=0, sz=1, "flag".len=4 => 3014
    // PackedHdr: n=3, off=0, sz=1, "tag".len=3 => 3013
    assert(reflect_first[Config]() == 3014)
    assert(reflect_first[PackedHdr]() == 3013)

    io.println("reflect_ok")
    return 0
}
"#;

    let (code, stdout) = compile_and_run_snippet("test_comptime_struct_field_reflection", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "reflect_ok\n");

    // Formatter round-trip idempotence
    let formatted = strata::fmt::format_source(src, "reflect.str").expect("format_source");
    assert!(formatted.contains("[type_info(Config).fields.len]str"));
    assert!(formatted.contains("c.fields[1 + 1].info.size"));
    let formatted2 = strata::fmt::format_source(&formatted, "reflect.str").expect("format_source2");
    assert_eq!(formatted, formatted2);

    // A field number past the end, when compiling: refused.
    let msg = check_snippet_error("comptime_reflect_oob", "type S = { a: i64 }\nlet N: i64 = type_info(S).fields[1].offset\nup fn main() -> i64 { return N }\n");
    assert!(msg.contains("N") && msg.contains("when compiling"), "unexpected error: {msg}");
    // Any type has a description: one that is not a record has no fields.
    assert_eq!(compile_and_run_snippet("comptime_reflect_no_fields", "up fn main() -> i64 { return type_info(i64).fields.len + 5 }\n").0, 5);
    // What was retired says what replaces it.
    let msg = check_snippet_error("comptime_reflect_retired", "type S = { a: i64 }\nup fn main() -> i64 { return field_count(S) }\n");
    assert!(msg.contains("`field_count` is gone") && msg.contains("type_info(T).fields.len"), "{msg}");
}

#[test]
fn test_loop_invariant_code_motion() {
    // Kept in Rust: it checks the IR and the optimizer directly.
    let src = r#"use std.io

up fn sum_invariant(n: i64, a: i64, b: i64) -> i64 {
    var total: i64 = 0
    var i: i64 = 0
    loop i < n {
        let k = a * b + (a ^ b) * 3
        total += k + i
        i += 1
    }
    return total
}

up fn nested_invariant(rows: i64, cols: i64, scale: i64) -> i64 {
    var acc: i64 = 0
    loop r in 0..rows {
        loop c in 0..cols {
            let row_base = r * scale + 10
            let step = scale * scale
            acc += row_base + step + c
        }
    }
    return acc
}

up fn main() -> i64 {
    // a=5, b=7 => a*b=35, (a^b)=2, *3=6 => k=41
    // n=4 => (41+0)+(41+1)+(41+2)+(41+3) = 170
    assert(sum_invariant(4, 5, 7) == 170)
    // Zero-trip loop must still return 0 cleanly
    assert(sum_invariant(0, 5, 7) == 0)
    // Nested: rows=3, cols=4, scale=5 => step=25
    // sum_{r=0..3} sum_{c=0..4} (5*r + 10 + 25 + c) = sum_r (4*(5r+35) + 6) = 146 + 166 + 186 = 498
    assert(nested_invariant(3, 4, 5) == 498)
    io.println("licm_ok")
    return 0
}
"#;

    // 1. Inspect optimized IR: verify `a * b` and `a ^ b` were hoisted into block 0 (preheader),
    //    NOT inside any loop body block (blocks with a back-edge or >0).
    let dir = std::env::temp_dir().join(format!("strata_licm_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "licm.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    let sum_ir = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("sum_invariant"))
        .expect("sum_invariant fn");

    // Entry/preheader block 0 should contain the hoisted Mul and BitXor
    let entry_has_mul = sum_ir.blocks[0].instrs.iter().any(|ins| {
        matches!(
            ins,
            strata::ir::Instr::BinOp {
                op: strata::ast::BinaryOp::Mul,
                ..
            }
        )
    });
    let entry_has_xor = sum_ir.blocks[0].instrs.iter().any(|ins| {
        matches!(
            ins,
            strata::ir::Instr::BinOp {
                op: strata::ast::BinaryOp::BitXor,
                ..
            }
        )
    });
    assert!(
        entry_has_mul && entry_has_xor,
        "expected Mul and BitXor hoisted to preheader block 0, got: {:?}",
        sum_ir.blocks
    );

    // Non-entry blocks (the loop itself) must have 0 Mul and 0 BitXor instructions
    let loop_mul_xor = sum_ir.blocks[1..]
        .iter()
        .flat_map(|b| b.instrs.iter())
        .filter(|ins| {
            matches!(
                ins,
                strata::ir::Instr::BinOp {
                    op: strata::ast::BinaryOp::Mul | strata::ast::BinaryOp::BitXor,
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        loop_mul_xor, 0,
        "loop body should have 0 hoisted Mul/BitXor instructions, got: {:?}",
        sum_ir.blocks
    );

    // 2. End-to-end native Windows execution
    let (code, stdout) = compile_and_run_snippet("test_loop_invariant_code_motion", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "licm_ok\n");
}

#[test]
fn test_coff_static_lib_archive_linking() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    let dir = std::env::temp_dir().join(format!("strata_coff_lib_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    // 1. Build 3 separate COFF .obj files:
    //    - base_math.obj exports `double_val`
    //    - high_math.obj imports `double_val` and exports `quad_plus_one` (transitive archive pull!)
    //    - dead_member.obj exports `never_called` with a sentinel string (must NOT be linked!)
    let base_src = dir.join("base_math.str");
    fs::write(
        &base_src,
        "up fn double_val(x: i64) -> i64 { return x * 2 }\n",
    )
    .unwrap();
    let high_src = dir.join("high_math.str");
    fs::write(
        &high_src,
        r#"extern "obj" fn double_val(x: i64) -> i64
up fn quad_plus_one(x: i64) -> i64 { return double_val(double_val(x)) + 1 }
"#,
    )
    .unwrap();
    let dead_src = dir.join("dead_member.str");
    fs::write(
        &dead_src,
        r#"up fn never_called() -> str { return "DEAD_ARCHIVE_MEMBER_SENTINEL_XYZ" }
"#,
    )
    .unwrap();

    let base_obj = compile_coff_obj(&base_src, Some(std_dir())).expect("compile base_math.obj");
    let high_obj = compile_coff_obj(&high_src, Some(std_dir())).expect("compile high_math.obj");
    let dead_obj = compile_coff_obj(&dead_src, Some(std_dir())).expect("compile dead_member.obj");

    // 2. Pack all 3 .obj files into a standard `!<arch>\n` COFF .lib static archive
    let lib_bytes = strata::linker::create_coff_archive(&[
        ("dead_member.obj", &dead_obj),
        ("base_math.obj", &base_obj),
        ("high_math.obj", &high_obj),
    ])
    .expect("create_coff_archive");
    assert!(strata::linker::CoffArchive::is_archive(&lib_bytes));
    let parsed_arch = strata::linker::CoffArchive::parse(&lib_bytes).expect("parse archive");
    assert_eq!(parsed_arch.members.len(), 3);

    // 3. Compile main app calling only `quad_plus_one` from the .lib archive
    let app_src = dir.join("app.str");
    fs::write(
        &app_src,
        r#"use std.io
extern "obj" fn quad_plus_one(x: i64) -> i64
up fn main() -> i64 {
    io.println_i64(quad_plus_one(10))
    return 0
}
"#,
    )
    .unwrap();
    let app_obj = compile_coff_obj(&app_src, Some(std_dir())).expect("compile app.obj");

    // 4. Link app.obj + mymath.lib directly into a standalone PE32+ .exe
    let exe_bytes = strata::linker::link_coff_objects(&[&app_obj, &lib_bytes])
        .expect("link app.obj + mymath.lib");

    // Verify unused archive member was NOT pulled into the final executable
    let sentinel = b"DEAD_ARCHIVE_MEMBER_SENTINEL_XYZ";
    assert!(
        !exe_bytes.windows(sentinel.len()).any(|w| w == sentinel),
        "unused archive member should not be linked into the executable"
    );

    let exe_path = dir.join("app_from_lib.exe");
    fs::write(&exe_path, &exe_bytes).unwrap();
    let output = Command::new(&exe_path).output().expect("run app_from_lib.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "41\n");
}

#[test]
fn test_example_self_opt_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_opt_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Stage-2 Opt Compiler: unopt=") && stdout.ends_with(", exit=92\n"),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn test_structural_interface_dynamic_dispatch() {
    // Kept in Rust: it checks the formatter on source text.
    let dir = std::env::temp_dir().join(format!("strata_iface_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Two completely independent modules implementing the same structural methods
    fs::write(
        dir.join("counter.str"),
        r#"up type Counter = {
    total: i64,
}

up fn add(c: *Counter, n: i64) {
    c.total += n
}

up fn value(c: *Counter) -> i64 {
    return c.total
}

up fn label(c: *Counter) -> str {
    return "counter"
}
"#,
    )
    .unwrap();

    fs::write(
        dir.join("doubler.str"),
        r#"up type Doubler = {
    acc: i64,
}

up fn add(d: *Doubler, n: i64) {
    d.acc += n * 2
}

up fn value(d: *Doubler) -> i64 {
    return d.acc
}

up fn label(d: *Doubler) -> str {
    return "doubler"
}
"#,
    )
    .unwrap();

    let main_src = r#"use counter
use doubler
use std.io
use std.str as sutil

type Accum = interface {
    fn add(self, n: i64)
    fn value() -> i64
    fn label() -> str
}

fn feed_and_read(a: Accum, x: i64) -> i64 {
    a.add(x)
    return a.value()
}

up fn main() -> i64 {
    assert(sizeof(Accum) == 16)

    var c = counter.Counter { total: 5 }
    var d = doubler.Doubler { acc: 1 }

    // 1. Implicit coercion `*Concrete` -> `Accum` at call site
    assert(feed_and_read(&c, 10) == 15)
    assert(feed_and_read(&d, 10) == 21)

    // 2. Heterogeneous array of fat pointers using explicit `&x as Accum` & implicit coercion
    let items: [2]Accum = [&c as Accum, &d]
    var sum: i64 = 0
    loop i in 0..2 {
        items[i].add(4)
        sum += items[i].value()
    }
    // c.total = 15 + 4 = 19; d.acc = 21 + 8 = 29; sum = 48
    assert(sum == 48)

    // 3. Aggregate `str` return through dynamic dispatch vtable
    assert(sutil.eq(items[0].label(), "counter"))
    assert(sutil.eq(items[1].label(), "doubler"))

    io.println("iface_ok")
    return 0
}
"#;
    let main_path = dir.join("main.str");
    fs::write(&main_path, main_src).unwrap();

    // Formatter round-trip check
    let formatted = strata::fmt::format_source(main_src, "main.str").expect("format_source");
    assert!(formatted.contains("type Accum = interface {"));
    let formatted2 = strata::fmt::format_source(&formatted, "main.str").expect("format_source2");
    assert_eq!(formatted, formatted2);

    // Compile and run native Windows .exe
    let out = strata::compile_file(&main_path, Some(std_dir())).expect("compile interface test");
    let exe_path = dir.join("iface_test.exe");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe_path).output().expect("run iface_test.exe");
    assert_eq!(run.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "iface_ok\n");

    // Compile-time diagnostic when concrete type is missing a required method
    let bad_path = dir.join("bad_iface.str");
    fs::write(
        &bad_path,
        r#"type Greeter = interface {
    fn greet() -> i64
}
type Empty = { x: i64 }
up fn main() -> i64 {
    var e = Empty { x: 1 }
    let _ = &e as Greeter
    return 0
}
"#,
    )
    .unwrap();
    let err = strata::compile_file(&bad_path, Some(std_dir()))
        .err()
        .expect("expected missing method diagnostic");
    assert!(
        err.message.contains("does not implement interface 'Greeter'"),
        "unexpected error: {}",
        err.message
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_generic_type_bounds() {
    // Kept in Rust: it checks the formatter on source text.
    let dir = std::env::temp_dir().join(format!("strata_bounds_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    fs::write(
        dir.join("rect.str"),
        r#"up type Rect = { w: i64, h: i64 }
up fn area(r: *Rect) -> i64 { return r.w * r.h }
"#,
    )
    .unwrap();

    fs::write(
        dir.join("square.str"),
        r#"up type Square = { side: i64 }
up fn area(s: *Square) -> i64 { return s.side * s.side }
"#,
    )
    .unwrap();

    let main_src = r#"use rect
use square
use std.io

type Measurable = interface {
    fn area() -> i64
}

type Holder[T: Measurable] = {
    ptr: *T,
}

fn measure_twice[T: Measurable](item: *T) -> i64 {
    return item.area() * 2
}

up fn main() -> i64 {
    var r = rect.Rect { w: 4, h: 6 }
    var s = square.Square { side: 5 }

    // 1. Inferred & explicit bounded generic calls
    assert(measure_twice(&r) == 48)
    assert(measure_twice[square.Square](&s) == 50)

    // 2. Bounded generic struct instantiation
    let hr = Holder[rect.Rect] { ptr: &r }
    assert(hr.ptr.area() == 24)

    io.println("bounds_ok")
    return 0
}
"#;
    let main_path = dir.join("main.str");
    fs::write(&main_path, main_src).unwrap();

    // Formatter round-trip check
    let formatted = strata::fmt::format_source(main_src, "main.str").expect("format_source");
    assert!(formatted.contains("type Holder[T: Measurable]"));
    assert!(formatted.contains("fn measure_twice[T: Measurable]"));
    let formatted2 = strata::fmt::format_source(&formatted, "main.str").expect("format_source2");
    assert_eq!(formatted, formatted2);

    // Compile and run native Windows .exe
    let out = strata::compile_file(&main_path, Some(std_dir())).expect("compile bounds test");
    let exe_path = dir.join("bounds_test.exe");
    fs::write(&exe_path, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe_path).output().expect("run bounds_test.exe");
    assert_eq!(run.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "bounds_ok\n");

    // Compile-time diagnostic: unsatisfied interface bound at call site
    let bad_call = dir.join("bad_bound.str");
    fs::write(
        &bad_call,
        r#"type Measurable = interface {
    fn area() -> i64
}
type Blob = { x: i64 }
fn measure[T: Measurable](item: *T) -> i64 { return item.area() }
up fn main() -> i64 {
    var b = Blob { x: 1 }
    return measure(&b)
}
"#,
    )
    .unwrap();
    let err = strata::compile_file(&bad_call, Some(std_dir()))
        .err()
        .expect("expected unsatisfied bound error");
    assert!(
        err.message.contains("does not satisfy bound 'Measurable'"),
        "unexpected error: {}",
        err.message
    );

    // Compile-time diagnostic: non-interface type used as a generic bound
    let bad_non_iface = dir.join("bad_non_iface.str");
    fs::write(
        &bad_non_iface,
        r#"fn bad[T: f64](x: T) -> T { return x }
up fn main() -> i64 { return bad[f64](1.0) as i64 }
"#,
    )
    .unwrap();
    let err2 = strata::compile_file(&bad_non_iface, Some(std_dir()))
        .err()
        .expect("expected non-interface bound error");
    assert!(
        err2.message.contains("must be an interface type"),
        "unexpected error: {}",
        err2.message
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_lsp_hover_formatting_and_fmt_check() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;

    fn frame(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes()
    }

    let messy = "type Vec2 = { x: i64, y: i64 }\nup fn add_two(a: i64, b: i64) -> i64 { return a+b }\n";
    let messy_escaped = strata::ide::escape_json(messy);

    let mut input = Vec::new();
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    ));
    input.extend(frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///m167.str","languageId":"strata","version":1,"text":"{messy_escaped}"}}}}}}"#
    )));
    // Hover over `Vec2` on line 0, char 6
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///m167.str"},"position":{"line":0,"character":6}}}"#,
    ));
    // Hover over `add_two` on line 1, char 8
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///m167.str"},"position":{"line":1,"character":8}}}"#,
    ));
    // Format messy document
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///m167.str"},"options":{"tabSize":4,"insertSpaces":true}}}"#,
    ));
    input.extend(frame(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#));
    input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

    let mut reader = Cursor::new(input);
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");

    let mut out_reader = Cursor::new(out_bytes);
    let mut msgs = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut out_reader).expect("read_lsp") {
        // Diagnostics come from the checker's thread, after a pause in the edits: this
        // test is about the replies to requests.
        if !m.contains("publishDiagnostics") { msgs.push(m); }
    }
    assert_eq!(msgs.len(), 5, "expected 5 LSP messages: {:?}", msgs);
    assert!(
        msgs[0].contains("\"documentFormattingProvider\":true")
            && msgs[0].contains("\"hoverProvider\":true")
    );
    assert!(msgs[1].contains("type Vec2 // struct (2 fields)"));
    // The whole signature, with its types (BUG 352), not `add_two(a, b) -> ...`.
    assert!(msgs[2].contains("up fn add_two(a: i64, b: i64) -> i64"), "{}", msgs[2]);
    assert!(msgs[3].contains("\"newText\"") && msgs[3].contains("a + b"));

    // CLI `strata fmt --check` on unformatted -> exit 1, then `--write` + `--check` -> exit 0
    let dir = std::env::temp_dir().join(format!("strata_fmt_chk_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let fpath = dir.join("sample.str");
    fs::write(&fpath, messy).unwrap();

    let bin = env!("CARGO_BIN_EXE_strata");
    let chk1 = Command::new(bin)
        .args(["fmt", "--check", fpath.to_str().unwrap()])
        .output()
        .expect("run strata fmt --check");
    assert_eq!(chk1.status.code(), Some(1));

    let wr = Command::new(bin)
        .args(["fmt", "--write", fpath.to_str().unwrap()])
        .output()
        .expect("run strata fmt --write");
    assert_eq!(wr.status.code(), Some(0));

    let chk2 = Command::new(bin)
        .args(["fmt", "--check", fpath.to_str().unwrap()])
        .output()
        .expect("run strata fmt --check after write");
    assert_eq!(chk2.status.code(), Some(0));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_example_self_coff_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_coff_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Stage-2 COFF Compiler: lib_obj=") && stdout.ends_with(", exit=77\n"),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn test_cross_block_copy_and_const_propagation() {
    // Kept in Rust: it checks the IR and the optimizer directly.
    let src = r#"use std.io

up fn multi_block_fold(x: i64) -> i64 {
    let a: i64 = 12
    let b = a
    let c = b
    if x > 0 {
        let d = c * 3 + 4
        if d == 40 {
            return x + d
        } else {
            return -999
        }
    }
    return x + c * 3 + 4
}

up fn main() -> i64 {
    assert(multi_block_fold(5) == 45)
    assert(multi_block_fold(-2) == 38)
    io.println("gprop_ok")
    return 0
}
"#;

    let dir = std::env::temp_dir().join(format!("strata_gprop_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "gprop.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    let fn_ir = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("multi_block_fold"))
        .expect("multi_block_fold fn");

    // Verify dead branch `-999` was completely folded away across blocks
    let has_dead_999 = fn_ir.blocks.iter().flat_map(|b| b.instrs.iter()).any(|ins| {
        matches!(ins, strata::ir::Instr::ConstInt { val: -999, .. })
    });
    assert!(
        !has_dead_999,
        "expected dead branch -999 to be folded away, got: {:?}",
        fn_ir.blocks
    );

    // Verify zero redundant single-def Copy instructions remain
    let copy_count = fn_ir
        .blocks
        .iter()
        .flat_map(|b| b.instrs.iter())
        .filter(|ins| matches!(ins, strata::ir::Instr::Copy { .. }))
        .count();
    assert_eq!(
        copy_count, 0,
        "expected 0 Copy instructions after cross-block copy prop, got: {:?}",
        fn_ir.blocks
    );

    let (code, stdout) = compile_and_run_snippet("test_cross_block_copy_and_const_propagation", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "gprop_ok\n");
}

#[test]
fn test_strata_ar_cli_and_link_roundtrip() {
    // Kept in Rust: it checks `strata link` as a user runs it.
    let dir = std::env::temp_dir().join(format!("strata_ar_cli_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let math_src = dir.join("math_ops.str");
    fs::write(
        &math_src,
        "up fn add_ten(x: i64) -> i64 { return x + 10 }\nup fn mul_three(x: i64) -> i64 { return x * 3 }\n",
    )
    .unwrap();
    let app_src = dir.join("app.str");
    fs::write(
        &app_src,
        r#"use std.io
extern "obj" fn add_ten(x: i64) -> i64
extern "obj" fn mul_three(x: i64) -> i64
up fn main() -> i64 {
    io.println_i64(mul_three(add_ten(7)))
    return 0
}
"#,
    )
    .unwrap();

    let math_obj_bytes = compile_coff_obj(&math_src, Some(std_dir())).expect("compile math_ops.obj");
    let app_obj_bytes = compile_coff_obj(&app_src, Some(std_dir())).expect("compile app.obj");
    let math_obj = dir.join("math_ops.obj");
    let app_obj = dir.join("app.obj");
    let lib_path = dir.join("libmath.lib");
    let exe_path = dir.join("app.exe");
    fs::write(&math_obj, &math_obj_bytes).unwrap();
    fs::write(&app_obj, &app_obj_bytes).unwrap();

    let bin = env!("CARGO_BIN_EXE_strata");

    // 1. `strata ar create libmath.lib math_ops.obj`
    let ar_create = Command::new(bin)
        .args([
            "ar",
            "create",
            lib_path.to_str().unwrap(),
            math_obj.to_str().unwrap(),
        ])
        .output()
        .expect("run strata ar create");
    assert_eq!(ar_create.status.code(), Some(0));

    // 2. `strata ar list libmath.lib`
    let ar_list = Command::new(bin)
        .args(["ar", "list", lib_path.to_str().unwrap()])
        .output()
        .expect("run strata ar list");
    assert_eq!(ar_list.status.code(), Some(0));
    let list_out = String::from_utf8_lossy(&ar_list.stdout);
    assert!(
        list_out.contains("math_ops.obj")
            && list_out.contains("add_ten")
            && list_out.contains("mul_three"),
        "unexpected ar list output: {list_out}"
    );

    // 3. `strata link app.obj libmath.lib -o app.exe`
    let link = Command::new(bin)
        .args([
            "link",
            app_obj.to_str().unwrap(),
            lib_path.to_str().unwrap(),
            "-o",
            exe_path.to_str().unwrap(),
        ])
        .output()
        .expect("run strata link");
    assert_eq!(link.status.code(), Some(0));

    // 4. Execute the linked native Windows .exe
    let run = Command::new(&exe_path).output().expect("run app.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, "51\n");
}

#[test]
fn test_example_self_lib_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_lib_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Stage-2 Lib Compiler: lib=")
            && stdout.ends_with(", pulled=1, skipped=1, exit=89\n"),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn test_example_self_iface_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_iface_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Stage-2 Interface Compiler: code=") && stdout.ends_with(", exit=80\n"),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn test_multi_bound_generic_constraints() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io
use std.str

type Named = interface {
    fn name() -> str
}

type Scored = interface {
    fn score() -> i64
}

type Scalable = interface {
    fn scale(factor: i64) -> i64
}

type Player = {
    label: str,
    pts: i64,
}

fn name(p: *Player) -> str {
    return p.label
}

fn score(p: *Player) -> i64 {
    return p.pts
}

fn scale(p: *Player, factor: i64) -> i64 {
    return p.pts * factor
}

type TaggedBox[T: Named + Scored] = {
    item: T,
}

fn summarize[T: Named + Scored + Scalable](x: *T, mult: i64) -> i64 {
    let n = x.name()
    return n.len + x.score() + x.scale(mult)
}

up fn main() -> i64 {
    var p = Player { label: "hero", pts: 10 }
    // Inferred type argument with 3 bounds: 4 + 10 + 30 = 44
    assert(summarize(&p, 3) == 44)
    // Explicit type argument with 3 bounds: 4 + 10 + 50 = 64
    assert(summarize[Player](&p, 5) == 64)
    // Generic struct with 2 bounds
    var b = TaggedBox[Player] { item: p }
    assert(str.eq(b.item.name(), "hero") && b.item.score() == 10)
    io.println("multi_bound_ok")
    return 0
}
"#;

    let (code, stdout) = compile_and_run_snippet("test_multi_bound_generic_constraints", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "multi_bound_ok\n");

    // Formatter round-trip idempotence
    let formatted = strata::fmt::format_source(src, "multi_bound.str").expect("format_source");
    assert!(formatted.contains("type TaggedBox[T: Named + Scored] = {"));
    assert!(formatted.contains("fn summarize[T: Named + Scored + Scalable]("));
    let formatted2 = strata::fmt::format_source(&formatted, "multi_bound.str").expect("format2");
    assert_eq!(formatted, formatted2);

    // Compile-time diagnostic when second bound in `A + B` is unsatisfied
    let dir = std::env::temp_dir().join(format!("strata_multibound_err_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let bad_path = dir.join("bad.str");
    fs::write(
        &bad_path,
        r#"type Named = interface {
    fn name() -> str
}

type Scored = interface {
    fn score() -> i64
}

type Ghost = {
    label: str,
}

fn name(g: *Ghost) -> str {
    return g.label
}

fn eval[T: Named + Scored](x: *T) -> i64 {
    return x.score()
}

up fn main() -> i64 {
    var g = Ghost { label: "boo" }
    return eval(&g)
}
"#,
    )
    .unwrap();
    let err = strata::compile_file(&bad_path, Some(std_dir()))
        .err()
        .expect("expected unsatisfied second bound error");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("does not satisfy bound 'Scored'"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn test_example_self_generic_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_generic_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Stage-2 Generic Compiler: specs=3, calls=4, exit=90\n"
    );
}

#[test]
fn test_comptime_type_name_intrinsic() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io
use std.str

type Point = {
    x: i64,
    y: i64,
}

type Color = | Red | Green | Blue

type Measurable = interface {
    fn measure() -> i64
}

fn describe[T]() -> str {
    return type_info(T).name
}

up fn main() -> i64 {
    assert(str.eq(type_info(i64).name, "i64"))
    assert(str.eq(type_info(f32).name, "f32"))
    assert(str.eq(type_info(bool).name, "bool"))
    assert(str.eq(type_info(str).name, "str"))
    assert(str.eq(type_info(*u8).name, "*u8"))
    assert(str.eq(type_info([]i64).name, "[]i64"))
    assert(str.eq(type_info([4]u8).name, "[4]u8"))
    assert(str.eq(type_info(Point).name, "Point"))
    assert(str.eq(type_info(Color).name, "Color"))
    assert(str.eq(type_info(Measurable).name, "Measurable"))
    assert(str.eq(type_info(fn(i64) -> bool).name, "fn(i64) -> bool"))

    // A generic function reads its type's description
    assert(str.eq(describe[i64](), "i64"))
    assert(str.eq(describe[Point](), "Point"))
    assert(str.eq(describe[[]f64](), "[]f64"))

    io.println("type_name_ok")
    return 0
}
"#;

    let (code, stdout) = compile_and_run_snippet("test_comptime_type_name_intrinsic", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "type_name_ok\n");

    let formatted = strata::fmt::format_source(src, "type_name.str").expect("format");
    assert!(formatted.contains("type_info(T).name"));
    assert!(formatted.contains("type_info(Point).name"));
    let formatted2 = strata::fmt::format_source(&formatted, "type_name.str").expect("format2");
    assert_eq!(formatted, formatted2);
}

#[test]
fn test_example_self_closure_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_closure_compiler.str"));
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("Stage-2 Closure Compiler: code=") && stdout.ends_with("B, exit=92\n"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn test_std_reflect_zero_arg_type_name() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "test_std_reflect_zero_arg",
        r#"use std.buf
use std.fmt
use std.io
use std.reflect
use std.str
use std.mem

type Vertex = {
    x: f32,
    y: f32,
    z: f32,
}

up fn main() -> i64 {
    var sb = fmt.StringBuilder.new(&mem.heap)
    defer sb.free()

    fmt.write_struct_info[Vertex](&sb)
    fmt.write_type_info[[]u8](&sb)
    fmt.write_type_info[i64](&sb)

    let out = sb.as_str()
    assert(str.eq(
        out,
        "type Vertex { size=12B, align=4B, fields=3 }\nstr (size=16B, align=8B)\ni64 (size=8B, align=8B)\n"
    ))

    var bb = buf.ByteBuf.new(&mem.heap, 64)
    defer bb.free()
    fmt.write_struct_info_bounded[Vertex, buf.ByteBuf](&bb)
    assert(str.eq(bb.peek(), "type Vertex { size=12B, align=4B, fields=3 }\n"))

    io.println("reflect_typename_ok")
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "reflect_typename_ok\n");
}

#[test]
fn test_example_self_regalloc_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_regalloc_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "Stage-2 RegAlloc Compiler: vregs=9, pregs=4, spills=0, exit=89\n"
    );
}

#[test]
fn test_example_self_float_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) =
        compile_and_run_file(&repo_root().join("examples/self_float_compiler.str"));
    assert_eq!(code, 0);
    assert_eq!(stdout, "Stage-2 SSE2 Float Compiler: consts=5, exit=96\n");
}

#[test]
fn test_lsp_go_to_definition() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;

    fn frame(json: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{}", json.len(), json).into_bytes()
    }

    let mut input = Vec::new();
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    ));
    // Open lib.str with an `up` function on line 0
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///lib.str","languageId":"strata","version":1,"text":"up fn helper(x: i64) -> i64 { return x + 1 }\n"}}}"#,
    ));
    // Open main.str with local type `Vec2` on line 0, local fn `norm` on line 1, call to `norm` & `helper` on line 2
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///main.str","languageId":"strata","version":1,"text":"type Vec2 = { x: i64, y: i64 }\nfn norm(v: Vec2) -> i64 { return v.x + v.y }\nup fn main() -> i64 { return norm(Vec2 { x: 1, y: helper(2) }) }\n"}}}"#,
    ));
    // 1. Go-to-definition on `norm` at line 2, char 30 -> line 1 in main.str
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":2,"character":30}}}"#,
    ));
    // 2. Go-to-definition on `Vec2` at line 2, char 35 -> line 0 in main.str
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":2,"character":35}}}"#,
    ));
    // 3. Cross-file go-to-definition on `helper` at line 2, char 53 -> line 0 in lib.str
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":2,"character":53}}}"#,
    ));
    input.extend(frame(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#));
    input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

    let mut reader = Cursor::new(input);
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");

    let mut out_reader = Cursor::new(out_bytes);
    let mut msgs = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut out_reader).expect("read_lsp") {
        // Diagnostics come from the checker's thread, after a pause in the edits: this
        // test is about the replies to requests.
        if !m.contains("publishDiagnostics") { msgs.push(m); }
    }

    // msgs: [0]=init, [1]=def norm, [2]=def Vec2, [3]=def helper, [4]=shutdown
    assert_eq!(msgs.len(), 5, "unexpected messages: {:?}", msgs);
    assert!(msgs[0].contains("\"definitionProvider\":true"));
    assert!(msgs[1].contains("\"uri\":\"file:///main.str\"") && msgs[1].contains("\"line\":1"));
    assert!(msgs[2].contains("\"uri\":\"file:///main.str\"") && msgs[2].contains("\"line\":0"));
    assert!(msgs[3].contains("\"uri\":\"file:///lib.str\"") && msgs[3].contains("\"line\":0"));
}

#[test]
fn test_lsp_completion() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;

    fn frame(json: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{}", json.len(), json).into_bytes()
    }

    let mut input = Vec::new();
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    ));
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///lib.str","languageId":"strata","version":1,"text":"up fn helper_add(a: i64, b: i64) -> i64 { return a + b }\n"}}}"#,
    ));
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///main.str","languageId":"strata","version":1,"text":"type Point = { px: i64, py: i64 }\nfn compute_len(p: *Point) -> i64 { return p.px + p.py }\nup fn main() -> i64 {\n    let x = help\n    let t = type_\n    let p = Point { px: 1, py: 2 }\n    return p.p\n}\n"}}}"#,
    ));
    // 1. Prefix completion for `help` (line 3, char 16) -> cross-file `helper_add`
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":3,"character":16}}}"#,
    ));
    // 2. Prefix completion for `type_` (line 4, char 17) -> builtin `type_name`
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":4,"character":17}}}"#,
    ));
    // 3. Dot completion for `p.p` (line 6, char 14) -> struct fields `px`, `py`
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":6,"character":14}}}"#,
    ));
    input.extend(frame(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#));
    input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

    let mut reader = Cursor::new(input);
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");

    let mut out_reader = Cursor::new(out_bytes);
    let mut msgs = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut out_reader).expect("read_lsp") {
        // Diagnostics come from the checker's thread, after a pause in the edits: this
        // test is about the replies to requests.
        if !m.contains("publishDiagnostics") { msgs.push(m); }
    }

    assert_eq!(msgs.len(), 5, "unexpected messages: {:?}", msgs);
    assert!(msgs[0].contains("\"completionProvider\""));
    assert!(msgs[1].contains("\"label\":\"helper_add\""), "msg1: {}", msgs[1]);
    assert!(msgs[2].contains("\"label\":\"type_info\""), "msg2: {}", msgs[2]);
    assert!(
        msgs[3].contains("\"label\":\"px\"") && msgs[3].contains("\"label\":\"py\""),
        "msg5: {}",
        msgs[3]
    );
}

#[test]
fn test_lsp_references_and_rename() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;

    fn frame(json: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{}", json.len(), json).into_bytes()
    }

    let mut input = Vec::new();
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    ));
    // lib.str defines `scale_val` once (and mentions it in a comment, which must be ignored!)
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///lib.str","languageId":"strata","version":1,"text":"// scale_val comment should be ignored\nup fn scale_val(x: i64) -> i64 { return x * 2 }\n"}}}"#,
    ));
    // main.str calls `scale_val` twice and has a string literal "scale_val" (ignored!)
    input.extend(frame(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///main.str","languageId":"strata","version":1,"text":"use lib\n\nup fn main() -> i64 {\n    let s = \"scale_val\"\n    return lib.scale_val(1) + lib.scale_val(2)\n}\n"}}}"#,
    ));
    // 1. Find references on `scale_val` at main.str line 4, char 16 -> 3 total (1 in lib.str + 2 in main.str)
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/references","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":4,"character":16},"context":{"includeDeclaration":true}}}"#,
    ));
    // 2. Rename `scale_val` -> `double_val` across workspace
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/rename","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":4,"character":16},"newName":"double_val"}}"#,
    ));
    input.extend(frame(r#"{"jsonrpc":"2.0","id":4,"method":"shutdown","params":null}"#));
    input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

    let mut reader = Cursor::new(input);
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");

    let mut out_reader = Cursor::new(out_bytes);
    let mut msgs = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut out_reader).expect("read_lsp") {
        // Diagnostics come from the checker's thread, after a pause in the edits: this
        // test is about the replies to requests.
        if !m.contains("publishDiagnostics") { msgs.push(m); }
    }

    // msgs: [0]=init, [1]=refs, [2]=rename, [3]=shutdown
    assert_eq!(msgs.len(), 4, "unexpected messages: {:?}", msgs);
    assert!(msgs[0].contains("\"referencesProvider\":true") && msgs[0].contains("\"renameProvider\":true"));
    // Exactly 3 references: 1 on line 1 of lib.str, 2 on line 4 of main.str (none in comments or strings)
    assert_eq!(msgs[1].matches("\"range\":").count(), 3, "refs: {}", msgs[1]);
    assert!(msgs[1].contains("\"uri\":\"file:///lib.str\"") && msgs[1].contains("\"uri\":\"file:///main.str\""));
    assert!(
        msgs[2].contains("\"changes\":")
            && msgs[2].contains("\"file:///lib.str\"")
            && msgs[2].contains("\"file:///main.str\"")
            && msgs[2].matches("\"newText\":\"double_val\"").count() == 3,
        "rename: {}",
        msgs[2]
    );
}

#[test]
fn test_small_constant_loop_unrolling() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"use std.io

up fn unroll_runtime(x: i64) -> i64 {
    var acc: i64 = 0
    loop i in 0..4 {
        acc += x + i * 2
    }
    return acc
}

up fn unroll_const_fold() -> i64 {
    var sum: i64 = 0
    loop i in 0..6 {
        sum += i * i
    }
    return sum
}

up fn unroll_inclusive_le(x: i64) -> i64 {
    var i: i64 = 0
    var acc: i64 = 0
    loop i <= 3 {
        acc += x + i
        i += 1
    }
    return acc + i
}

up fn unroll_zero_trip(x: i64) -> i64 {
    var acc = x
    loop i in 5..5 {
        acc += i
    }
    return acc
}

up fn main() -> i64 {
    // 10 + 12 + 14 + 16 = 52
    assert(unroll_runtime(10) == 52)
    // 0 + 1 + 4 + 9 + 16 + 25 = 55
    assert(unroll_const_fold() == 55)
    // (10+0)+(10+1)+(10+2)+(10+3) + final i(4) = 46 + 4 = 50
    assert(unroll_inclusive_le(10) == 50)
    // zero-trip loop leaves x untouched
    assert(unroll_zero_trip(77) == 77)
    io.println("unroll_ok")
    return 0
}
"#;

    // 1. Inspect optimized IR: verify `unroll_runtime` and `unroll_const_fold` were
    //    completely unrolled into a single basic block with 0 branches!
    let dir = std::env::temp_dir().join(format!("strata_unroll_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "unroll.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    let rt_fn = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("unroll_runtime"))
        .expect("unroll_runtime in IR");
    assert_eq!(
        rt_fn.blocks.len(),
        1,
        "expected unroll_runtime to unroll into 1 straight-line block, got: {:?}",
        rt_fn.blocks
    );

    let cf_fn = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("unroll_const_fold"))
        .expect("unroll_const_fold in IR");
    assert_eq!(
        cf_fn.blocks.len(),
        1,
        "expected unroll_const_fold to unroll into 1 straight-line block, got: {:?}",
        cf_fn.blocks
    );

    // 2. End-to-end native Windows execution
    let (code, stdout) = compile_and_run_snippet("test_small_constant_loop_unrolling", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "unroll_ok\n");
}

#[test]
fn test_pe64_codeview_rsds_debug_directory() {
    // Kept in Rust: it reads the PDB the compiler writes.
    let dir = std::env::temp_dir().join(format!("strata_cv_rsds_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src_path = dir.join("myapp.str");
    fs::write(
        &src_path,
        "use std.io\nup fn main() -> i64 { io.println(\"rsds_ok\")\n return 0 }\n",
    )
    .unwrap();

    // 1. Release build omits CodeView debug directory
    let rel = strata::compile_file(&src_path, Some(std_dir())).expect("compile_file");
    let rel_rep = strata::inspect::inspect_pe64(&rel.link.exe_bytes).expect("inspect rel");
    assert!(rel_rep.debug_pdb_path.is_none());

    // 2. Debug build emits IMAGE_DIRECTORY_ENTRY_DEBUG with RSDS record pointing to `myapp.pdb`
    let dbg = strata::compile_file_debug(&src_path, Some(std_dir())).expect("compile_file_debug");
    let dbg_rep = strata::inspect::inspect_pe64(&dbg.link.exe_bytes).expect("inspect dbg");
    assert_eq!(dbg_rep.debug_pdb_path.as_deref(), Some("myapp.pdb"));
    assert_eq!(dbg_rep.debug_codeview_age, Some(1));
    let formatted = strata::inspect::format_report(&dbg_rep, "myapp.exe");
    assert!(
        formatted.contains("CodeView PDB: myapp.pdb (RSDS, age=1)"),
        "report:\n{formatted}"
    );

    // 3. Debug PE32+ executable runs cleanly on native Windows!
    let exe_path = dir.join("myapp.exe");
    fs::write(&exe_path, &dbg.link.exe_bytes).unwrap();
    let out = Command::new(&exe_path).output().expect("run myapp.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        "rsds_ok\n"
    );
}

#[test]
fn test_fuzzy_did_you_mean_diagnostics() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let dir = std::env::temp_dir().join(format!("strata_dym_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. Typo in local variable name -> suggests 'counter'
    let p1 = dir.join("var_typo.str");
    fs::write(
        &p1,
        "up fn main() -> i64 {\n    let counter: i64 = 42\n    return countr\n}\n",
    )
    .unwrap();
    let e1 = strata::compile_file(&p1, Some(std_dir())).err().expect("var typo");
    assert!(
        e1.message.contains("did you mean 'counter'?"),
        "unexpected error: {}",
        e1.message
    );

    // 2. Typo in struct field access -> suggests 'height'
    let p2 = dir.join("field_typo.str");
    fs::write(
        &p2,
        "type Rect = { width: i64, height: i64 }\nup fn main() -> i64 {\n    let r = Rect { width: 10, height: 20 }\n    return r.heigth\n}\n",
    )
    .unwrap();
    let e2 = strata::compile_file(&p2, Some(std_dir())).err().expect("field typo");
    assert!(
        e2.message.contains("did you mean 'height'?"),
        "unexpected error: {}",
        e2.message
    );

    // 3. Typo in imported std module symbol -> suggests 'println'
    let p3 = dir.join("mod_typo.str");
    fs::write(
        &p3,
        "use std.io\nup fn main() -> i64 {\n    io.printlns(\"hi\")\n    return 0\n}\n",
    )
    .unwrap();
    let e3 = strata::compile_file(&p3, Some(std_dir())).err().expect("mod typo");
    assert!(
        e3.message.contains("did you mean 'println'?"),
        "unexpected error: {}",
        e3.message
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_match_unreachable_duplicate_and_variant_hints() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let dir = std::env::temp_dir().join(format!("strata_match_diag_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. Typo in union variant name -> suggests 'Green'
    let p1 = dir.join("variant_typo.str");
    fs::write(
        &p1,
        "type Color = | Red | Green | Blue\nup fn main() -> i64 {\n    let c = Color.Red\n    return match c {\n        Color.Red => 1\n        Color.Gren => 2\n        _ => 3\n    }\n}\n",
    )
    .unwrap();
    let e1 = strata::compile_file(&p1, Some(std_dir())).err().expect("variant typo");
    assert!(
        e1.message.contains("did you mean 'Green'?"),
        "unexpected error: {}",
        e1.message
    );

    // 2. Unreachable match arm after wildcard `_`
    let p2 = dir.join("unreachable.str");
    fs::write(
        &p2,
        "type Color = | Red | Green | Blue\nup fn main() -> i64 {\n    let c = Color.Red\n    return match c {\n        Color.Red => 1\n        _ => 2\n        Color.Blue => 3\n    }\n}\n",
    )
    .unwrap();
    let e2 = strata::compile_file(&p2, Some(std_dir())).err().expect("unreachable arm");
    assert!(
        e2.message.contains("unreachable match arm after wildcard"),
        "unexpected error: {}",
        e2.message
    );

    // 3. Duplicate union variant arm
    let p3 = dir.join("dup.str");
    fs::write(
        &p3,
        "type Color = | Red | Green | Blue\nup fn main() -> i64 {\n    let c = Color.Red\n    return match c {\n        Color.Red => 1\n        Color.Red => 2\n        _ => 3\n    }\n}\n",
    )
    .unwrap();
    let e3 = strata::compile_file(&p3, Some(std_dir())).err().expect("dup arm");
    assert!(
        e3.message.contains("duplicate match arm for variant 'Red'"),
        "unexpected error: {}",
        e3.message
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_algebraic_and_bitwise_identities() {
    // Kept in Rust: it checks the IR and the optimizer directly.
    let src = r#"use std.io

up fn algebraic_reduce(x: i64) -> i64 {
    let a = (0 + x) * 1
    let b = (a - a) + (x ^ x)
    let c = ((a & a) | a) / 1
    let d = (c << 0) >> 0
    let e = (d & -1) + (0 * x) + (x % 1)
    let eq_one: i64 = if x == x { 1 } else { 99 }
    return b + e + eq_one
}

up fn main() -> i64 {
    assert(algebraic_reduce(41) == 42)
    assert(algebraic_reduce(-100) == -99)
    io.println("algebraic_ok")
    return 0
}
"#;

    // 1. Inspect optimized IR: `algebraic_reduce(x)` should have 0 BinOp / MulImm / ShlImm / ShrImm
    let dir = std::env::temp_dir().join(format!("strata_alg_id_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "alg.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    let f = out
        .ir
        .functions
        .iter()
        .find(|f| f.name.ends_with("algebraic_reduce"))
        .expect("algebraic_reduce in IR");
    let heavy_ops = f
        .blocks
        .iter()
        .flat_map(|b| b.instrs.iter())
        .filter(|ins| {
            matches!(
                ins,
                strata::ir::Instr::BinOp { .. }
                    | strata::ir::Instr::MulImm { .. }
                    | strata::ir::Instr::ShlImm { .. }
                    | strata::ir::Instr::ShrImm { .. }
            )
        })
        .count();
    assert_eq!(
        heavy_ops, 0,
        "expected all algebraic/bitwise identities to simplify away, got: {:?}",
        f.blocks
    );

    // 2. End-to-end native Windows execution
    let (code, stdout) = compile_and_run_snippet("test_algebraic_and_bitwise_identities", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "algebraic_ok\n");
}

#[test]
fn test_codegen_lea_add_imm_and_xor_zero_peephole() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let src = r#"use std.io

up fn offset_sum(x: i64) -> i64 {
    let a = x + 7
    let b = x + 200
    return a + b + x
}

up fn ret_zero() -> i64 {
    return 0
}

up fn main() -> i64 {
    assert(offset_sum(10) == 237)
    assert(ret_zero() == 0)
    io.println("peephole_ok")
    return 0
}
"#;

    // 1. Disassemble compiled DLL and verify `lea` (3-op add-imm) & `xor eax, eax` zeroing
    let dir = std::env::temp_dir().join(format!("strata_peephole_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "peep.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    let disasm = strata::codegen::disassemble_object(&out.obj, 0x1000);
    assert!(
        disasm.contains("lea ") && disasm.contains("+ 7]") && disasm.contains("+ 200]"),
        "expected 3-operand `lea` (disp8 + disp32) when the source of an add is still needed, got:\n{disasm}"
    );
    assert!(
        disasm.contains("xor "),
        "expected compact `xor r32, r32` zeroing, got:\n{disasm}"
    );

    // 2. End-to-end native Windows execution
    let (code, stdout) = compile_and_run_snippet("test_codegen_lea_add_imm_and_xor_zero_peephole", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "peephole_ok\n");
}

#[test]
fn test_lsp_signature_help() {
    // Kept in Rust: it talks to the language server as an editor does.
    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    let lib_src = "up fn clamp_i64(val: i64, lo: i64, hi: i64) -> i64 {\n    return val\n}\n";
    let main_src = concat!(
        "fn scale(x: i64, k: i64) -> i64 {\n",
        "    return x * k\n",
        "}\n",
        "fn combine(a: i64, b: i64, tag: str) -> i64 {\n",
        "    return a + b\n",
        "}\n",
        "up fn main() -> i64 {\n",
        "    let r1 = combine(10, \n",
        "    let r2 = combine(scale(2, 3), 20, \n",
        "    let r3 = clamp_i64(5, 0, \n",
        "    return 0\n",
        "}\n",
    );

    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let mut input = String::new();
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    ));
    input.push_str(&frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///lib.str","languageId":"strata","version":1,"text":"{}"}}}}}}"#,
        esc(lib_src)
    )));
    input.push_str(&frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///main.str","languageId":"strata","version":1,"text":"{}"}}}}}}"#,
        esc(main_src)
    )));
    // Request 1: inside `combine(10, ` -> line 7, col 25 -> activeParameter 1
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/signatureHelp","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":7,"character":25}}}"#,
    ));
    // Request 2: inside `combine(scale(2, 3), 20, ` -> line 8, col 38 -> activeParameter 2 (ignores inner comma!)
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/signatureHelp","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":8,"character":38}}}"#,
    ));
    // Request 3: cross-file `up fn clamp_i64(5, 0, ` -> line 9, col 29 -> activeParameter 2
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/signatureHelp","params":{"textDocument":{"uri":"file:///main.str"},"position":{"line":9,"character":29}}}"#,
    ));
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#,
    ));
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#,
    ));

    let mut reader = std::io::Cursor::new(input.into_bytes());
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");
    let out = String::from_utf8(out_bytes).expect("utf8");

    assert!(
        out.contains(r#""signatureHelpProvider":{"triggerCharacters":["(",","]}"#),
        "expected signatureHelpProvider capability, got:\n{out}"
    );
    assert!(
        out.contains(r#""id":2"#)
            && out.contains("fn combine(a: i64, b: i64, tag: str) -> i64")
            && out.contains(r#""activeParameter":1"#),
        "expected local combine signatureHelp with activeParameter 1, got:\n{out}"
    );
    assert!(
        out.contains(r#""id":3"#)
            && out.contains(r#""label":"tag: str""#)
            && out.contains(r#""activeParameter":2"#),
        "expected nested-call combine signatureHelp with activeParameter 2, got:\n{out}"
    );
    assert!(
        out.contains(r#""id":4"#)
            && out.contains("up fn clamp_i64(val: i64, lo: i64, hi: i64) -> i64")
            && out.contains(r#""label":"hi: i64""#),
        "expected cross-file up fn clamp_i64 signatureHelp, got:\n{out}"
    );
}

#[test]
fn test_must_use_error_union_and_duplicate_defs() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let dir = std::env::temp_dir().join(format!("strata_must_use_dup_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. Bare statement ignoring T ! E must fail to compile
    let p1 = dir.join("ignored_err.str");
    fs::write(
        &p1,
        "type MyErr = | Boom\nfn fallible() -> i64 ! MyErr { return err(MyErr.Boom) }\nup fn main() -> i64 {\n    fallible()\n    return 0\n}\n",
    )
    .unwrap();
    let e1 = strata::compile_file(&p1, Some(std_dir())).err().expect("ignored error union must fail");
    assert!(
        e1.message.contains("unused error union result"),
        "unexpected error: {}",
        e1.message
    );

    // 2. Duplicate fn definition in same module must fail to compile
    let p2 = dir.join("dup_fn.str");
    fs::write(
        &p2,
        "type A = { x: i64 }\ntype B = { y: i64 }\nfn len(a: A) -> i64 { return a.x }\nfn len(b: B) -> i64 { return b.y }\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let e2 = strata::compile_file(&p2, Some(std_dir())).err().expect("duplicate fn must fail");
    assert!(
        e2.message.contains("duplicate definition of 'len'"),
        "unexpected error: {}",
        e2.message
    );

    // 3. Duplicate type definition in same module must fail to compile
    let p3 = dir.join("dup_type.str");
    fs::write(
        &p3,
        "type Foo = { x: i64 }\ntype Foo = { y: i64 }\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let e3 = strata::compile_file(&p3, Some(std_dir())).err().expect("duplicate type must fail");
    assert!(
        e3.message.contains("duplicate definition of 'Foo'"),
        "unexpected error: {}",
        e3.message
    );

    // 4. Duplicate global definition in same module must fail to compile
    let p4 = dir.join("dup_global.str");
    fs::write(
        &p4,
        "let X: i64 = 1\nlet X: i64 = 2\nup fn main() -> i64 { return X }\n",
    )
    .unwrap();
    let e4 = strata::compile_file(&p4, Some(std_dir())).err().expect("duplicate global must fail");
    assert!(
        e4.message.contains("duplicate definition of 'X'"),
        "unexpected error: {}",
        e4.message
    );
    let _ = fs::remove_dir_all(&dir);

    // 5. Explicit `_ = fallible()` opt-out compiles and executes side effects natively
    let src = r#"
use std.io

type MyErr = | Boom

var calls: i64 = 0

fn fallible(fail: bool) -> i64 ! MyErr {
    calls += 1
    if fail {
        return err(MyErr.Boom)
    }
    return ok(42)
}

up fn main() -> i64 {
    _ = fallible(true)
    _ = fallible(false)
    if calls != 2 {
        return 1
    }
    io.println("discard_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_explicit_discard_error_union", src);
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "discard_ok\n");
}

#[test]
fn test_type_scoped_dotted_methods() {
    // Kept in Rust: it checks the formatter on source text.
    let dir = std::env::temp_dir().join(format!("strata_type_methods_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. Unknown receiver type rejected
    let bad1 = dir.join("bad_recv.str");
    fs::write(
        &bad1,
        "fn Ghost.len(x: i64) -> i64 { return x }\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let e1 = strata::compile_file(&bad1, Some(std_dir())).err().expect("unknown receiver must fail");
    assert!(
        e1.message.contains("unknown receiver type 'Ghost'"),
        "unexpected error: {}",
        e1.message
    );

    // 2. Duplicate method on same type rejected
    let bad2 = dir.join("dup_method.str");
    fs::write(
        &bad2,
        "type A = { x: i64 }\nfn A.len(self: *A) -> i64 { return self.x }\nfn A.len(self: *A) -> i64 { return self.x }\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let e2 = strata::compile_file(&bad2, Some(std_dir())).err().expect("duplicate method must fail");
    assert!(
        e2.message.contains("duplicate definition of 'A.len'"),
        "unexpected error: {}",
        e2.message
    );

    // 3. Multi-module + same-module interface + generic type-scoped methods
    let counter_path = dir.join("counter.str");
    fs::write(
        &counter_path,
        r#"up type Counter = {
    n: i64,
}

up fn Counter.new(start: i64) -> Counter {
    return Counter { n: start }
}

up fn Counter.inc(self: *Counter, d: i64) {
    self.n += d
}

up fn Counter.val(self: *Counter) -> i64 {
    return self.n
}
"#,
    )
    .unwrap();

    let main_src = r#"use std.io
use counter

type Shape = interface {
    fn area() -> i64
}

type Rect = {
    w: i64,
    h: i64,
}

fn Rect.new(w: i64, h: i64) -> Rect {
    return Rect { w: w, h: h }
}

fn Rect.area(self: *Rect) -> i64 {
    return self.w * self.h
}

fn Rect.len(self: *Rect) -> i64 {
    return self.w + self.h
}

type Square = {
    s: i64,
}

fn Square.new(s: i64) -> Square {
    return Square { s: s }
}

fn Square.area(self: *Square) -> i64 {
    return self.s * self.s
}

fn Square.len(self: *Square) -> i64 {
    return self.s
}

type Box[T] = {
    val: T,
}

fn Box.make[T](v: T) -> Box[T] {
    return Box[T] { val: v }
}

fn Box.get[T](self: *Box[T]) -> T {
    return self.val
}

fn total_area(a: Shape, b: Shape) -> i64 {
    return a.area() + b.area()
}

up fn main() -> i64 {
    var r = Rect.new(4, 5)
    var q = Square.new(6)
    if r.len() != 9 || q.len() != 6 {
        return 1
    }
    if total_area(&r, &q) != 56 {
        return 2
    }
    var b = Box.make[i64](77)
    if b.get() != 77 {
        return 3
    }
    var c = counter.Counter.new(10)
    c.inc(5)
    if c.val() != 15 {
        return 4
    }
    io.println("methods_ok")
    return 0
}
"#;
    let main_path = dir.join("main.str");
    fs::write(&main_path, main_src).unwrap();

    // Verify formatter preserves dotted method syntax idempotently
    let formatted = strata::fmt::format_source(main_src, "main.str").expect("fmt");
    assert!(formatted.contains("fn Rect.area("));
    assert!(formatted.contains("fn Box.make[T]("));
    assert_eq!(
        formatted,
        strata::fmt::format_source(&formatted, "main.str").expect("fmt2")
    );

    let out_build = strata::compile_file(&main_path, Some(std_dir())).expect("compile methods");
    let exe_path = dir.join("methods.exe");
    fs::write(&exe_path, &out_build.link.exe_bytes).unwrap();
    let out = std::process::Command::new(&exe_path).output().expect("run exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "methods_ok\n");
}

#[test]
fn test_local_escape_debug_null_and_crash_report() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let dir = std::env::temp_dir().join(format!("strata_safety_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. Returning pointer to local rejected
    let p1 = dir.join("esc_local.str");
    fs::write(
        &p1,
        "fn bad() -> *i64 {\n    var x: i64 = 42\n    return &x\n}\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let e1 = strata::compile_file(&p1, Some(std_dir())).err().expect("return &local must fail");
    assert!(
        e1.message.contains("cannot return pointer or slice referencing local variable 'x'"),
        "unexpected error: {}",
        e1.message
    );

    // 2. Returning pointer to local struct field rejected
    let p2 = dir.join("esc_field.str");
    fs::write(
        &p2,
        "type S = { v: i64 }\nfn bad() -> *i64 {\n    let s = S { v: 1 }\n    return &s.v\n}\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let e2 = strata::compile_file(&p2, Some(std_dir())).err().expect("return &s.v must fail");
    assert!(
        e2.message.contains("cannot return pointer or slice referencing local variable 's'"),
        "unexpected error: {}",
        e2.message
    );

    // 3. Returning slice of local array rejected
    let p3 = dir.join("esc_slice.str");
    fs::write(
        &p3,
        "fn bad() -> []u8 {\n    var buf: [8]u8 = [0; 8]\n    return buf[0..4]\n}\nup fn main() -> i64 { return 0 }\n",
    )
    .unwrap();
    let e3 = strata::compile_file(&p3, Some(std_dir())).err().expect("return local slice must fail");
    assert!(
        e3.message.contains("cannot return pointer or slice referencing local variable 'buf'"),
        "unexpected error: {}",
        e3.message
    );

    // 4. Returning &ptr.field (dereferenced pointer parameter) IS allowed
    let p4 = dir.join("ok_ptr_field.str");
    fs::write(
        &p4,
        "type S = { a: i64, b: i64 }\nfn field_ptr(p: *S) -> *i64 { return &p.b }\nup fn main() -> i64 {\n    var s = S { a: 1, b: 99 }\n    let pb = field_ptr(&s)\n    if pb.* != 99 { return 1 }\n    return 0\n}\n",
    )
    .unwrap();
    let b4 = strata::compile_file(&p4, Some(std_dir())).expect("field_ptr must compile");
    let exe4 = dir.join("ok_ptr.exe");
    fs::write(&exe4, &b4.link.exe_bytes).unwrap();
    let r4 = std::process::Command::new(&exe4).output().expect("run ok_ptr");
    assert_eq!(r4.status.code(), Some(0));

    // 5. `--debug` null pointer dereference traps cleanly with stderr message
    let p5 = dir.join("null_deref.str");
    fs::write(
        &p5,
        "up fn main() -> i64 {\n    var z: i64 = 0\n    let p = z as *i64\n    return p.*\n}\n",
    )
    .unwrap();
    let b5 = strata::compile_file_debug(&p5, Some(std_dir())).expect("compile debug null_deref");
    let exe5 = dir.join("null_dbg.exe");
    fs::write(&exe5, &b5.link.exe_bytes).unwrap();
    let r5 = std::process::Command::new(&exe5).output().expect("run null_dbg");
    assert_eq!(r5.status.code(), Some(1));
    let stderr5 = String::from_utf8_lossy(&r5.stderr);
    assert!(
        stderr5.contains("null pointer dereference"),
        "expected debug null trap message, got: {stderr5}"
    );

    // 6. `strata run` on release null deref reports STATUS_ACCESS_VIOLATION (0xC0000005)
    let strata_bin = env!("CARGO_BIN_EXE_strata");
    let r6 = std::process::Command::new(strata_bin)
        .arg("run")
        .arg(&p5)
        .output()
        .expect("run strata run on null_deref");
    let stderr6 = String::from_utf8_lossy(&r6.stderr);
    assert!(
        stderr6.contains("STATUS_ACCESS_VIOLATION") && stderr6.contains("0xC0000005"),
        "expected NTSTATUS crash diagnostic, got stderr: {stderr6}, code: {:?}",
        r6.status.code()
    );
    assert_eq!(r6.status.code(), Some(0xC000_0005u32 as i32));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_unused_variable_warnings() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_unused_warn_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let path = dir.join("main.str");
    fs::write(
        &path,
        r#"fn pair() -> (i64, i64) {
    return (10, 20)
}

up fn main() -> i64 {
    let used: i64 = 5
    let dead: i64 = 99
    let _silenced: i64 = 123
    let (a, b) = pair()
    return used + a
}
"#,
    )
    .unwrap();

    let (_ir, warnings) =
        strata::check_file_with_warnings(&path, Some(std_dir())).expect("check_file_with_warnings");
    let msgs: Vec<&str> = warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(warnings.len(), 2, "expected 2 unused warnings, got: {msgs:?}");
    assert!(
        msgs.iter().any(|m| m.contains("unused variable 'dead'")),
        "expected warning for 'dead', got: {msgs:?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("unused variable 'b'")),
        "expected warning for 'b', got: {msgs:?}"
    );

    // CLI `strata check` prints warnings to stderr and still exits 0
    let strata_bin = env!("CARGO_BIN_EXE_strata");
    let out = std::process::Command::new(strata_bin)
        .arg("check")
        .arg(&path)
        .output()
        .expect("run strata check");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning:") && stderr.contains("unused variable 'dead'"),
        "expected CLI warning on stderr, got: {stderr}"
    );
}

#[test]
fn test_aggregate_if_expressions() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let src = r#"
use std.io
use std.str

type Pt = { x: i64, y: i64 }

type Val =
    | Num(i64)
    | Pair(i64, i64)

type MyErr = | Bad

type Shape = interface {
    fn area() -> i64
}

type Rect = { w: i64, h: i64 }
fn Rect.area(self: *Rect) -> i64 { return self.w * self.h }

type Sq = { s: i64 }
fn Sq.area(self: *Sq) -> i64 { return self.s * self.s }

fn pick_pt(k: i64) -> Pt {
    return if k == 0 {
        Pt { x: 1, y: 2 }
    } else if k == 1 {
        Pt { x: 3, y: 4 }
    } else {
        Pt { x: 5, y: 6 }
    }
}

fn pick_res(good: bool) -> i64 ! MyErr {
    let r: i64 ! MyErr = if good { ok(123) } else { err(MyErr.Bad) }
    return r
}

up fn main() -> i64 {
    // 1. Struct + else-if chain
    let p0 = pick_pt(0)
    let p1 = pick_pt(1)
    let p2 = pick_pt(2)
    if p0.x != 1 || p1.y != 4 || p2.x != 5 {
        return 1
    }

    // 2. Inline field projection on aggregate if-expr
    let fy = (if false { Pt { x: 10, y: 20 } } else { Pt { x: 30, y: 40 } }).y
    if fy != 40 {
        return 2
    }

    // 3. Strings and slices
    let name: str = if true { "alpha" } else { "omega" }
    if !str.eq(name, "alpha") {
        return 3
    }
    let arr: [4]i64 = [10, 20, 30, 40]
    let sl: []i64 = if false { arr[0..2] } else { arr[2..4] }
    if sl.len != 2 || sl[0] != 30 || sl[1] != 40 {
        return 4
    }

    // 4. Tuple destructuring from if-expr
    let (a, b) = if true { (7, 8) } else { (9, 10) }
    if a != 7 || b != 8 {
        return 5
    }

    // 5. Payload-bearing tagged union
    let v = if false { Val.Num(99) } else { Val.Pair(11, 22) }
    let sum = match v {
        Val.Num(n) => n
        Val.Pair(x, y) => x + y
    }
    if sum != 33 {
        return 6
    }

    // 6. Error union
    let r1 = pick_res(true) catch { return 7 }
    if r1 != 123 {
        return 8
    }
    let r2 = pick_res(false) catch { -1 }
    if r2 != -1 {
        return 9
    }

    // 7. Structural interface fat pointer
    var rect = Rect { w: 4, h: 5 }
    var sq = Sq { s: 6 }
    let s1: Shape = if true { &rect } else { &sq }
    let s2: Shape = if false { &rect } else { &sq }
    if s1.area() != 20 || s2.area() != 36 {
        return 10
    }

    io.println("agg_if_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_aggregate_if_expressions", src);
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "agg_if_ok\n");

    // 8. Incompatible aggregate branch types rejected
    let dir = std::env::temp_dir().join(format!("strata_agg_if_err_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad_if.str");
    fs::write(
        &bad,
        "type A = { x: i64 }\ntype B = { y: i64 }\nup fn main() -> i64 {\n    let _v = if true { A { x: 1 } } else { B { y: 2 } }\n    return 0\n}\n",
    )
    .unwrap();
    let err = strata::compile_file(&bad, Some(std_dir())).err().expect("incompatible if branches must fail");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        err.message.contains("incompatible types"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn test_correlated_branch_folding() {
    // Kept in Rust: it checks the IR and the optimizer directly.
    let src = r#"
use std.io

up fn check_eq(x: i64) -> i64 {
    if x == 5 {
        if x != 5 {
            return 999
        }
        return x + 10
    }
    return x
}

up fn check_gt_from_eq(x: i64) -> i64 {
    if x == 10 {
        if x > 5 {
            return 100
        }
        return 200
    }
    return 0
}

up fn check_ne_else(x: i64) -> i64 {
    if x != 7 {
        return x
    } else {
        if x == 7 {
            return x * 3
        }
        return 999
    }
}

up fn main() -> i64 {
    if check_eq(5) != 15 || check_eq(4) != 4 {
        return 1
    }
    if check_gt_from_eq(10) != 100 || check_gt_from_eq(3) != 0 {
        return 2
    }
    if check_ne_else(7) != 21 || check_ne_else(9) != 9 {
        return 3
    }
    io.println("branch_fold_ok")
    return 0
}
"#;

    // 1. In the optimized IR each function asks about `x` once, whether a branch goes by the
    // answer or a choice does.
    let dir = std::env::temp_dir().join(format!("strata_branch_fold_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, src).unwrap();
    let out = strata::compile_dll(&path, "bf.dll", Some(std_dir())).expect("compile_dll");
    let _ = fs::remove_dir_all(&dir);

    for fn_suffix in ["check_eq", "check_gt_from_eq", "check_ne_else"] {
        let ir_fn = out
            .ir
            .functions
            .iter()
            .find(|f| f.name.ends_with(fn_suffix))
            .unwrap_or_else(|| panic!("missing fn {fn_suffix}"));
        let branches = ir_fn.blocks.iter().filter(|b| matches!(b.term, strata::ir::Terminator::Branch { .. })).count();
        let instrs = || ir_fn.blocks.iter().flat_map(|b| &b.instrs);
        let choices = instrs().filter(|i| matches!(i, strata::ir::Instr::Select { .. })).count();
        let compares = instrs().filter(|i| matches!(i, strata::ir::Instr::BinOp { op: strata::ast::BinaryOp::Eq | strata::ast::BinaryOp::Ne | strata::ast::BinaryOp::Gt, .. })).count();
        assert_eq!((compares, branches + choices), (1, 1), "the inner test is still there in {fn_suffix}:\n{:?}", ir_fn.blocks);
    }

    // 2. End-to-end native Windows execution
    let (code, stdout) = compile_and_run_snippet("test_correlated_branch_folding", src);
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "branch_fold_ok\n");
}

#[test]
fn test_lsp_workspace_symbols_and_inlay_hints() {
    // Kept in Rust: it talks to the language server as an editor does.
    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    let math_src = "up fn clamp_i64(val: i64, lo: i64, hi: i64) -> i64 {\n    return val\n}\n";
    let app_src = concat!(
        "use math\n",
        "type Pt = { x: i64 }\n",
        "fn Pt.shift(self: *Pt, dx: i64) {\n",
        "    self.x += dx\n",
        "}\n",
        "up fn main() -> i64 {\n",
        "    var p = Pt { x: 1 }\n",
        "    p.shift(5)\n",
        "    let lo: i64 = 0\n",
        "    let r = math.clamp_i64(42, lo, 100)\n",
        "    return r\n",
        "}\n",
    );

    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let mut input = String::new();
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    ));
    input.push_str(&frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///math.str","languageId":"strata","version":1,"text":"{}"}}}}}}"#,
        esc(math_src)
    )));
    input.push_str(&frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///app.str","languageId":"strata","version":1,"text":"{}"}}}}}}"#,
        esc(app_src)
    )));
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"workspace/symbol","params":{"query":"CLAMP"}}"#,
    ));
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/inlayHint","params":{"textDocument":{"uri":"file:///app.str"}}}"#,
    ));
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":4,"method":"shutdown","params":null}"#,
    ));
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#,
    ));

    let mut reader = std::io::Cursor::new(input.into_bytes());
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");
    let out = String::from_utf8(out_bytes).expect("utf8");

    assert!(
        out.contains(r#""workspaceSymbolProvider":true"#)
            && out.contains(r#""inlayHintProvider":true"#),
        "expected workspaceSymbolProvider & inlayHintProvider capabilities, got:\n{out}"
    );
    assert!(
        out.contains(r#""id":2"#)
            && out.contains(r#""name":"clamp_i64""#)
            && out.contains(r#""uri":"file:///math.str""#),
        "expected workspace/symbol match for clamp_i64, got:\n{out}"
    );
    assert!(
        out.contains(r#""id":3"#)
            && out.contains(r#""label":"dx:""#)
            && out.contains(r#""label":"val:""#)
            && out.contains(r#""label":"hi:""#)
            && !out.contains(r#""label":"lo:""#),
        "expected inlay hints dx:/val:/hi: (skipping redundant lo:), got:\n{out}"
    );
}

#[test]
fn test_example_self_full_compiler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("self_full_compiler.str");
    let (code, stdout) = compile_and_run_file(&example);
    assert_eq!(code, 0, "stdout: {stdout}");
    assert!(
        stdout.contains("stage2_full: dag=3 opts=4") && stdout.contains("spills=0 exit=98"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn test_std_dotted_methods_ergonomics() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"
use std.io
use std.fmt
use std.buf
use std.map
use std.heap
use std.vec
use std.str
use std.reflect
use std.mem

fn i64_lt(a: i64, b: i64) -> bool {
    return a < b
}

up fn main() -> i64 {
    // All 5 core stdlib types imported together, sharing .new/.len/.push/.free with zero stutter!
    var sb = fmt.StringBuilder.new(&mem.heap)
    defer sb.free()
    sb.push_str("hi=")
    sb.push_i64(42)
    if sb.len() != 5 || !str.eq(sb.as_str(), "hi=42") {
        return 1
    }

    var bb = buf.ByteBuf.new(&mem.heap, 16)
    defer bb.free()
    bb.write_byte('A')
    bb.write_byte('B')
    if bb.len() != 2 || !str.eq(bb.peek_str(), "AB") {
        return 2
    }
    // The dotted `write_str` returns what it wrote, so a ByteBuf stays an `io.Writer`.
    if bb.write_str("cd") != 2 || fmt.write_bounded(&bb, "ef") != 2 || !str.eq(bb.peek_str(), "ABcdef") {
        return 8
    }

    var m = map.StrMap.new[i64](&mem.heap, 8)
    defer m.free()
    m.insert("k", 99)
    let mv = m.get("k")
    if mv == null { return 3 }
    if !m.contains("k") || mv != 99 {
        return 4
    }

    var h = heap.Heap.new[i64](&mem.heap, i64_lt)
    defer h.free()
    h.push(30)
    h.push(10)
    h.push(20)
    let top = h.pop()
    if top == null { return 5 }
    if top != 10 || h.len() != 2 {
        return 6
    }

    var v = vec.Vec.new[i64](&mem.heap)
    defer v.free()
    v.push(7)
    v.push(8)
    let before = v.slice().len
    let last = v.pop()
    if before != 2 || last == null || last != 8 {
        return 7
    }

    io.println("ergonomics_ok")
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("test_std_dotted_methods_ergonomics", src);
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "ergonomics_ok\n");
}

// ===== regress: compiler (BUGS 32-39) =====

#[test]
fn test_bug32_module_initializers_follow_their_type() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Each module-level value is worked out by the compiler; the same expression in a
    // function is worked out by the optimizer or at run time. They must agree.
    let (code, stdout) = compile_and_run_snippet(
        "bug32_const_eval",
        r#"
use std.io

let A: u64 = 18446744073709551615 / 2
let B: u64 = 0xFFFFFFFFFFFFFFFF >> 60
let C: u8 = (200 +% 100) / 2
let D: i8 = (100 +% 100) / 2
let E: u64 = (0xFFFFFFFFFFFFFFFF >> 60) + 1
let F: u32 = 0xFFFFFFFF % 7
let G: u16 = ~0 >> 4
let H: i64 = -7 / 2
let I: i64 = -7 >> 1
let J: u8 = ~5

up fn main() -> i64 {
    let a: u64 = 18446744073709551615 / 2
    let b: u64 = 0xFFFFFFFFFFFFFFFF >> 60
    let c: u8 = (200 +% 100) / 2
    let d: i8 = (100 +% 100) / 2
    let e: u64 = (0xFFFFFFFFFFFFFFFF >> 60) + 1
    let f: u32 = 0xFFFFFFFF % 7
    let g: u16 = ~0 >> 4
    let h: i64 = -7 / 2
    let i: i64 = -7 >> 1
    let j: u8 = ~5
    if A != a || B != b || C != c || D != d || E != e { return 1 }
    if F != f || G != g || H != h || I != i || J != j { return 2 }
    io.println_i64(A as i64)
    io.println_i64(B as i64)
    io.println_i64(C as i64)
    io.println_i64(D as i64)
    io.println_i64(E as i64)
    io.println_i64(F as i64)
    io.println_i64(G as i64)
    io.println_i64(H)
    io.println_i64(I)
    io.println_i64(J as i64)
    return 0
}
"#,
    );
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "9223372036854775807\n15\n22\n-28\n16\n3\n4095\n-3\n-4\n250\n");
}

#[test]
fn test_bug33_casts_are_checked() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    for (name, body, wants) in [
        ("int_struct", "let x: i64 = 5\n    let s = x as S\n    return s.a", "cannot cast i64 to S"),
        ("str_int", "let s = \"abc\"\n    return s as i64", "cannot cast"),
        ("struct_struct", "let s = S { a: 1, b: 2 }\n    let t = s as T\n    return t.c", "cannot cast S to T"),
        ("float_ptr", "let p = 1.5 as *i64\n    return p.*", "cannot cast f64 to *i64"),
        ("array_int", "let a = [1, 2, 3]\n    return a as i64", "cannot cast"),
        ("bool_float", "let f = true as f64\n    return f as i64", "cannot cast bool to f64"),
    ] {
        let src = format!(
            "type S = {{ a: i64, b: i64 }}\ntype T = {{ c: i64, d: i64 }}\nup fn main() -> i64 {{\n    {body}\n}}\n"
        );
        let msg = check_snippet_error(&format!("bug33_{name}"), &src);
        assert!(msg.contains(wants), "{name}: {msg}");
    }

    let (code, stdout) = compile_and_run_snippet(
        "bug33_casts_run",
        r#"
use std.io

type S = { a: i64, b: i64 }

fn twice(x: i64) -> i64 { return x * 2 }

up fn main() -> i64 {
    var four: i64 = 4
    var five: i64 = 5
    var zero: i64 = 0
    // Any nonzero integer is the one `true`.
    if (four as bool) != (five as bool) { return 1 }
    if zero as bool { return 2 }
    if ((four as bool) as i64) != 1 { return 3 }
    var yes: bool = true
    if (yes as i64) != 1 { return 4 }
    // Addresses go to integers and back, and a narrow integer takes the low bits.
    var x: i64 = 0x1234
    let p = &x
    let addr = p as u64
    let back = addr as *i64
    if back.* != 0x1234 { return 5 }
    if ((p as u8) as u64) != (addr & 0xFF) { return 6 }
    let f = twice
    let g = (f as u64) as fn(i64) -> i64
    if g(21) != 42 { return 7 }
    // A cast to the type a value already has is the value.
    let s = S { a: 1, b: 2 }
    let t = s as S
    if t.b != 2 { return 8 }
    io.println("casts_ok")
    return 0
}
"#,
    );
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "casts_ok\n");
}

/// A `main` returning the value of one deeply nested construct of `levels` levels.
fn bug34_nested_source(kind: &str, levels: usize) -> String {
    let body = match kind {
        "sum" => format!(
            "    let x: i64 = 1\n    let y = {}\n    return y % 251\n",
            vec!["x"; levels].join(" + ")
        ),
        "paren" => format!(
            "    let x: i64 = 7\n    let y = {}x{}\n    return y\n",
            "(".repeat(levels),
            ")".repeat(levels)
        ),
        "else_if" => {
            let mut s = format!("    let x: i64 = {}\n    var r: i64 = 0\n    if x == 0 {{ r = 0 }}", levels - 1);
            for i in 1..levels {
                s.push_str(&format!(" else if x == {i} {{ r = {} }}", i % 200));
            }
            s.push_str("\n    return r\n");
            s
        }
        "block" => format!(
            "    var r: i64 = 0\n{}    r = 9\n{}    return r\n",
            "    {\n".repeat(levels),
            "    }\n".repeat(levels)
        ),
        "neg" => format!("    let x: i64 = 7\n    let y = {}x\n    return y\n", "-".repeat(levels)),
        "deref" => {
            return format!(
                "type N = {{ f: **N, v: i64 }}\nup fn main() -> i64 {{\n    // `f` is set to lead back to `n` before any read; until then it only has to be a pointer.\n    var n = N {{ f: alignof(N) as **N, v: 3 }}\n    var p = &n\n    n.f = &p\n    return n{}.v\n}}\n",
                ".f.*".repeat(levels)
            );
        }
        "pointer_type" => format!("    let p: ?{}i64 = null\n    return 0\n", "*".repeat(levels)),
        other => panic!("no such shape: {other}"),
    };
    format!("up fn main() -> i64 {{\n{body}}}\n")
}

#[test]
fn test_bug34_ordinary_nesting_compiles() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Each of these overflowed the compiler's stack. They are checked through the library,
    // on a test's own 2 MB thread, which is where a stack of the old size would show.
    for (kind, levels, want) in [
        ("sum", 1000, 1000 % 251),
        ("paren", 500, 7),
        ("else_if", 300, 299 % 200),
        ("block", 300, 9),
        ("neg", 500, 7),
        ("deref", 500, 3),
        ("pointer_type", 300, 0),
    ] {
        let (code, _) = compile_and_run_snippet(
            &format!("bug34_{kind}"),
            &bug34_nested_source(kind, levels),
        );
        assert_eq!(code, want, "{kind} x {levels}");
    }
}

#[test]
fn test_bug34_absurd_nesting_is_an_error_not_a_crash() {
    // Kept in Rust: what the compiler says about a program it refuses.
    for (kind, levels) in [
        ("sum", 1_000_000),
        ("paren", 300_000),
        ("else_if", 100_000),
        ("block", 300_000),
        ("neg", 300_000),
        ("deref", 300_000),
        ("pointer_type", 300_000),
    ] {
        let msg = check_snippet_error(&format!("bug34_deep_{kind}"), &bug34_nested_source(kind, levels));
        assert!(msg.contains("nested too deeply"), "{kind}: {msg}");
    }

    // The same through the program, whose first thread is the small one.
    let dir = std::env::temp_dir().join(format!("strata_bug34_cli_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let ok = dir.join("ok.str");
    let deep = dir.join("deep.str");
    // 1,000 terms is within what a debug build of the compiler, whose frames are twenty
    // times the size, can also take.
    fs::write(&ok, bug34_nested_source("sum", 1000)).unwrap();
    fs::write(&deep, bug34_nested_source("paren", 300_000)).unwrap();
    let run = |file: &Path| {
        Command::new(env!("CARGO_BIN_EXE_strata"))
            .arg("check")
            .arg(file)
            .env("STRATA_HOME", repo_root())
            .output()
            .expect("run strata")
    };
    let out = run(&ok);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let out = run(&deep);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nested too deeply"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug34_long_branch_chain_compiles_quickly() {
    // Kept in Rust: it times the compiler from outside.
    // With the stack no longer the limit, a chain of branches this long took the optimizer
    // time that grew with the cube of its length: 22 seconds at 960 branches, minutes here.
    let started = std::time::Instant::now();
    let (code, _) = compile_and_run_snippet("bug34_chain", &bug34_nested_source("else_if", 2000));
    assert_eq!(code, 1999 % 200);
    assert!(started.elapsed().as_secs() < 60, "took {:?}", started.elapsed());
}

#[test]
fn test_bug35_f32_literals_are_single_precision() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"
use std.io

var cells: [2]f32 = [0.0, 0.0]

up fn main() -> i64 {
    // 0.1 is not exact in either width, and the two nearest values differ.
    let t: f32 = 0.1
    if (t as f64) == 0.1 { return 1 }
    // 16777217 needs 25 bits; an `f32` has 24, so the nearest is 16777216.
    let big: f32 = 16777217.0
    if (big as i64) != 16777216 { return 2 }
    cells[1] = 16777217.0
    io.println_i64(cells[1] as i64)
    let sum: f32 = 16777216.0 + 1.0
    io.println_i64(sum as i64)
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("bug35_f32", src);
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "16777216\n16777216\n");

    // A build with run-time checks, which folds less, gives the same answers.
    let dir = std::env::temp_dir().join(format!("strata_bug35_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(&file, src).unwrap();
    let out = strata::compile_file_debug(&file, Some(std_dir())).expect("compile_file_debug");
    let exe = dir.join("main.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let res = Command::new(&exe).output().expect("run");
    assert_eq!(res.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&res.stdout).replace("\r\n", "\n"), "16777216\n16777216\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug36_wide_hex_binary_octal_literals_are_refused() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    for (name, literal) in [
        ("hex", "0x1_0000_0000_0000_0005".to_string()),
        ("bin", format!("0b1{}", "0".repeat(64))),
        ("oct", "0o2000000000000000000000".to_string()),
    ] {
        let msg = check_snippet_error(
            &format!("bug36_{name}"),
            &format!("up fn main() -> i64 {{\n    let n = {literal}\n    return 0\n}}\n"),
        );
        assert!(msg.contains("is too large for any integer type"), "{name}: {msg}");
    }

    // All 64 bits can still be written in each base.
    let (code, _) = compile_and_run_snippet(
        "bug36_full_width",
        r#"
up fn main() -> i64 {
    let h: u64 = 0xFFFF_FFFF_FFFF_FFFF
    let b: u64 = 0b1111111111111111111111111111111111111111111111111111111111111111
    let o: u64 = 0o1777777777777777777777
    if h != 18446744073709551615 || b != h || o != h { return 1 }
    return 0
}
"#,
    );
    assert_eq!(code, 0);
}

#[test]
fn test_bug37_u64_range_patterns_cross_the_signed_limit() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let (code, stdout) = compile_and_run_snippet(
        "bug37_ranges",
        r#"
use std.io

fn wide(x: u64) -> i64 {
    match x {
        0 => { return 0 }
        1..=0xFFFFFFFFFFFFFFFE => { return 1 }
        _ => { return 2 }
    }
    return -1
}

fn bands(x: u64) -> i64 {
    match x {
        5..=10 => { return 4 }
        0x7FFFFFFFFFFFFFF0..=0x8000000000000010 => { return 1 }
        0xFFFFFFFFFFFFFF00..=0xFFFFFFFFFFFFFFFF => { return 3 }
        _ => { return 2 }
    }
    return -1
}

fn signed(x: i64) -> i64 {
    match x {
        -5..=5 => { return 1 }
        _ => { return 2 }
    }
    return -1
}

up fn main() -> i64 {
    io.print_i64(wide(0))
    io.print_i64(wide(1))
    io.print_i64(wide(0x8000000000000000))
    io.print_i64(wide(0xFFFFFFFFFFFFFFFE))
    io.print_i64(wide(0xFFFFFFFFFFFFFFFF))
    io.println("")
    io.print_i64(bands(7))
    io.print_i64(bands(0x7FFFFFFFFFFFFFFF))
    io.print_i64(bands(0x8000000000000010))
    io.print_i64(bands(0x8000000000000011))
    io.print_i64(bands(0xFFFFFFFFFFFFFFFF))
    io.print_i64(bands(0))
    io.println("")
    io.print_i64(signed(-5))
    io.print_i64(signed(-6))
    io.print_i64(signed(5))
    io.print_i64(signed(6))
    io.println("")
    return 0
}
"#,
    );
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "01112\n411232\n1212\n");

    // A range that really is backwards is still refused, and shown as the numbers written.
    let msg = check_snippet_error(
        "bug37_backwards",
        "up fn main() -> i64 {\n    let u: u64 = 3\n    match u {\n        0xFFFFFFFFFFFFFFFF..=1 => { return 1 }\n        _ => { return 0 }\n    }\n    return 0\n}\n",
    );
    assert!(msg.contains("invalid range pattern 18446744073709551615..=1"), "{msg}");
}

#[test]
fn test_bug38_test_names_print_whole_and_no_further() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_bug38_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("names.str");
    fs::write(&file, "test \"héllo → wörld\" {\n    assert(1 == 1)\n}\n").unwrap();
    let out = strata::compile_tests(&file, Some(std_dir())).expect("compile tests");
    let exe = dir.join("names.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let res = Command::new(&exe).output().expect("run");
    assert_eq!(res.status.code(), Some(0));
    assert_eq!(
        res.stdout,
        "test héllo → wörld ... ok\n1 test(s) passed.\n".as_bytes(),
        "{:?}",
        String::from_utf8_lossy(&res.stdout)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug39_minimum_i64_in_constants() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A compiler built with overflow checks stopped on each of these; the answers were
    // already right in a release build, and stay so.
    let (code, stdout) = compile_and_run_snippet(
        "bug39_min",
        r#"
use std.io

let M: i64 = -9223372036854775808
let N: i64 = 0 -% (-9223372036854775807 - 1)

up fn main() -> i64 {
    var x: i64 = 5
    let d = x -% M
    io.println_i64(M)
    io.println_i64(N)
    io.println_i64(d)
    return 0
}
"#,
    );
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(stdout, "-9223372036854775808\n-9223372036854775808\n-9223372036854775803\n");
    // Negating the lowest value overflows, which a constant is checked for as `--debug`
    // checks it at run time: only the wrapping form gives it.
    let msg = check_snippet_error("bug39_neg", "let N: i64 = -(-9223372036854775807 - 1)\nfn main() -> i64 {\n    return N\n}\n");
    assert!(msg.contains("does not fit in `i64`") && msg.contains("0 -% x"), "{msg}");
}

// ===== regress: tools (BUGS 40-48) =====

/// Format `src` and check what every formatter test must hold: the result is the same
/// program with the same comments, and formatting it again changes nothing.
fn tools_formatted(src: &str) -> String {
    let formatted = format_source(src, "main.str").unwrap_or_else(|e| panic!("does not format: {}", e.message));
    let again = format_source(&formatted, "main.str")
        .unwrap_or_else(|e| panic!("formatted text does not parse: {} (line {})\n{formatted}", e.message, e.span.line));
    assert_eq!(again, formatted, "formatting the result again changes it");
    assert_eq!(shape_of(src, "a").0, shape_of(&formatted, "b").0, "formatting changed the program:\n{formatted}");
    assert_eq!(shape_of(src, "a").1, shape_of(&formatted, "b").1, "formatting changed the comments:\n{formatted}");
    formatted
}

/// Typecheck `code`, which must pass.
fn tools_check_ok(name: &str, code: &str) {
    let dir = std::env::temp_dir().join(format!("strata_tools_{}_{}", name, std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(&src, code).unwrap();
    let result = check_file(&src, Some(std_dir()));
    let _ = fs::remove_dir_all(&dir);
    if let Err(e) = result {
        panic!("{name}: does not check: {} (line {})\n{code}", e.message, e.span.line);
    }
}

/// Send `messages` to the editor server, one after another, and return all it wrote.
fn tools_lsp_session(messages: &[String]) -> Vec<String> {
    use std::io::Cursor;
    let mut input = Vec::new();
    for body in messages {
        input.extend(format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes());
    }
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut Cursor::new(input), &mut out_bytes).expect("serve_lsp");
    let mut out_reader = Cursor::new(out_bytes);
    let mut replies = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut out_reader).expect("read_lsp") {
        replies.push(m);
    }
    replies
}

fn tools_lsp_open(uri: &str, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{uri}","languageId":"strata","version":1,"text":"{}"}}}}}}"#,
        strata::ide::escape_json(text)
    )
}

/// A request that names a document and a position in it.
fn tools_lsp_at(id: usize, method: &str, uri: &str, line: usize, character: usize, extra: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"textDocument/{method}","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{line},"character":{character}}}{extra}}}}}"#
    )
}

/// The reply to request `id`.
fn tools_lsp_reply(replies: &[String], id: usize) -> &str {
    let key = format!("\"id\":{id},");
    replies.iter().find(|m| m.contains(&key)).unwrap_or_else(|| panic!("no reply to request {id}: {replies:?}"))
}

const TOOLS_LSP_INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#;
const TOOLS_LSP_SHUTDOWN: &str = r#"{"jsonrpc":"2.0","id":99,"method":"shutdown","params":null}"#;
const TOOLS_LSP_EXIT: &str = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

#[test]
fn test_bug40_fmt_keeps_parentheses_and_commas_the_grammar_needs() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

type E = | Bad
type S = { a: i64 }

fn f1(x: i64) -> i64 { return x + 1 }
fn f2(x: i64) -> i64 { return x * 2 }
fn seven() -> i64 { return 7 }
fn good() -> i64 ! E { return ok(1) }
fn bad() -> i64 ! E { return err(E.Bad) }
fn pick(flag: bool) -> (fn() -> i64) ! E {
    if flag { return ok(seven) }
    return err(E.Bad)
}
fn mk() -> (i64,) { return (9,) }

up fn main() -> i64 {
    let fns = [f1, f2]
    var i: i64 = 1
    io.println_i64((fns[i])(10))
    io.println_i64(fns[0](10))
    let t = ((1, 2), 3)
    io.println_i64((t.0).1)
    var x: i64 = 5
    let pp = &(&x)
    io.println_i64(pp.*.*)
    let one = mk()
    io.println_i64(one.0)
    let f = pick(true) catch seven
    io.println_i64(f())
    var r: i64 ! E = good()
    let p: *(i64 ! E) = &r
    io.println_i64(p.* catch 0)
    let y = if (S { a: 1 }).a == 1 { 10 } else { 20 }
    io.println_i64(y)
    match i {
        1 if (S { a: 1 }).a == 1 => io.println_i64(5)
        _ => io.println_i64(6)
    }
    let m = match i {
        1 if (S { a: 2 }).a == 2 => 50
        _ => 60
    }
    io.println_i64(m)
    var flag = true
    (if flag { good() } else { bad() }) catch 0
    let v = (if flag { bad() } else { good() }) catch 4
    io.println_i64(v)
    let big = 1e999
    io.println_i64(if big > 1.0 { 1 } else { 0 })
    return 0
}
"#;
    let formatted = tools_formatted(src);
    for kept in [
        "fn pick(flag: bool) -> (fn() -> i64) ! E {",
        "fn mk() -> (i64,) {",
        "return (9,)",
        "io.println_i64((fns[i])(10))",
        // A number is not a type, so this index needs no parentheses to be called.
        "io.println_i64(fns[0](10))",
        "io.println_i64((t.0).1)",
        "let pp = &(&x)",
        "let p: *(i64 ! E) = &r",
        "let y = if (S { a: 1 }.a == 1) { 10 } else { 20 }",
        "1 if (S { a: 1 }.a == 1) => io.println_i64(5)",
        "1 if (S { a: 2 }.a == 2) => 50",
        "\n    (if flag { good() } else { bad() }) catch 0\n",
        "let v = (if flag { bad() } else { good() }) catch 4",
        "let big = 1e999",
    ] {
        assert!(formatted.contains(kept), "expected `{kept}` in:\n{formatted}");
    }
    let (code_a, out_a) = compile_and_run_snippet("bug40_original", src);
    let (code_b, out_b) = compile_and_run_snippet("bug40_formatted", &formatted);
    assert_eq!((code_a, out_a.as_str()), (0, "20\n11\n2\n5\n9\n7\n1\n10\n5\n50\n4\n1\n"));
    assert_eq!((code_b, out_b), (code_a, out_a));
}

#[test]
fn test_bug40_fmt_parentheses_follow_the_grammar() {
    // Kept in Rust: it checks the formatter on source text.
    // The same rules away from the reported cases. These need only parse: each line is
    // written the way the formatter should leave it, and must come back unchanged.
    let src = r#"type A = (fn() -> i64) ! E

type B = fn() -> i64 ! E

type C = fn() ! E

type D = (*fn() -> i64) ! E

type F = *fn() -> i64

type G = [](i64 ! E)

type H = [2](i64 ! E)

type I = (i64 ! E) ! E

type J = i64 ! (i64 ! E)

type K = i64 ! fn() -> i64 ! E

type L = ((i64,), (i64, bool))

type M = *[(S { a: 2 }.a)]u8

fn calls(a: []fn(i64) -> i64, i: i64) -> i64 {
    let one = (a[i])(1)
    let two = (a[m.i])(1)
    let three = (a[(i, i)])(1)
    let four = (a[m[i]])(1)
    let five = a[i + 1](1)
    let six = a[i][i64](1)
    let seven = a[m.i.j](1)
    let eight = (a[i][i])(1)
    let ten = (f[i64, u8])(1)
    let eleven = (f[*u8])(1)
    let nine = a[f(i)](1)
    return one
}

fn catches(i: i64) -> i64 {
    let a = (good() catch 1) catch 2
    let b = good() catch {
        return 1
    } catch 2
    let c = good() catch bad() catch 3
    let d = (fn() -> i64 {
        return 1
    }) catch 4
    let e = (match i {
        1 => good()
        _ => bad()
    }) catch 5
    if (good() catch S { a: 1 }) {
        return 6
    }
    loop (good() catch i == S { a: 1 }.a) {
        return 7
    }
    return a
}

fn starts(c: bool, t: ((i64, i64), i64)) -> i64 {
    (if c { 1 } else { 2 })
    (match c {
        true => 1
        false => 2
    })
    (if c { t } else { t }).1 = 3
    defer (if c { 1 } else { 2 })
    match c {
        true => (if c { 1 } else { 2 })
        false => {
            {
                return 1
            }
        }
    }
    let x = ((t.0).0, (t.0).1, t.0.x, t.x.0, (1, 2).0)
    let y = (&(&(&c)), !!c, --1, ~~1, &!c, &-1)
    return 0
}
"#;
    assert_eq!(tools_formatted(src), src);

    // Parentheses that are not needed are still dropped.
    let loose = "fn f(a: [](fn(i64) -> i64), c: bool, t: (i64, i64)) -> ((i64)) ! (E) {\n    let v = ((a[0]))(1) + (t).0\n    let w = (good()) catch (0)\n    return ok((v))\n}\n";
    let tidy = tools_formatted(loose);
    assert_eq!(
        tidy,
        // `a[0](1)` would be a call with the value argument 0 (M260), so the called index keeps
        // one pair.
        "fn f(a: []fn(i64) -> i64, c: bool, t: (i64, i64)) -> i64 ! E {\n    let v = (a[0])(1) + t.0\n    let w = good() catch 0\n    return ok(v)\n}\n"
    );
}

#[test]
fn test_bug41_fmt_keeps_test_and_dll_names() {
    // Kept in Rust: it checks the formatter on source text.
    let src = "extern \"C:\\\\tools\\\\my \\\"own\\\".dll\" fn my_fn(x: i64) -> i64\n\ntest \"na\u{ef}ve caf\u{e9} says \\\"hi\\\" \\\\ \u{65e5}\u{672c}\u{8a9e}\\t\\xFF\" {\n    assert(1 == 1)\n}\n\nup fn main() -> i64 {\n    return 0\n}\n";
    let formatted = tools_formatted(src);
    // Already in the formatter's form, so not one byte of either name changes.
    assert_eq!(formatted, src);
    assert!(formatted.contains("extern \"C:\\\\tools\\\\my \\\"own\\\".dll\" fn my_fn"), "{formatted}");
    assert!(formatted.contains("test \"na\u{ef}ve caf\u{e9} says \\\"hi\\\" \\\\ \u{65e5}\u{672c}\u{8a9e}\\t\\xFF\" {"), "{formatted}");
    tools_check_ok("bug41", &formatted);

    // A name does not grow, however often it is formatted.
    let mut text = formatted;
    for _ in 0..3 {
        text = format_source(&text, "main.str").unwrap();
    }
    assert_eq!(text, src);
}

#[test]
fn test_bug42_fmt_check_passes_on_crlf_block_comment() {
    // Kept in Rust: it checks the formatter on source text.
    let lf = "/* a block comment\n   on two lines */\nup fn main() -> i64 {\n    /* and one\n       inside */\n    return 0 // done\n}\n";
    let crlf = lf.replace('\n', "\r\n");
    // The result has one kind of line end, inside the comments too, and is otherwise the
    // program it was.
    let formatted = format_source(&crlf, "main.str").unwrap();
    assert_eq!(formatted, lf);
    assert_eq!(shape_of(&crlf, "a").0, shape_of(&formatted, "b").0);
    assert_eq!(tools_formatted(lf), lf);
    tools_check_ok("bug42", &formatted);

    // `fmt --check` passes on the CRLF file as it stands, and after `fmt --write`.
    let dir = std::env::temp_dir().join(format!("strata_bug42_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("crlf.str"), &crlf).unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["fmt", "--check", "crlf.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = strata_in(&dir, None, &["fmt", "--write", "crlf.str"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fs::read_to_string(dir.join("crlf.str")).unwrap(), lf);
    let (code, _, stderr) = strata_in(&dir, None, &["fmt", "--check", "crlf.str"]);
    assert_eq!(code, 0, "{stderr}");

    // A CRLF file that does need formatting is still reported.
    fs::write(dir.join("messy.str"), "/* a\r\n   b */\r\nup fn main() -> i64 { return 0 }\r\n").unwrap();
    let (code, _, _) = strata_in(&dir, None, &["fmt", "--check", "messy.str"]);
    assert_eq!(code, 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug397_fmt_check_passes_on_crlf_raw_string() {
    // A raw string's bytes are the program's, `\r\n` among them: `fmt --write` keeps them and
    // writes `\n` everywhere else, and `fmt --check` passes on what it wrote.
    let crlf = "let TEXT = r#\"first\r\nsecond\"#\r\n\r\nup fn main() -> i64 { return TEXT.len }\r\n";
    let dir = std::env::temp_dir().join(format!("strata_bug397_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("probe.str"), crlf).unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["fmt", "--write", "probe.str"]);
    assert_eq!(code, 0, "{stderr}");
    let written = fs::read_to_string(dir.join("probe.str")).unwrap();
    assert!(written.contains("r#\"first\r\nsecond\"#\n"), "{written:?}");
    let (code, _, stderr) = strata_in(&dir, None, &["fmt", "--check", "probe.str"]);
    assert_eq!(code, 0, "{stderr}");
    // Saved with `\r\n` throughout it passes as well, its line ends being all that differs.
    fs::write(dir.join("probe.str"), written.replace("\r\n", "\n").replace('\n', "\r\n")).unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["fmt", "--check", "probe.str"]);
    assert_eq!(code, 0, "{stderr}");
    // And the file as it was first saved, its function on one line, still needs formatting.
    fs::write(dir.join("probe.str"), crlf).unwrap();
    let (code, _, _) = strata_in(&dir, None, &["fmt", "--check", "probe.str"]);
    assert_eq!(code, 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug43_fmt_match_arm_block_in_block_is_stable() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io

fn pick(n: i64) -> i64 {
    match n {
        2 => { { return 7 } }
        3 => { return 8 }
        4 => {
            // four is special: this says why
            return 9
        }
        5 => {
            return 10
            // nothing more to do for five
        }
        6 => loop {
            // inside the statement, not the arm
            return 11
        }
        _ => return 0
    }
    return 1
}

up fn main() -> i64 {
    io.println_i64(pick(2) + pick(3) * 10 + pick(4) * 100 + pick(5) * 1000 + pick(6) * 10000)
    return 0
}
"#;
    let formatted = tools_formatted(src);
    // The inner block keeps its own braces; a lone statement still loses the arm's.
    assert!(formatted.contains("        2 => {\n            {\n                return 7\n            }\n        }\n"), "{formatted}");
    assert!(formatted.contains("        3 => return 8\n"), "{formatted}");
    // A comment written inside an arm's braces stays inside them.
    assert!(
        formatted.contains("        4 => {\n            // four is special: this says why\n            return 9\n        }\n"),
        "{formatted}"
    );
    assert!(
        formatted.contains("        5 => {\n            return 10\n            // nothing more to do for five\n        }\n"),
        "{formatted}"
    );
    assert!(formatted.contains("        6 => loop {\n            // inside the statement, not the arm\n"), "{formatted}");
    let (code_a, out_a) = compile_and_run_snippet("bug43_original", src);
    let (code_b, out_b) = compile_and_run_snippet("bug43_formatted", &formatted);
    assert_eq!((code_a, out_a.as_str()), (0, "120987\n"));
    assert_eq!((code_b, out_b), (code_a, out_a));
}

#[test]
fn test_bug44_lsp_completion_on_a_line_with_non_ascii_text() {
    // Kept in Rust: it talks to the language server as an editor does.
    let uri = "file:///bug44.str";
    let text = "// \u{65e5}\u{672c}\u{8a9e}.\nuse std.io\n\nfn twice(x: i64) -> i64 {\n    return x * 2\n}\n\nup fn main() -> i64 {\n    io.print(\"\u{65e5}\u{672c}\u{8a9e}\"); tw\n    return 0\n}\n";
    let mut messages = vec![TOOLS_LSP_INIT.to_string(), tools_lsp_open(uri, text)];
    // Every column of the comment line, among them the ones inside a character's bytes.
    for character in 0..12 {
        messages.push(tools_lsp_at(100 + character, "completion", uri, 0, character, ""));
    }
    // Just after `tw`, which the editor counts as column 23 and is byte 29.
    messages.push(tools_lsp_at(2, "completion", uri, 8, 23, ""));
    messages.push(TOOLS_LSP_SHUTDOWN.to_string());
    messages.push(TOOLS_LSP_EXIT.to_string());
    let replies = tools_lsp_session(&messages);

    for character in 0..12 {
        assert!(tools_lsp_reply(&replies, 100 + character).contains("\"result\":["), "{replies:?}");
    }
    let completion = tools_lsp_reply(&replies, 2);
    assert!(completion.contains("\"label\":\"twice\""), "{completion}");
    assert!(!completion.contains("\"label\":\"main\""), "the prefix `tw` was not seen: {completion}");
    assert!(tools_lsp_reply(&replies, 99).contains("\"result\":null"));
}

#[test]
fn test_bug45_lsp_positions_are_utf16_columns() {
    // Kept in Rust: it talks to the language server as an editor does.
    let uri = "file:///bug45.str";
    // `twice` is called at column 39 of all three lines as the editor counts. In bytes it
    // is at 51 on the first, where each character is three bytes and one UTF-16 unit, and
    // at 41 on the second, where the one character is four bytes and two units.
    let text = "use std.io\n\nfn twice(x: i64) -> i64 {\n    return x * 2\n}\n\nup fn main() -> i64 {\n    io.print(\"\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}\"); io.println_i64(twice(3))\n    io.print(\"abc\u{1f600}d\"); io.println_i64(twice(3))\n    io.print(\"abcdef\"); io.println_i64(twice(3))\n    return 0\n}\n";
    let at = |line: usize, start: usize, end: usize| {
        format!("\"start\":{{\"line\":{line},\"character\":{start}}},\"end\":{{\"line\":{line},\"character\":{end}}}")
    };
    let mut messages = vec![TOOLS_LSP_INIT.to_string(), tools_lsp_open(uri, text)];
    for (n, line) in [7, 8, 9].into_iter().enumerate() {
        messages.push(tools_lsp_at(10 + n, "hover", uri, line, 41, ""));
        messages.push(tools_lsp_at(20 + n, "definition", uri, line, 41, ""));
        // Just inside the call's parentheses.
        messages.push(tools_lsp_at(30 + n, "signatureHelp", uri, line, 45, ""));
    }
    messages.push(tools_lsp_at(2, "references", uri, 2, 4, r#","context":{"includeDeclaration":true}"#));
    messages.push(tools_lsp_at(3, "rename", uri, 7, 41, r#","newName":"dbl""#));
    messages.push(format!(
        r#"{{"jsonrpc":"2.0","id":4,"method":"textDocument/inlayHint","params":{{"textDocument":{{"uri":"{uri}"}},"range":{{"start":{{"line":0,"character":0}},"end":{{"line":12,"character":0}}}}}}}}"#
    ));
    messages.push(TOOLS_LSP_SHUTDOWN.to_string());
    messages.push(TOOLS_LSP_EXIT.to_string());
    let replies = tools_lsp_session(&messages);

    for n in 0..3 {
        let hover = tools_lsp_reply(&replies, 10 + n);
        assert!(hover.contains("fn twice(x: i64) -> i64"), "hover on line {}: {hover}", 7 + n);
        let definition = tools_lsp_reply(&replies, 20 + n);
        // The definition's range is the name `twice` (since the fix for 93), not `fn tw`.
        assert!(definition.contains(&at(2, 3, 8)), "definition from line {}: {definition}", 7 + n);
        let help = tools_lsp_reply(&replies, 30 + n);
        assert!(help.contains("fn twice(x: i64) -> i64"), "signature help on line {}: {help}", 7 + n);
    }
    for id in [2, 3] {
        let found = tools_lsp_reply(&replies, id);
        for line in [7, 8, 9] {
            assert!(found.contains(&at(line, 39, 44)), "request {id}, line {line}: {found}");
        }
        assert!(found.contains(&at(2, 3, 8)), "request {id}: {found}");
    }
    assert_eq!(tools_lsp_reply(&replies, 3).matches("\"newText\":\"dbl\"").count(), 4);
    let hints = tools_lsp_reply(&replies, 4);
    for line in [7, 8, 9] {
        assert!(hints.contains(&format!("\"position\":{{\"line\":{line},\"character\":45}}")), "line {line}: {hints}");
    }

    // An error after non-ASCII text is reported where the editor shows it.
    let broken = "up fn main() -> i64 {\n    let s = \"\u{65e5}\u{672c}\u{8a9e}\" @\n    return 0\n}\n";
    let replies = tools_lsp_session(&[
        TOOLS_LSP_INIT.to_string(),
        tools_lsp_open(uri, broken),
        TOOLS_LSP_SHUTDOWN.to_string(),
        TOOLS_LSP_EXIT.to_string(),
    ]);
    let diagnostics = replies.iter().find(|m| m.contains("publishDiagnostics")).expect("diagnostics");
    assert!(diagnostics.contains(&at(1, 18, 19)) && diagnostics.contains("unexpected character '@'"), "{diagnostics}");

    // The edit that replaces a whole document ends at the last line's length as the editor
    // counts it, and a test's name is shown as it is written.
    let untidy = "test \"na\u{ef}ve caf\u{e9}\" { assert(1 == 1) }\n// \u{65e5}\u{672c}\u{8a9e}";
    let replies = tools_lsp_session(&[
        TOOLS_LSP_INIT.to_string(),
        tools_lsp_open(uri, untidy),
        format!(r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/formatting","params":{{"textDocument":{{"uri":"{uri}"}},"options":{{"tabSize":4,"insertSpaces":true}}}}}}"#),
        format!(r#"{{"jsonrpc":"2.0","id":3,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#),
        TOOLS_LSP_SHUTDOWN.to_string(),
        TOOLS_LSP_EXIT.to_string(),
    ]);
    let edit = tools_lsp_reply(&replies, 2);
    assert!(edit.contains("\"end\":{\"line\":1,\"character\":6}"), "{edit}");
    assert!(edit.contains("test \\\"na\u{ef}ve caf\u{e9}\\\" {\\n"), "{edit}");
    let symbols = tools_lsp_reply(&replies, 3);
    assert!(symbols.contains("\"name\":\"test \\\"na\u{ef}ve caf\u{e9}\\\"\""), "{symbols}");
}

#[test]
fn test_bug46_lsp_does_not_answer_notifications() {
    // Kept in Rust: it talks to the language server as an editor does.
    let replies = tools_lsp_session(&[
        TOOLS_LSP_INIT.to_string(),
        // Notifications: neither has an id of its own, whatever its parameters hold.
        r#"{"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":4242}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":"abc"}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"workspace/didChangeConfiguration","params":{"settings":{"id":7}}}"#.to_string(),
        // Requests: answered under their own id, not one found in their parameters.
        r#"{"jsonrpc":"2.0","method":"strata/unknown","params":{"id":5},"id":8}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":"req-9","method":"strata/unknown","params":{"id":6}}"#.to_string(),
        TOOLS_LSP_SHUTDOWN.to_string(),
        TOOLS_LSP_EXIT.to_string(),
    ]);
    assert_eq!(replies.len(), 4, "{replies:?}");
    assert!(replies[0].contains("\"id\":1,") && replies[0].contains("\"capabilities\""), "{replies:?}");
    assert!(replies[1].contains("\"id\":8,") && replies[1].contains("-32601"), "{replies:?}");
    assert!(replies[2].contains("\"id\":\"req-9\",") && replies[2].contains("-32601"), "{replies:?}");
    assert!(replies[3].contains("\"id\":99,") && replies[3].contains("\"result\":null"), "{replies:?}");
    assert!(!replies.iter().any(|m| m.contains("4242") || m.contains("abc") || m.contains("cancelRequest")), "{replies:?}");
}

#[test]
fn test_bug47_doc_prints_types_as_they_are_written() {
    // Kept in Rust: it talks to the language server as an editor does.
    let src = "up let SIZE: i64 = 16\nup type E = | Bad\nup type S = { a: *(i64 ! E), b: [SIZE * 2]u8 }\nup fn fill(buf: *[SIZE]u8) { }\nup fn pick() -> (fn() -> i64) ! E { return err(E.Bad) }\nup fn one() -> (i64,) { return (1,) }\nup fn many(a: [](i64 ! E), b: (i64, bool)) -> i64 ! E { return ok(1) }\nup extern \"C:\\\\tools\\\\my.dll\" fn my_fn(x: i64) -> i64\n";
    tools_check_ok("bug47", &format!("{src}up fn main() -> i64 {{ return 0 }}\n"));
    let md = strata::docgen::generate_markdown(src, "types.str", "types", false).expect("docgen");
    for shown in [
        "up fn fill(buf: *[SIZE]u8)\n",
        "up fn pick() -> (fn() -> i64) ! E\n",
        "up fn one() -> (i64,)\n",
        "up fn many(a: [](i64 ! E), b: (i64, bool)) -> i64 ! E\n",
        "    a: *(i64 ! E),\n",
        "    b: [SIZE * 2]u8,\n",
        "up extern \"C:\\\\tools\\\\my.dll\" fn my_fn(x: i64) -> i64`",
    ] {
        assert!(md.contains(shown), "expected {shown:?} in:\n{md}");
    }
    assert!(!md.contains("[const]"), "{md}");

    // The editor's signature help shows the same types.
    let uri = "file:///bug47.str";
    let text = format!("{src}up fn main() -> i64 {{\n    fill(null)\n    many(null, (1, true))\n    return 0\n}}\n");
    let replies = tools_lsp_session(&[
        TOOLS_LSP_INIT.to_string(),
        tools_lsp_open(uri, &text),
        tools_lsp_at(2, "signatureHelp", uri, 9, 9, ""),
        tools_lsp_at(3, "signatureHelp", uri, 10, 9, ""),
        TOOLS_LSP_SHUTDOWN.to_string(),
        TOOLS_LSP_EXIT.to_string(),
    ]);
    let help = tools_lsp_reply(&replies, 2);
    assert!(help.contains("\"label\":\"up fn fill(buf: *[SIZE]u8)\""), "{help}");
    let help = tools_lsp_reply(&replies, 3);
    assert!(help.contains("\"label\":\"up fn many(a: [](i64 ! E), b: (i64, bool)) -> i64 ! E\""), "{help}");
    assert!(help.contains("{\"label\":\"a: [](i64 ! E)\"}"), "{help}");
}

#[test]
fn test_bug48_check_json_reports_warnings() {
    // Kept in Rust: it checks `strata check` as a user runs it.
    let dir = std::env::temp_dir().join(format!("strata_bug48_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("warns.str"), "up fn main() -> i64 {\n    let unused = 5\n    return 0\n}\n").unwrap();
    fs::write(dir.join("clean.str"), "up fn main() -> i64 {\n    return 0\n}\n").unwrap();
    fs::write(dir.join("wrong.str"), "up fn main() -> i64 {\n    return missing\n}\n").unwrap();

    // Plain `check` shows the warning, so `--json` has to carry it too.
    let (code, _, stderr) = strata_in(&dir, None, &["check", "warns.str"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("warning: unused variable 'unused'"), "{stderr}");
    let (code, stdout, stderr) = strata_in(&dir, None, &["check", "--json", "warns.str"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.starts_with("{\"ok\":true,\"diagnostics\":[{\"file\":\""), "{stdout}");
    assert!(
        stdout.contains("\"line\":2,\"col\":5,") && stdout.contains("\"message\":\"unused variable 'unused'") && stdout.contains("\"severity\":\"warning\""),
        "{stdout}"
    );
    assert_eq!(stdout.matches("\"severity\"").count(), 1, "{stdout}");
    assert_eq!(stderr, "", "the JSON is the whole report");

    // Nothing to report is still the empty list, and an error is still an error.
    let (code, stdout, _) = strata_in(&dir, None, &["check", "--json", "clean.str"]);
    assert_eq!((code, stdout.as_str()), (0, "{\"ok\":true,\"diagnostics\":[]}\n"));
    let (code, stdout, _) = strata_in(&dir, None, &["check", "--json", "wrong.str"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.starts_with("{\"ok\":false,\"diagnostics\":[{\"file\":\""), "{stdout}");
    assert!(stdout.contains("\"line\":2,") && stdout.contains("undefined symbol 'missing'") && stdout.contains("\"severity\":\"error\""), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

// ===== regress: std (BUGS 62-76, 81, 82) =====

/// Compile `src` (with the run-time checks of `--debug` when `debug` is set) and run it in
/// an empty folder of its own, which is removed afterwards. `setup` can add arguments and
/// environment variables. Returns the exit code, standard output and error output; a
/// program still running after two minutes is stopped and reported with code -99.
fn std_regress_run(name: &str, src: &str, debug: bool, setup: &dyn Fn(&mut Command)) -> (i32, String, String) {
    let mode = if debug { "dbg" } else { "rel" };
    let dir = std::env::temp_dir().join(format!("strata_stdfix_{}_{}_{}", name, mode, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    let src_path = dir.join("main.str");
    fs::write(&src_path, src).unwrap();
    let built = if debug {
        strata::compile_file_debug(&src_path, Some(std_dir()))
    } else {
        compile_file(&src_path, Some(std_dir()))
    };
    let built = built.unwrap_or_else(|e| panic!("{name} ({mode}): compile failed: {e}"));
    let exe = dir.join("prog.exe");
    fs::write(&exe, &built.link.exe_bytes).unwrap();

    let out_path = dir.join("stdout.txt");
    let err_path = dir.join("stderr.txt");
    let mut cmd = Command::new(&exe);
    cmd.current_dir(&work)
        .stdin(std::process::Stdio::null())
        .stdout(fs::File::create(&out_path).unwrap())
        .stderr(fs::File::create(&err_path).unwrap());
    setup(&mut cmd);
    let mut child = cmd.spawn().expect("start the program");
    let started = std::time::Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().expect("wait for the program") {
            break status.code().unwrap_or(-1);
        }
        if started.elapsed() > std::time::Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            break -99;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    drop(cmd);
    let stdout = String::from_utf8_lossy(&fs::read(&out_path).unwrap()).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&fs::read(&err_path).unwrap()).replace("\r\n", "\n");
    let _ = fs::remove_dir_all(&dir);
    (code, stdout, stderr)
}

/// Run `src` as a release and as a `--debug` program. Both must exit with 0 and print the
/// same; what they printed is returned.
fn std_regress_both_with(name: &str, src: &str, setup: &dyn Fn(&mut Command)) -> String {
    let (code, stdout, stderr) = std_regress_run(name, src, false, setup);
    assert_eq!(code, 0, "{name} (release)\nstdout: {stdout}\nstderr: {stderr}");
    let (dcode, dstdout, dstderr) = std_regress_run(name, src, true, setup);
    assert_eq!(dcode, 0, "{name} (--debug)\nstdout: {dstdout}\nstderr: {dstderr}");
    assert_eq!(stdout, dstdout, "{name}: release and --debug print different things");
    stdout
}

fn std_regress_both(name: &str, src: &str) -> String {
    std_regress_both_with(name, src, &|_| {})
}

#[test]
fn test_bug65_env_args_backslash_and_quote_rules() {
    // Kept in Rust: the program is started with a raw command line, which only the harness can write.
    // `\"` used to switch quoting on, so one such argument swallowed all that followed.
    // The rules are those of the Microsoft C runtime.
    use std::os::windows::process::CommandExt;
    let src = r#"
use std.io
use std.mem
use std.vec
use std.env

up fn main() -> i64 {
    var a = mem.Arena.pages(65536)
    var argv = env.args(&a)
    loop i in 1..argv.len {
        io.print("[")
        io.print(argv.ptr[i])
        io.print("]")
    }
    io.println("")
    return 0
}
"#;
    // The text after the program name, exactly as the program receives it, and its arguments.
    let cases: [(&str, &str); 16] = [
        (r#"one "two words" three"#, "[one][two words][three]"),
        (r#""q\"uote" second third"#, r#"[q"uote][second][third]"#),
        (r#"x\"y z"#, r#"[x"y][z]"#),
        (r#"a\\b c\d"#, r#"[a\\b][c\d]"#),
        (r#""a\\" b"#, r#"[a\][b]"#),
        (r#""a\\\" b" c"#, r#"[a\" b][c]"#),
        (r#"a\\\"b c"#, r#"[a\"b][c]"#),
        (r#"\\\\"a b" c"#, r#"[\\a b][c]"#),
        (r#""C:\dir with space\\" next"#, r#"[C:\dir with space\][next]"#),
        (r#""C:\dir with space\" next"#, r#"[C:\dir with space" next]"#),
        (r#"trailing\\"#, r#"[trailing\\]"#),
        (r#""" x"#, "[][x]"),
        (r#"a "" b"#, "[a][][b]"),
        (r#""a""b" c"#, r#"[a"b][c]"#),
        (r#"a"b c"d e"#, "[ab cd][e]"),
        ("tab\tsep  two", "[tab][sep][two]"),
    ];
    for (i, (tail, want)) in cases.iter().enumerate() {
        let name = format!("bug65_env_args_{i}");
        let got = std_regress_both_with(&name, src, &|cmd: &mut Command| {
            cmd.raw_arg(tail);
        });
        assert_eq!(got, format!("{want}\n"), "command line tail: {tail}");
    }
}

/// A program that prints each `path` result in brackets, one per line.
fn std_regress_path_program(calls: &[&str]) -> String {
    let mut src = String::from("use std.io\nuse std.mem\nuse std.path\n\nup fn main() -> i64 {\n    var a = mem.Arena.pages(65536)\n");
    for call in calls {
        src.push_str(&format!("    io.print(\"[\")\n    io.print({call})\n    io.println(\"]\")\n"));
    }
    src.push_str("    return 0\n}\n");
    src
}

#[test]
fn test_bug69_path_join_keeps_a_root_separator() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // join("/", "etc") gave "etc": the root itself was trimmed as a trailing separator.
    let src = std_regress_path_program(&[
        r#"path.join("/", "etc", &a)"#,
        r#"path.join("\\", "etc", &a)"#,
        r#"path.join("//", "etc", &a)"#,
        r#"path.join("/usr", "bin", &a)"#,
        r#"path.join("/usr//", "bin", &a)"#,
        r#"path.join("C:\\", "x", &a)"#,
        r#"path.join("C:\\\\", "x", &a)"#,
        r#"path.join("a\\", "b", &a)"#,
        r#"path.join("", "b", &a)"#,
        r#"path.join("a", "", &a)"#,
        r#"path.join("a", "/b", &a)"#,
        r#"path.join("\\\\srv\\share\\", "x", &a)"#,
    ]);
    let want = "[/etc]\n[\\etc]\n[/etc]\n[/usr\\bin]\n[/usr\\bin]\n[C:\\x]\n[C:\\x]\n[a\\b]\n[b]\n[a]\n[/b]\n[\\\\srv\\share\\x]\n";
    assert_eq!(std_regress_both("bug69_path_join", &src), want);
}

#[test]
fn test_bug70_path_normalize_keeps_the_unc_prefix() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // "\\server\share" lost one of its two leading separators and so named a folder on
    // the current drive.
    let src = std_regress_path_program(&[
        r#"path.normalize("\\\\server\\share", &a)"#,
        r#"path.normalize("\\\\server\\share\\docs\\..\\x.txt", &a)"#,
        r#"path.normalize("//server/share/a/./b/", &a)"#,
        r#"path.normalize("\\\\server\\share\\..\\..\\x", &a)"#,
        r#"path.normalize("\\\\.\\pipe\\a\\..\\name", &a)"#,
        r#"path.normalize("\\\\?\\C:\\a\\..\\b", &a)"#,
        r#"path.normalize("\\\\server", &a)"#,
        r#"path.normalize("\\a\\..\\..\\b", &a)"#,
        r#"path.normalize("/", &a)"#,
        r#"path.normalize("\\\\\\a\\b", &a)"#,
        r#"path.normalize("C:\\a\\.\\b\\..\\c", &a)"#,
        r#"path.normalize("a/b/../../../c", &a)"#,
        r#"path.normalize("./", &a)"#,
    ]);
    let want = "[\\\\server\\share]\n[\\\\server\\share\\x.txt]\n[\\\\server\\share\\a\\b]\n[\\\\server\\share\\x]\n\
[\\\\.\\pipe\\name]\n[\\\\?\\C:\\b]\n[\\\\server]\n[\\b]\n[\\]\n[\\a\\b]\n[C:\\a\\c]\n[..\\c]\n[.]\n";
    assert_eq!(std_regress_both("bug70_path_normalize", &src), want);
}

#[test]
fn test_bug82_path_stem_of_dot_dot() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // stem("..") gave "." (the second dot was taken for the start of an extension), and
    // with_ext("..", "") turned the parent directory into the current one.
    let src = std_regress_path_program(&[
        r#"path.stem("..")"#,
        r#"path.stem(".")"#,
        r#"path.stem(".gitignore")"#,
        r#"path.stem("a.txt")"#,
        r#"path.stem("dir/a.tar.gz")"#,
        r#"path.stem("a/..")"#,
        r#"path.stem("a\\..\\")"#,
        r#"path.stem("noext")"#,
        r#"path.extension("..")"#,
        r#"path.extension(".")"#,
        r#"path.extension("a.txt")"#,
        r#"path.extension(".gitignore")"#,
        r#"path.with_ext("..", "", &a)"#,
        r#"path.with_ext("a/..", "", &a)"#,
        r#"path.with_ext("a.txt", "md", &a)"#,
        r#"path.with_ext("d/a.txt", "", &a)"#,
        r#"path.with_ext(".gitignore", "bak", &a)"#,
    ]);
    let want = "[..]\n[.]\n[.gitignore]\n[a]\n[a.tar]\n[..]\n[..]\n[noext]\n[]\n[]\n[txt]\n[]\n[..]\n[a/..]\n[a.md]\n[d/a]\n[.gitignore.bak]\n";
    assert_eq!(std_regress_both("bug82_path_stem", &src), want);
}

// ===== regress: found while fixing (BUGS 83) =====

#[test]
fn test_bug83_symbols_spell_a_test_name_as_written() {
    // Kept in Rust: it checks what the compiler tells editors about a source file.
    let syms = strata::ide::extract_symbols_json("test \"naïve café\" {\n    assert(1 == 1)\n}\n", "t.str")
        .expect("symbols");
    assert!(syms.contains("\"name\":\"naïve café\",\"kind\":\"test\""), "{syms}");
}


// ===== regress: project and linker (BUGS 49-61, 77-80) =====

/// Write a package for a regression test: its manifest and its source files.
fn regress_package(root: &Path, manifest: &str, files: &[(&str, &str)]) {
    tooling_put(&root.join("strata.toml"), manifest);
    for (file, text) in files {
        tooling_put(&root.join(file), text);
    }
}

/// Write a linked program into `dir` and run it. Returns its exit code and standard output.
fn regress_run_linked(dir: &Path, name: &str, exe: &[u8]) -> (i32, String) {
    let path = dir.join(name);
    fs::write(&path, exe).unwrap();
    let out = Command::new(&path).output().expect("run the linked program");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"))
}

#[test]
fn test_bug49_kit_imports_its_own_modules_by_kit_name() {
    // Kept in Rust: it checks `strata kit`, `strata check`, `strata test` as a user runs them.
    let dir = locate_test_dir("bug49");
    let store = dir.join("store");
    let run = |at: &Path, args: &[&str]| strata_with_store(at, &store, args);
    let kit = dir.join("mykit");
    let one = "up fn one() -> i64 {\n    return 1\n}\n";
    regress_package(
        &kit,
        "[package]\nname = \"mykit\"\nversion = \"1.0\"\nkind = \"kit\"\n",
        &[
            ("src/core.str", one),
            (
                "src/sub/extra.str",
                "use kit.mykit.core\n\nup fn two() -> i64 {\n    return core.one() + 1\n}\n\ntest \"two\" {\n    assert(two() == 2)\n}\n",
            ),
        ],
    );

    // The kit names its own modules as code that uses it does, whatever is done with it.
    let (code, stdout, stderr) = run(&kit, &["check"]);
    assert_eq!(
        (code, stdout.as_str()),
        (0, "OK: kit mykit (2 modules) passed typecheck and bottom-up visibility checks\n"),
        "{stderr}"
    );
    let (code, _, stderr) = run(&kit, &["build"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, stdout, stderr) = run(&kit, &["test"]);
    assert_eq!((code, stdout.as_str()), (0, "test two ... ok\n1 test(s) passed.\n"), "{stderr}");
    let (code, _, stderr) = run(&kit, &["check", "src/sub/extra.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = run(&kit, &["kit", "pack", "-o", "../packed"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(dir.join("packed").join("src").join("sub").join("extra.str").is_file());

    // Installed, the same import means the same thing to a program.
    let (code, _, stderr) = run(&dir, &["kit", "install", "packed"]);
    assert_eq!(code, 0, "{stderr}");
    regress_package(
        &dir.join("app"),
        "[package]\nname = \"app\"\n\n[dependencies]\nmykit = \"1.0\"\n",
        &[(
            "src/main.str",
            "use std.io\nuse kit.mykit.sub.extra\n\nup fn main() -> i64 {\n    io.println_i64(extra.two())\n    return 0\n}\n",
        )],
    );
    let (code, stdout, stderr) = run(&dir.join("app"), &["run"]);
    assert_eq!((code, stdout.as_str()), (0, "2\n"), "{stderr}");

    // A kit's name still comes from one place only. It is not a shipped kit's name ...
    let text = dir.join("text");
    regress_package(&text, "[package]\nname = \"text\"\nkind = \"kit\"\n", &[("src/core.str", one)]);
    let (code, _, stderr) = run(&text, &["check"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("kit text ships with the toolchain, so this kit cannot have that name"), "{stderr}");
    // ... and the kit does not depend on an installed kit of its own name.
    tooling_put(
        &kit.join("strata.toml"),
        "[package]\nname = \"mykit\"\nversion = \"2.0\"\nkind = \"kit\"\n\n[dependencies]\nmykit = \"1.0\"\n",
    );
    let (code, _, stderr) = run(&kit, &["check"]);
    assert_eq!(code, 1);
    assert!(
        stderr.contains("kit mykit is this kit and also an installed kit (mykit 1.0) that it depends on"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug50_project_test_resolves_imports_from_the_program_folder() {
    // Kept in Rust: it checks how the compiler finds and builds projects.
    use strata::driver::{BuildRequest, Product, build};
    let dir = locate_test_dir("bug50");
    let store = dir.join("store");
    let app = dir.join("up1");
    let run = |args: &[&str]| strata_with_store(&app, &store, args);
    regress_package(
        &app,
        "[package]\nname = \"up1\"\n",
        &[
            (
                "src/main.str",
                "use std.io\nuse util.helper\n\nup fn main() -> i64 {\n    io.println_i64(helper.h())\n    return 0\n}\n",
            ),
            ("src/model.str", "up fn m() -> i64 {\n    return 1\n}\n"),
            (
                "src/util/helper.str",
                "use model\n\nup fn h() -> i64 {\n    return 10 + model.m()\n}\n\ntest \"h\" {\n    assert(h() == 11)\n}\n",
            ),
        ],
    );

    // `helper` is in a subfolder and imports `model`, which is beside the entry file. That
    // resolves when the program is built, and so it does when `helper`'s tests are.
    let (code, stdout, stderr) = run(&["run"]);
    assert_eq!((code, stdout.as_str()), (0, "11\n"), "{stderr}");
    let (code, stdout, stderr) = run(&["test"]);
    assert_eq!((code, stdout.as_str()), (0, "test h ... ok\n1 test(s) passed.\n"), "{stderr}");
    assert!(stderr.contains("Testing  src\\util\\helper.str"), "{stderr}");
    let (code, _, stderr) = run(&["test", "--debug"]);
    assert_eq!(code, 0, "{stderr}");
    // Checking or linting the one file resolves the import the same way.
    let (code, _, stderr) = run(&["check", "src/util/helper.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = run(&["lint", "src/util/helper.str"]);
    assert_eq!(code, 0, "{stderr}");

    // The program's folder is the import root for any file of the project, and a request that
    // names it resolves the import whichever file it starts from.
    let helper = app.join("src").join("util").join("helper.str");
    let root = strata::project::import_root_for(&helper).expect("the file is in a project");
    assert_eq!(fs::canonicalize(&root).unwrap(), fs::canonicalize(app.join("src")).unwrap());
    let request = BuildRequest {
        libraries: strata::project::libraries_for(&helper).unwrap(),
        root: Some(root),
        ..BuildRequest::new(&helper, Product::Check { needs_main: false })
    };
    if let Err(e) = build(&request) {
        panic!("{e}");
    }

    // A kit's modules are loaded by programs elsewhere, so a kit has no such folder; nor has
    // a file that is in no project.
    let kit = dir.join("shapes");
    regress_package(&kit, "[package]\nname = \"shapes\"\nkind = \"kit\"\n", &[("src/sub/area.str", "up fn one() -> i64 {\n    return 1\n}\n")]);
    assert_eq!(strata::project::import_root_for(&kit.join("src").join("sub").join("area.str")), None);
    tooling_put(&dir.join("loose.str"), "up fn main() -> i64 {\n    return 0\n}\n");
    assert_eq!(strata::project::import_root_for(&dir.join("loose.str")), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug51_new_leaves_an_existing_source_file_alone() {
    // Kept in Rust: it checks `strata new` as a user runs it.
    let dir = locate_test_dir("bug51");
    let mine = "use std.io\n// my own work, not yet a project\nup fn main() -> i64 {\n    io.println(\"mine\")\n    return 0\n}\n";
    let main = dir.join("myapp").join("src").join("main.str");
    tooling_put(&main, mine);
    let (code, _, stderr) = strata_in(&dir, None, &["new", "myapp"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("myapp already holds a src\\main.str"), "{stderr}");
    assert_eq!(fs::read_to_string(&main).unwrap(), mine);
    assert!(!dir.join("myapp").join("strata.toml").exists());

    // The same for a kit's starter module.
    let core = dir.join("shapes").join("src").join("core.str");
    tooling_put(&core, "// mine too\n");
    let (code, _, stderr) = strata_in(&dir, None, &["new", "--kit", "shapes"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("shapes already holds a src\\core.str"), "{stderr}");
    assert_eq!(fs::read_to_string(&core).unwrap(), "// mine too\n");
    assert!(!dir.join("shapes").join("strata.toml").exists());

    // A folder holding other things is still made into a project, and they are left as they are.
    let other = dir.join("fresh").join("src").join("other.str");
    tooling_put(&other, "// other\n");
    let (code, _, stderr) = strata_in(&dir, None, &["new", "fresh"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(dir.join("fresh").join("strata.toml").is_file() && dir.join("fresh").join("src").join("main.str").is_file());
    assert_eq!(fs::read_to_string(&other).unwrap(), "// other\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug52_std_import_never_falls_back_to_a_project_file() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let helper = "up fn helper() -> i64 {\n    return 66\n}\n";
    let dir = write_project("bug52", &[("std.str", helper)]);
    let main = dir.join("main.str");

    // `std.helper` is no module of the standard library. A file of the project's own named
    // `std.str` does not stand in for it, under the name or under another.
    for (import, call) in [("use std.helper", "helper()"), ("use std.helper as h", "h()")] {
        fs::write(&main, format!("{import}\n\nup fn main() -> i64 {{\n    return {call}\n}}\n")).unwrap();
        let err = check_file(&main, Some(std_dir())).unwrap_err();
        assert!(err.message.contains("cannot resolve module 'std.helper'"), "{import}: {err}");
        assert_eq!(err.span.line, 1, "{import}");
    }

    // A lone `std` is an ordinary name, and that file is imported by it.
    fs::write(&main, "use std\n\nup fn main() -> i64 {\n    return std.helper()\n}\n").unwrap();
    assert_eq!(compile_and_run_file(&main).0, 66);
    // One thing out of a module of the library is still found there.
    fs::write(&main, "use std.io.println\n\nup fn main() -> i64 {\n    println(\"from the library\")\n    return 66\n}\n").unwrap();
    assert_eq!(compile_and_run_file(&main), (66, "from the library\n".to_string()));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug53_bench_sees_the_kits_of_the_project() {
    // Kept in Rust: it checks `strata bench` as a user runs it.
    let ws = locate_test_dir("bug53");
    let store = ws.join("store");
    tooling_put(&ws.join("strata.toml"), "[workspace]\nmembers = [\"app\", \"kits/shapes\"]\n");
    regress_package(
        &ws.join("app"),
        "[package]\nname = \"app\"\n",
        &[(
            "src/main.str",
            "use std.io\nuse kit.shapes.area\n\nup fn main() -> i64 {\n    io.println_i64(area.square(6))\n    return 0\n}\n",
        )],
    );
    regress_package(
        &ws.join("kits").join("shapes"),
        "[package]\nname = \"shapes\"\nkind = \"kit\"\n",
        &[("src/area.str", "up fn square(side: i64) -> i64 {\n    return side * side\n}\n")],
    );

    // The file is built for a benchmark as `run` builds it: with the workspace's kit.
    let (code, stdout, stderr) = strata_with_store(&ws, &store, &["run", "app/src/main.str"]);
    assert_eq!((code, stdout.as_str()), (0, "36\n"), "{stderr}");
    for (at, file) in [(ws.clone(), "app/src/main.str"), (ws.join("app"), "src/main.str")] {
        let (code, stdout, stderr) = strata_with_store(&at, &store, &["bench", file, "--runs", "2"]);
        assert_eq!(code, 0, "{file}: {stderr}");
        assert!(stdout.starts_with(&format!("Strata Benchmark: {file}\n")), "{stdout}");
        assert!(stdout.contains("  Compile:  ") && stdout.contains("  Binary:   ") && stdout.contains(" (2 runs)\n"), "{stdout}");
    }

    // A program that does not end well is still not timed.
    tooling_put(&ws.join("app").join("src").join("fails.str"), "up fn main() -> i64 {\n    return 3\n}\n");
    let (code, _, stderr) = strata_with_store(&ws, &store, &["bench", "app/src/fails.str"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("benchmark exited with non-zero status: Some(3)"), "{stderr}");
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn test_bug54_test_runs_an_entry_file_outside_src() {
    // Kept in Rust: it checks `strata check`, `strata test` as a user runs them.
    let dir = locate_test_dir("bug54");
    let store = dir.join("store");
    let run = |at: &Path| strata_with_store(at, &store, &["test"]);
    let main = |expected: i64| {
        format!(
            "use std.io\n\nfn two() -> i64 {{\n    return 2\n}}\n\ntest \"two\" {{\n    assert(two() == {expected})\n}}\n\nup fn main() -> i64 {{\n    io.println_i64(two())\n    return 0\n}}\n"
        )
    };
    let passed = "test two ... ok\n1 test(s) passed.\n";

    // The entry file is beside the manifest, and there is no `src` folder at all.
    let flat = dir.join("flat");
    regress_package(&flat, "[package]\nname = \"flat\"\nentry = \"main.str\"\n", &[("main.str", main(2).as_str())]);
    let (code, stdout, stderr) = run(&flat);
    assert_eq!((code, stdout.as_str()), (0, passed), "{stderr}");
    assert!(stderr.contains("Testing  main.str\n"), "{stderr}");

    // Its tests are run, not merely found: one that fails makes the command fail.
    tooling_put(&flat.join("main.str"), &main(3));
    let (code, stdout, _) = run(&flat);
    assert_ne!(code, 0);
    assert!(stdout.contains("test two ... FAILED") && stdout.contains("0 passed, 1 failed."), "{stdout}");

    // With a `src` folder as well, the files there are run too.
    tooling_put(&flat.join("main.str"), &main(2));
    tooling_put(&flat.join("src").join("extra.str"), "test \"extra\" {\n    assert(1 + 1 == 2)\n}\n");
    let (code, stdout, stderr) = run(&flat);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, format!("{passed}test extra ... ok\n1 test(s) passed.\n"));

    // An entry file under `src` is one of the files there, and is run once.
    let usual = dir.join("usual");
    regress_package(&usual, "[package]\nname = \"usual\"\nentry = \"SRC/Main.str\"\n", &[("src/main.str", main(2).as_str())]);
    let (code, stdout, stderr) = run(&usual);
    assert_eq!((code, stdout.as_str()), (0, passed), "{stderr}");

    // A kit with no `src` folder has nothing to test or check, and says so.
    let empty = dir.join("empty");
    regress_package(&empty, "[package]\nname = \"empty\"\nkind = \"kit\"\n", &[]);
    let (code, _, stderr) = run(&empty);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("No tests"), "{stderr}");
    let (code, _, stderr) = strata_with_store(&empty, &store, &["check"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("kit empty has no modules under src"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug55_workspace_members_named_alike_but_for_case_are_refused() {
    // Kept in Rust: it checks `strata check` as a user runs it.
    let ws = locate_test_dir("bug55");
    let store = ws.join("store");
    let main = "up fn main() -> i64 {\n    return 0\n}\n";
    tooling_put(&ws.join("strata.toml"), "[workspace]\nmembers = [\"one\", \"two\"]\n");
    regress_package(&ws.join("one"), "[package]\nname = \"Tool\"\n", &[("src/main.str", main)]);
    regress_package(&ws.join("two"), "[package]\nname = \"tool\"\n", &[("src/main.str", main)]);

    // Both would build into `build\tool`, which Windows takes for the same folder as `build\Tool`.
    for args in [&["build"][..], &["check"], &["build", "-p", "tool"]] {
        let (code, _, stderr) = strata_with_store(&ws, &store, args);
        assert_eq!(code, 1, "{args:?}: {stderr}");
        assert!(
            stderr.contains("one is named \"Tool\" and two is named \"tool\"; members of a workspace have names that differ by more than upper and lower case"),
            "{args:?}: {stderr}"
        );
    }
    assert!(!ws.join("build").exists());
    // A member is refused from inside its own folder too: it is still part of the workspace.
    assert_eq!(strata_with_store(&ws.join("two"), &store, &["build"]).0, 1);

    // The same name outright is still reported as that.
    tooling_put(&ws.join("two").join("strata.toml"), "[package]\nname = \"Tool\"\n");
    let (code, _, stderr) = strata_with_store(&ws, &store, &["build"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("one and two are both named \"Tool\"; members of a workspace have different names"), "{stderr}");

    // Names that differ by more than case build side by side.
    tooling_put(&ws.join("two").join("strata.toml"), "[package]\nname = \"tool2\"\n");
    let (code, _, stderr) = strata_with_store(&ws, &store, &["build"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(ws.join("build").join("Tool").join("release").join("Tool.exe").is_file());
    assert!(ws.join("build").join("tool2").join("release").join("tool2.exe").is_file());
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn test_bug56_manifest_setting_given_twice_is_refused() {
    // Kept in Rust: it checks `strata check` as a user runs it.
    let dir = locate_test_dir("bug56");
    let store = dir.join("store");
    let main = "up fn main() -> i64 {\n    return 0\n}\n";
    let cases = [
        (
            "[package]\nname = \"first\"\nname = \"second\"\nkind = \"gui\"\nkind = \"exe\"\n",
            "strata.toml:3: `name` is set twice in [package]; it is already set on line 2\n",
        ),
        (
            "[package]\nname = \"first\"\nkind = \"gui\"\n\n# again\n\"kind\" = \"exe\"\n",
            "strata.toml:6: `kind` is set twice in [package]; it is already set on line 3\n",
        ),
        (
            "[package]\nname = \"first\"\n\n[dependencies]\n\n[package]\nversion = \"2\"\n",
            "strata.toml:6: section [package] is given twice; it is already on line 1\n",
        ),
        (
            "[package]\nname = \"first\"\n[workspace]\nmembers = []\nmembers = [\"a\"]\n",
            "strata.toml:5: `members` is set twice in [workspace]; it is already set on line 4\n",
        ),
    ];
    for (manifest, expected) in cases {
        regress_package(&dir, manifest, &[("src/main.str", main)]);
        for command in ["build", "check", "test"] {
            let (code, _, stderr) = strata_with_store(&dir, &store, &[command]);
            assert_eq!((code, stderr.as_str()), (1, expected), "{command}: {manifest}");
        }
    }
    // Nothing was built under either name.
    assert!(!dir.join("build").exists());

    // Each setting once is a manifest as before.
    regress_package(&dir, "[package]\nname = \"first\"\nversion = \"1\"\nkind = \"exe\"\nentry = \"src/main.str\"\n", &[]);
    let (code, _, stderr) = strata_with_store(&dir, &store, &["build"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(dir.join("build").join("release").join("first.exe").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug57_link_refuses_a_symbol_defined_twice() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    use strata::linker::link_named_coff_objects;
    let dir = write_project(
        "bug57",
        &[
            ("app.str", "extern \"obj\" fn shared() -> i64\n\nup fn main() -> i64 {\n    return shared()\n}\n"),
            ("app2.str", "up fn main() -> i64 {\n    return 5\n}\n"),
            ("liba.str", "up fn shared() -> i64 {\n    return 111\n}\n"),
            ("libb.str", "up fn shared() -> i64 {\n    return 222\n}\n"),
            // Two libraries with a private function of the same name, and a user of both.
            ("parta.str", "fn helper() -> i64 {\n    return 100\n}\n\nup fn part_a() -> i64 {\n    return helper() + 1\n}\n"),
            ("partb.str", "fn helper() -> i64 {\n    return 20\n}\n\nup fn part_b() -> i64 {\n    return helper() + 2\n}\n"),
            (
                "both.str",
                "extern \"obj\" fn part_a() -> i64\nextern \"obj\" fn part_b() -> i64\n\nup fn main() -> i64 {\n    return part_a() + part_b()\n}\n",
            ),
        ],
    );
    let object = |name: &str| {
        let bytes = compile_coff_obj(&dir.join(format!("{name}.str")), Some(std_dir())).expect("compile an object");
        fs::write(dir.join(format!("{name}.obj")), &bytes).unwrap();
        bytes
    };
    let [app, app2, liba, libb, parta, partb, both] = ["app", "app2", "liba", "libb", "parta", "partb", "both"].map(object);

    // One definition links, and is the one called.
    let exe = link_named_coff_objects(&[("app.obj", &app), ("liba.obj", &liba)]).expect("link one definition");
    assert_eq!(regress_run_linked(&dir, "one.exe", &exe).0, 111);

    // Two definitions of a name that is called are refused, in either order, and both are named.
    let err = link_named_coff_objects(&[("app.obj", &app), ("liba.obj", &liba), ("libb.obj", &libb)]).unwrap_err();
    assert_eq!(err, "duplicate symbol 'shared': defined in liba.obj and in libb.obj");
    let err = link_named_coff_objects(&[("app.obj", &app), ("libb.obj", &libb), ("liba.obj", &liba)]).unwrap_err();
    assert_eq!(err, "duplicate symbol 'shared': defined in libb.obj and in liba.obj");
    // Without names, an object goes by its place.
    let err = strata::linker::link_coff_objects(&[&app, &liba, &libb]).unwrap_err();
    assert_eq!(err, "duplicate symbol 'shared': defined in object #1 and in object #2");

    // Two programs are two entry points.
    let err = link_named_coff_objects(&[("app.obj", &app), ("app2.obj", &app2), ("liba.obj", &liba)]).unwrap_err();
    assert!(err.starts_with("duplicate symbol '_start'") && err.ends_with(": defined in app.obj and in app2.obj"), "{err}");

    // Names an object keeps to itself are not shared by being spelt alike: each library's
    // private `helper`, and the `DllMain` every library object has, stay its own.
    let exe = link_named_coff_objects(&[("both.obj", &both), ("parta.obj", &parta), ("partb.obj", &partb)]).expect("link two libraries");
    assert_eq!(regress_run_linked(&dir, "both.exe", &exe).0, 123);

    // A COMDAT section is one of several copies a linker chooses among: the first is kept.
    let mut libb_comdat = libb.clone();
    libb_comdat[20 + 36 + 1] |= 0x10; // IMAGE_SCN_LNK_COMDAT (0x1000) on the first section, .text
    let exe = link_named_coff_objects(&[("app.obj", &app), ("liba.obj", &liba), ("libb.obj", &libb_comdat)]).expect("link a COMDAT copy");
    assert_eq!(regress_run_linked(&dir, "comdat.exe", &exe).0, 111);

    // The command names the files it was given, and writes nothing.
    let (code, _, stderr) = strata_in(&dir, None, &["link", "app.obj", "liba.obj", "libb.obj", "-o", "out.exe"]);
    assert_eq!((code, stderr.as_str()), (1, "duplicate symbol 'shared': defined in liba.obj and in libb.obj\n"));
    assert!(!dir.join("out.exe").exists());
    // Out of an archive, only the member that is needed is taken, so a second definition
    // sitting in one is not in the program at all.
    let (code, _, stderr) = strata_in(&dir, None, &["ar", "create", "b.lib", "libb.obj"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = strata_in(&dir, None, &["link", "app.obj", "liba.obj", "b.lib", "-o", "out.exe"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(Command::new(dir.join("out.exe")).status().unwrap().code(), Some(111));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_constants_read_from_memory_are_found_through_objects() {
    // Kept in Rust: it links objects, and reads what is in the program.
    // Each object has constants of its own, of both sizes and the sign's sixteen bytes, some the
    // same in both. Each is in read-only data once, however often it is used.
    let lib = "up fn half_less(x: f64, y: f32) -> f64 {\n    return -(x * 0.5 - 1234.5625) + (y * 0.1 + 1234.5625) as f64\n}\n";
    let app = "use std.io\nextern \"obj\" fn half_less(x: f64, y: f32) -> f64\n\nup fn main() -> i64 {\n    var x = 3.0\n    let a = half_less(x * 1234.5625, 10.0)\n    let b = half_less(x + 1234.5625, 20.0) * 1234.5625\n    io.println_i64(a as i64)\n    io.println_i64(b as i64)\n    return 0\n}\n";
    let dir = write_project("constants", &[("app.str", app), ("lib.str", lib)]);
    for name in ["app", "lib"] {
        let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", &format!("{name}.str"), "--obj", "-o", &format!("{name}.obj")]);
        assert_eq!(code, 0, "{stderr}");
    }
    let (code, _, stderr) = strata_in(&dir, None, &["link", "app.obj", "lib.obj", "-o", "out.exe"]);
    assert_eq!(code, 0, "{stderr}");
    let out = Command::new(dir.join("out.exe")).output().unwrap();
    let less = |x: f64, y: f32| -(x * 0.5 - 1234.5625) + (y * 0.1 + 1234.5625) as f64;
    let (a, b) = (less(3.0 * 1234.5625, 10.0), less(3.0 + 1234.5625, 20.0) * 1234.5625);
    assert_eq!(String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"), format!("{}\n{}\n", a as i64, b as i64));
    let object = fs::read(dir.join("lib.obj")).unwrap();
    let times = |bytes: &[u8]| object.windows(bytes.len()).filter(|w| *w == bytes).count();
    assert_eq!((times(&1234.5625f64.to_le_bytes()), times(&1234.5625f32.to_le_bytes()), times(&0.1f32.to_le_bytes())), (1, 1, 1));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug58_extern_obj_is_not_built_straight_into_a_program() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let app = "use std.io\nextern \"obj\" fn shared() -> i64\n\nup fn main() -> i64 {\n    io.println_i64(shared())\n    return 0\n}\n";
    let lib = "extern \"obj\" fn shared() -> i64\n\nup fn twice() -> i64 {\n    return shared() * 2\n}\n";
    let unused = "extern \"obj\" fn shared() -> i64\n\nup fn main() -> i64 {\n    return 7\n}\n";
    let dir = write_project("bug58", &[("app.str", app), ("lib.str", lib), ("unused.str", unused)]);
    let wanted = "`extern \"obj\" fn shared` is defined in another object file, so this cannot be built straight into";

    // A program that calls the function has nothing to call: it is an error at the declaration.
    let err = compile_file(&dir.join("app.str"), Some(std_dir())).err().expect("a program is refused");
    assert!(err.message.contains(wanted) && err.message.contains("a program"), "{err}");
    assert!(err.message.contains("--obj") && err.message.contains("strata link"), "{err}");
    assert_eq!((err.span.line, err.span.col), (2, 1));
    assert!(err.file_name.ends_with("app.str"), "{}", err.file_name);
    // Its tests are built without `main` (REFERENCE.md §11): the function is not called, so they
    // build; a test that calls it is refused.
    assert!(strata::compile_tests(&dir.join("app.str"), Some(std_dir())).is_ok());
    let calling = format!("{app}\ntest \"calls it\" {{\n    assert(shared() == 1)\n}}\n");
    fs::write(dir.join("calls.str"), calling).unwrap();
    let err = strata::compile_tests(&dir.join("calls.str"), Some(std_dir())).err().expect("a test that calls it is refused");
    assert!(err.message.contains(wanted), "{err}");
    let err = compile_dll(&dir.join("lib.str"), "lib.dll", Some(std_dir())).err().expect("a library is refused");
    assert!(err.message.contains(wanted) && err.message.contains("a library"), "{err}");
    assert_eq!(err.span.line, 1);

    // It is still checked, and still built as an object file for `strata link`.
    assert!(check_file(&dir.join("app.str"), Some(std_dir())).is_ok());
    assert!(compile_coff_obj(&dir.join("app.str"), Some(std_dir())).is_ok());
    assert!(compile_coff_obj(&dir.join("lib.str"), Some(std_dir())).is_ok());
    // A declaration nothing calls asks for nothing, and the program is complete without it.
    assert_eq!(compile_and_run_file(&dir.join("unused.str")).0, 7);

    // The commands say so and leave no program behind.
    let (code, _, stderr) = strata_in(&dir, None, &["build", "app.str"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("app.str:2:1: error: `extern \"obj\" fn shared` is defined in another object file"), "{stderr}");
    assert!(!dir.join("app.exe").exists());
    let (code, stdout, stderr) = strata_in(&dir, None, &["run", "app.str"]);
    assert_eq!((code, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains("strata link"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug59_obj_with_more_than_65535_relocations_links_and_runs() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    // 66,000 small functions, each reading one global: one relocation in `.text` for each.
    let functions = 66_000;
    let mut src = String::from("use std.io\nvar G: i64 = 7\n");
    for i in 0..functions {
        src.push_str(&format!("fn f{i}() -> i64 {{ return G + {i} }}\n"));
    }
    src.push_str("up fn main() -> i64 {\n    G = G + 1\n    io.println_i64(G)\n    io.println(\"done\")\n    return 0\n}\n");
    let dir = write_project("bug59", &[("big.str", src.as_str()), ("small.str", "up fn one() -> i64 {\n    return 1\n}\n")]);
    let obj = compile_coff_obj(&dir.join("big.str"), Some(std_dir())).expect("compile big.obj");

    // The 16-bit count cannot say how many there are: the section is flagged, the count is
    // 0xFFFF, and the first entry of the table holds the real count, itself included.
    let text_header = &obj[20..60];
    let field = |at: usize| u32::from_le_bytes(text_header[at..at + 4].try_into().unwrap());
    assert_eq!(&text_header[..5], b".text");
    assert_eq!(u16::from_le_bytes([text_header[32], text_header[33]]), 0xFFFF);
    assert_ne!(field(36) & 0x0100_0000, 0, "IMAGE_SCN_LNK_NRELOC_OVFL is set");
    let table = field(24) as usize;
    let counted = u32::from_le_bytes(obj[table..table + 4].try_into().unwrap()) as usize;
    assert!(counted > functions, "{counted}");

    // The reader finds every one of them, and none is the entry that only counts.
    let parsed = strata::linker::CoffObject::parse(&obj).expect("parse big.obj");
    assert_eq!(parsed.sections[0].relocs.len(), counted - 1);
    // REL32 for each call and global, and SECREL for the few reads of `std.mem`'s thread-local
    // memory, which `std.io` brings since M350: a misread counting entry would be neither.
    assert!(parsed.sections[0].relocs.iter().all(|r| r.reloc_type == 4 || r.reloc_type == 11));

    // Linked from the object, the program runs as it does built directly.
    let exe = strata::linker::link_coff_objects(&[&obj]).expect("link big.obj");
    let linked = regress_run_linked(&dir, "big_linked.exe", &exe);
    assert_eq!(linked, (0, "8\ndone\n".to_string()));
    assert_eq!(compile_and_run_file(&dir.join("big.str")), linked);

    // A section the count does fit is written as it always was.
    let small = compile_coff_obj(&dir.join("small.str"), Some(std_dir())).expect("compile small.obj");
    assert_eq!(u32::from_le_bytes(small[56..60].try_into().unwrap()), 0x6050_0020);

    // A table that claims more entries than the file holds is refused.
    let mut lying = obj.clone();
    lying[table..table + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let err = strata::linker::link_coff_objects(&[&lying]).unwrap_err();
    assert!(err.contains("truncated COFF relocation table of section .text"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug60_malformed_objects_are_errors_not_crashes() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    use strata::linker::{create_coff_archive, link_coff_objects, link_named_coff_objects};
    let dir = write_project(
        "bug60",
        &[
            (
                "app.str",
                "use std.io\nextern \"obj\" fn a_val() -> i64\nextern \"obj\" fn a_tag() -> str\n\nup fn main() -> i64 {\n    io.println_i64(a_val())\n    io.println(a_tag())\n    return 0\n}\n",
            ),
            (
                "lib.str",
                "var COUNTER: i64 = 100\nlet TAG: str = \"liba\"\nup fn a_val() -> i64 {\n    COUNTER = COUNTER + 1\n    return COUNTER\n}\nup fn a_tag() -> str {\n    return TAG\n}\n",
            ),
        ],
    );
    let app = compile_coff_obj(&dir.join("app.str"), Some(std_dir())).expect("compile app.obj");
    let lib = compile_coff_obj(&dir.join("lib.str"), Some(std_dir())).expect("compile lib.obj");
    let exe = link_coff_objects(&[&app, &lib]).expect("link the sound objects");
    assert_eq!(regress_run_linked(&dir, "good.exe", &exe), (0, "101\nliba\n".to_string()));
    let _ = fs::remove_dir_all(&dir);
    let u32_at = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let refused = |bad: &[u8]| link_named_coff_objects(&[("bad.obj", bad), ("lib.obj", &lib)]).unwrap_err();

    // A relocation whose place is far outside its section.
    let mut bad = app.clone();
    let first_reloc = u32_at(&app, 20 + 24);
    bad[first_reloc..first_reloc + 4].copy_from_slice(&0x00FF_FFF0u32.to_le_bytes());
    let err = refused(&bad);
    assert!(err.starts_with("bad.obj: relocation at offset 16777200 is outside section .text ("), "{err}");

    // A file cut exactly where the string table starts: long names have nowhere to be read from.
    let (symtab, symbols) = (u32_at(&app, 8), u32_at(&app, 12));
    let err = refused(&app[..symtab + symbols * 18]);
    assert!(err.starts_with("bad.obj: COFF symbol #") && err.contains("string table"), "{err}");
    // A string table that says it is longer than what is left of the file.
    let mut bad = app.clone();
    bad[symtab + symbols * 18..symtab + symbols * 18 + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(refused(&bad).starts_with("bad.obj: truncated COFF string table"), "{}", refused(&bad));

    // A header alone, claiming four thousand million symbols: no memory is set aside for them.
    let mut header = vec![0u8; 20];
    header[0..2].copy_from_slice(&0x8664u16.to_le_bytes());
    header[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    let err = refused(&header);
    assert!(err.starts_with("bad.obj: truncated COFF symbol table: 4294967295 symbols"), "{err}");

    // A section said to be larger than the file, and a symbol placed outside its section.
    let mut bad = app.clone();
    bad[20 + 16..20 + 20].copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
    assert!(refused(&bad).starts_with("bad.obj: truncated COFF section .text"), "{}", refused(&bad));
    let mut bad = app.clone();
    let start = (0..symbols).map(|i| symtab + i * 18).find(|at| &app[*at..*at + 8] == b"_start\0\0").expect("the _start symbol");
    bad[start + 8..start + 12].copy_from_slice(&0x00FF_FFF0u32.to_le_bytes());
    let err = refused(&bad);
    assert!(err.starts_with("bad.obj: symbol '_start' is at offset 16777200 of section .text"), "{err}");

    // Beyond those: whatever single byte of either object or of an archive is changed, and
    // wherever a file is cut short, linking ends with a program or an error and never a crash.
    let archive = create_coff_archive(&[("lib.obj", &lib)]).expect("archive lib.obj");
    assert!(link_coff_objects(&[&app, &archive]).is_ok());
    let survives = |what: &str, first: &[u8], second: &[u8]| {
        let outcome = std::panic::catch_unwind(|| link_coff_objects(&[first, second]).map(|exe| exe.len()));
        assert!(outcome.is_ok(), "the linker crashed on {what}");
    };
    for (name, sound, with) in [("app.obj", &app, &lib), ("lib.obj", &lib, &app), ("lib.lib", &archive, &app)] {
        let mut changed = sound.clone();
        for at in 0..sound.len() {
            for value in [0x00, 0xFF, 0x80, sound[at] ^ 0x01] {
                changed[at] = value;
                survives(&format!("{name} with byte {at} set to {value:#04x}"), &changed, with);
            }
            changed[at] = sound[at];
        }
        for len in 0..sound.len() {
            survives(&format!("{name} cut to {len} bytes"), &sound[..len], with);
        }
    }
}

#[test]
fn test_bug61_dump_of_a_folder_is_an_error_not_a_crash() {
    // Kept in Rust: it checks `strata dump` as a user runs it.
    let dir = locate_test_dir("bug61");
    fs::create_dir_all(dir.join("inner")).unwrap();
    // A folder has no file name to make the library's name from, and `.` and `..` have none
    // of any kind. Each is reported as a file that could not be read.
    for path in [".", "..", "inner", "inner/.."] {
        for args in [&["dump", path, "--dll"][..], &["dump", path]] {
            let (code, stdout, stderr) = strata_in(&dir, None, args);
            assert_eq!((code, stdout.as_str()), (1, ""), "{args:?}: {stderr}");
            assert!(stderr.contains("error: failed to") && !stderr.contains("panicked"), "{args:?}: {stderr}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug77_kit_version_starting_with_a_dot_is_refused() {
    // Kept in Rust: it checks `strata kit`, `strata check` as a user runs them.
    let dir = locate_test_dir("bug77");
    let store = dir.join("store");
    let run = |args: &[&str]| strata_with_store(&dir, &store, args);
    let kit = |version: &str| {
        regress_package(
            &dir.join("dot"),
            &format!("[package]\nname = \"dot\"\nversion = \"{version}\"\nkind = \"kit\"\n"),
            &[("src/core.str", "up fn v() -> i64 {\n    return 5\n}\n")],
        );
    };

    // In the store, a folder whose name starts with a dot is not a version, so `.5` would be
    // installed and never listed. It is refused as a version wherever one is read.
    kit(".5");
    for args in [&["kit", "install", "dot"][..], &["check", "dot"], &["kit", "pack", "dot", "-o", "packed"]] {
        let (code, _, stderr) = run(args);
        assert_eq!(code, 1, "{args:?}");
        assert!(stderr.contains("strata.toml:3: \".5\" cannot be a kit's version"), "{args:?}: {stderr}");
        assert!(stderr.contains("does not start or end with a space or a dot"), "{args:?}: {stderr}");
    }
    assert!(!store.join("dot").exists() && !dir.join("packed").exists());
    assert_eq!(run(&["kit", "list"]), (0, String::new(), String::new()));
    regress_package(&dir.join("user"), "[package]\nname = \"user\"\n\n[dependencies]\ndot = \".5\"\n", &[]);
    let (code, _, stderr) = run(&["build", "user"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("strata.toml:5: \".5\" cannot be a kit's version"), "{stderr}");

    // A dot anywhere else is an ordinary version: installed, and listed.
    kit("0.5");
    let (code, _, stderr) = run(&["kit", "install", "dot"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(run(&["kit", "list"]).1, "dot 0.5\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug78_package_named_after_a_windows_device_is_refused() {
    // Kept in Rust: it checks `strata new` as a user runs it.
    let dir = locate_test_dir("bug78");
    let store = dir.join("store");
    let main = "use std.io\n\nup fn main() -> i64 {\n    io.println(\"ok\")\n    return 0\n}\n";
    let app = dir.join("app");

    // `nul.exe` is the null device: a build "writes" it and nothing is there afterwards.
    for name in ["nul", "con", "prn", "Aux", "COM1", "lpt9"] {
        regress_package(&app, &format!("[package]\nname = \"{name}\"\n"), &[("src/main.str", main)]);
        for command in ["build", "run", "check"] {
            let (code, stdout, stderr) = strata_with_store(&app, &store, &[command]);
            assert_eq!((code, stdout.as_str()), (1, ""), "{name} {command}: {stderr}");
            assert_eq!(
                stderr,
                format!("strata.toml:2: \"{name}\" cannot be a program's name: Windows keeps that name for a device, so no file or folder can have it\n"),
                "{name} {command}"
            );
        }
        let (code, _, stderr) = strata_in(&dir, None, &["new", name]);
        assert_eq!(code, 1, "new {name}");
        assert!(stderr.contains("Windows keeps that name for a device"), "new {name}: {stderr}");
        let (code, _, stderr) = strata_in(&dir, None, &["new", "--kit", name]);
        assert_eq!(code, 1, "new --kit {name}");
        assert!(stderr.contains("cannot be a kit's name"), "new --kit {name}: {stderr}");
    }
    assert!(!app.join("build").exists());

    // A name that only starts like one is a name like any other.
    regress_package(&app, "[package]\nname = \"nulls\"\n", &[("src/main.str", main)]);
    let (code, stdout, stderr) = strata_with_store(&app, &store, &["run"]);
    assert_eq!((code, stdout.as_str()), (0, "ok\n"), "{stderr}");
    assert!(app.join("build").join("release").join("nulls.exe").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug79_archive_keeps_long_member_names() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    use strata::linker::{CoffArchive, create_coff_archive, link_coff_objects};
    let dir = write_project(
        "bug79",
        &[
            ("a.str", "up fn one() -> i64 {\n    return 1\n}\n"),
            ("b.str", "up fn two() -> i64 {\n    return 2\n}\n"),
            (
                "app.str",
                "extern \"obj\" fn one() -> i64\nextern \"obj\" fn two() -> i64\n\nup fn main() -> i64 {\n    return one() * 10 + two()\n}\n",
            ),
        ],
    );
    let a = compile_coff_obj(&dir.join("a.str"), Some(std_dir())).expect("compile a.obj");
    let b = compile_coff_obj(&dir.join("b.str"), Some(std_dir())).expect("compile b.obj");
    let app = compile_coff_obj(&dir.join("app.str"), Some(std_dir())).expect("compile app.obj");

    // A header holds 15 bytes of name. Longer names, including two that start alike, are kept
    // whole in the longnames member, and the short ones stay where they were.
    let names = ["a_rather_long_member_name.obj", "fifteen_chr.obj", "a_rather_long_member_name_two.obj", "exactly16ch_.obj"];
    let members: Vec<(&str, &[u8])> = names.iter().map(|name| (*name, if name.contains("two") { &b[..] } else { &a[..] })).collect();
    let lib = create_coff_archive(&members).expect("create the archive");
    let listed: Vec<String> = CoffArchive::parse(&lib).expect("parse the archive").members.into_iter().map(|m| m.name).collect();
    assert_eq!(listed, names);

    // The layout: the symbol directory, then the longnames member, then the members, each
    // long one named in its header by `/` and its offset among the long names.
    let header_name = |at: usize| String::from_utf8_lossy(&lib[at..at + 16]).trim_end().to_string();
    let size_at = |at: usize| String::from_utf8_lossy(&lib[at + 48..at + 58]).trim().parse::<usize>().unwrap();
    assert_eq!(header_name(8), "/");
    let longnames_at = 8 + 60 + size_at(8) + size_at(8) % 2;
    assert_eq!(header_name(longnames_at), "//");
    let longnames = &lib[longnames_at + 60..longnames_at + 60 + size_at(longnames_at)];
    assert_eq!(longnames, b"a_rather_long_member_name.obj/\na_rather_long_member_name_two.obj/\nexactly16ch_.obj/\n");
    // Every symbol in the directory leads to the header of the member that defines it.
    let directory = &lib[68..68 + size_at(8)];
    let count = u32::from_be_bytes(directory[0..4].try_into().unwrap()) as usize;
    let headers: Vec<String> =
        (0..count).map(|i| header_name(u32::from_be_bytes(directory[4 + i * 4..8 + i * 4].try_into().unwrap()) as usize)).collect();
    let symbols: Vec<&str> = directory[4 + count * 4..].split(|c| *c == 0).filter(|s| !s.is_empty()).map(|s| std::str::from_utf8(s).unwrap()).collect();
    assert_eq!(symbols.len(), count);
    for (symbol, header) in symbols.iter().zip(&headers) {
        let expected: &[&str] = if *symbol == "two" { &["/31"] } else if *symbol == "one" { &["/0", "fifteen_chr.obj/", "/66"] } else { continue };
        assert!(expected.contains(&header.as_str()), "{symbol} leads to {header}");
    }
    assert!(symbols.contains(&"one") && symbols.contains(&"two"));

    // The linker reads the archive and takes what the program needs from it.
    let exe = link_coff_objects(&[&app, &lib]).expect("link against the archive");
    assert_eq!(regress_run_linked(&dir, "app.exe", &exe).0, 12);

    // Long names ended the other way archives are written, by a zero byte, are read too.
    let mut zero_ended = lib.clone();
    for at in longnames_at + 60..longnames_at + 60 + longnames.len() - 1 {
        if &lib[at..at + 2] == b"/\n" {
            zero_ended[at..at + 2].copy_from_slice(&[0, 0]);
        }
    }
    let listed: Vec<String> = CoffArchive::parse(&zero_ended).expect("parse zero-ended names").members.into_iter().map(|m| m.name).collect();
    assert_eq!(listed, names);

    // The commands write and list the same names.
    for (name, bytes) in [("a_rather_long_member_name.obj", &a), ("a_rather_long_member_name_two.obj", &b), ("app.obj", &app)] {
        fs::write(dir.join(name), bytes).unwrap();
    }
    let (code, _, stderr) =
        strata_in(&dir, None, &["ar", "create", "long.lib", "a_rather_long_member_name.obj", "a_rather_long_member_name_two.obj"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, stdout, stderr) = strata_in(&dir, None, &["ar", "list", "long.lib"]);
    assert_eq!(code, 0, "{stderr}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{stdout}");
    assert!(lines[0].starts_with("a_rather_long_member_name.obj: ") && lines[0].ends_with(", one"), "{stdout}");
    assert!(lines[1].starts_with("a_rather_long_member_name_two.obj: ") && lines[1].ends_with(", two"), "{stdout}");
    let (code, _, stderr) = strata_in(&dir, None, &["link", "app.obj", "long.lib", "-o", "linked.exe"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(Command::new(dir.join("linked.exe")).status().unwrap().code(), Some(12));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug80_inspect_is_bounded_by_the_size_of_the_file() {
    // Kept in Rust: it times the compiler from outside.
    use strata::inspect::inspect_pe64;
    let dir = write_project(
        "bug80",
        &[("mylib.str", "up fn scale(n: i64) -> i64 {\n    return n * 3\n}\n\nup fn tab(n: i64) -> i64 {\n    return n + 8\n}\n")],
    );
    let dll = compile_dll(&dir.join("mylib.str"), "mylib.dll", Some(std_dir())).expect("compile mylib.dll").link.exe_bytes;
    let _ = fs::remove_dir_all(&dir);
    let sound = inspect_pe64(&dll).expect("inspect the sound library");
    assert_eq!(sound.exports.len(), 2);

    // Where the data directories are, and where a place in the loaded image is in the file.
    let u32_at = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let directories = u32_at(&dll, 0x3C) as usize + 24 + 112;
    let in_file = |rva: u32| {
        let section = sound.sections.iter().find(|s| rva >= s.virtual_address && rva < s.virtual_address + s.raw_size).expect("a section");
        (section.raw_offset + (rva - section.virtual_address)) as usize
    };
    let text = sound.sections.iter().find(|s| s.name == ".text").expect("a .text section");

    // A relocation directory said to be 4 GB long and lying over code, and an export table said
    // to hold four thousand million names. Each used to be walked to its claimed end.
    let mut damaged = dll.clone();
    damaged[directories + 5 * 8..directories + 5 * 8 + 4].copy_from_slice(&text.virtual_address.to_le_bytes());
    damaged[directories + 5 * 8 + 4..directories + 5 * 8 + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    let exports = in_file(u32_at(&dll, directories));
    damaged[exports + 24..exports + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    // A relocation block at the start of the code that claims to run far past the file's end.
    let code = text.raw_offset as usize;
    damaged[code + 4..code + 8].copy_from_slice(&0x7FFF_FFF0u32.to_le_bytes());

    let started = std::time::Instant::now();
    let report = inspect_pe64(&damaged).expect("a damaged library is still inspected");
    let took = started.elapsed();
    assert!(took.as_secs() < 5, "inspect took {took:?} on a file of {} bytes", damaged.len());
    // What it reports is what the file has room for, starting with what is really there.
    assert!(report.exports.len() <= damaged.len() / 4, "{}", report.exports.len());
    assert_eq!(&report.exports[..2], &sound.exports[..]);
    assert_eq!(report.reloc_entries, 0);
    assert!(strata::inspect::format_report(&report, "mylib.dll").contains("Exports ("));

    // The directory alone, as first found: its blocks are whatever the code's bytes say.
    let mut damaged = dll.clone();
    damaged[directories + 5 * 8..directories + 5 * 8 + 4].copy_from_slice(&text.virtual_address.to_le_bytes());
    damaged[directories + 5 * 8 + 4..directories + 5 * 8 + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    let started = std::time::Instant::now();
    assert!(inspect_pe64(&damaged).is_ok());
    assert!(started.elapsed().as_secs() < 5);
}

// ===== regress: second review (BUGS 84-133) =====

/// Run a fixture from `tests/fixtures/regress2` with `args`, as a release and as a `--debug`
/// program; both must exit with 0 and print the same, which is returned.
fn regress2(file: &str, args: &[&str]) -> String {
    let src = fs::read_to_string(repo_root().join("tests").join("fixtures").join("regress2").join(file))
        .unwrap_or_else(|e| panic!("read {file}: {e}"));
    // Arguments such as URLs hold characters no folder name may.
    let tag: String = args.join("_").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let name = format!("r2_{}_{}", file.trim_end_matches(".str"), tag);
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    std_regress_both_with(&name, &src, &|c: &mut Command| {
        c.args(&args);
    })
}

#[test]
fn test_bug84_library_parsing_on_an_ordinary_thread() {
    // Kept in Rust: it calls the compiler's formatter and outline on a thread with an ordinary stack.
    // The formatter and the symbol outline, called as a library on a 1 MB thread, refused a
    // 130-term sum as "nested too deeply"; they now get the stack a build gets.
    let src = format!("fn main() -> i64 {{\n    let x: i64 = 1\n    let y = {}\n    return y\n}}\n", vec!["x"; 1000].join(" + "));
    let worker = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let f = strata::fmt::format_source(&src, "t.str").map(|_| ()).map_err(|e| e.message);
            let s = strata::ide::extract_symbols_json(&src, "t.str").map(|_| ()).map_err(|e| e.message);
            let d = strata::docgen::generate_markdown(&src, "t.str", "t", true).map(|_| ()).map_err(|e| e.message);
            (f, s, d)
        })
        .unwrap();
    let (f, s, d) = worker.join().unwrap();
    assert_eq!(f, Ok(()));
    assert_eq!(s, Ok(()));
    assert_eq!(d, Ok(()));
}

#[test]
fn test_bug86_module_level_f32_is_single_precision_at_every_step() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"
use std.io

let A: f32 = 971.92322 * 3.0
let B: f32 = 0.001 + ((25000000000.0 - 1.5) - (9.99 + 25000000000.0))

up fn main() -> i64 {
    let a: f32 = 971.92322 * 3.0
    let b: f32 = 0.001 + ((25000000000.0 - 1.5) - (9.99 + 25000000000.0))
    if A != a { return 1 }
    if B != b { return 2 }
    io.println("same")
    return 0
}
"#;
    assert_eq!(std_regress_both("bug86", src), "same\n");
}

#[test]
fn test_bug87_unknown_escape_points_at_the_backslash() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_bug87_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(&file, "up fn main() -> i64 {\n    let t = \"a\\qb\"\n    return 0\n}\n").unwrap();
    let e = check_file(&file, Some(std_dir())).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    assert!(e.message.contains("unknown escape sequence"), "{}", e.message);
    assert_eq!((e.span.line, e.span.col), (2, 15));
}

#[test]
fn test_bug88_fmt_keeps_parentheses_around_a_builtin_name() {
    // Kept in Rust: it checks the formatter on source text.
    let src = "fn debug_build(x: i64) -> i64 {\n    return x + 100\n}\n\nup fn main() -> i64 {\n    let n = (debug_build)(1)\n    return n\n}\n";
    let out = tools_formatted(src);
    assert!(out.contains("(debug_build)(1)"), "{out}");
    let (code, _) = compile_and_run_snippet("bug88", &out);
    assert_eq!(code, 101);
    let assert_src = "fn assert(a: i64, b: i64) -> i64 {\n    return a + b\n}\n\nup fn main() -> i64 {\n    (assert)(1, 2)\n    return 0\n}\n";
    let out = tools_formatted(assert_src);
    assert!(out.contains("(assert)(1, 2)"), "{out}");
    tools_check_ok("bug88_assert", &out);
}

#[test]
fn test_bug89_fmt_keeps_comments_inside_an_interface() {
    // Kept in Rust: it checks the formatter on source text.
    let src = "up type Shape = interface {\n    fn area() -> f64 // square metres\n    fn name() -> []u8 // never empty\n    /// TODO: add perimeter()\n}\n";
    let out = tools_formatted(src);
    assert_eq!(out, src);
}

#[test]
fn test_bug90_lsp_header_case_and_absurd_lengths() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;
    // A length no message has, then nothing: the server ends cleanly instead of failing to
    // set aside that much memory.
    for len in ["18446744073709551615", "1000000000000"] {
        let input = format!("Content-Length: {len}\r\n\r\n{{}}").into_bytes();
        let mut out = Vec::new();
        strata::lsp::serve_lsp(&mut Cursor::new(input), &mut out).expect("serve_lsp");
    }
    // The header in another case is still the header.
    let body = TOOLS_LSP_INIT;
    let input = format!("content-LENGTH: {}\r\n\r\n{}", body.len(), body).into_bytes();
    let mut out = Vec::new();
    strata::lsp::serve_lsp(&mut Cursor::new(input), &mut out).expect("serve_lsp");
    assert!(String::from_utf8_lossy(&out).contains("\"capabilities\""));
}

#[test]
fn test_bug91_lsp_keeps_a_document_with_a_lone_surrogate() {
    // Kept in Rust: it talks to the language server as an editor does.
    let uri = "file:///c:/tmp/bug91.str";
    let change = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{uri}","version":2}},"contentChanges":[{{"text":"fn changed() {{}}\n// \ud83d\n"}}]}}}}"#
    );
    let replies = tools_lsp_session(&[
        TOOLS_LSP_INIT.to_string(),
        tools_lsp_open(uri, "fn good() {}\n"),
        change,
        format!(r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#),
        TOOLS_LSP_SHUTDOWN.to_string(),
        TOOLS_LSP_EXIT.to_string(),
    ]);
    let symbols = tools_lsp_reply(&replies, 2);
    assert!(symbols.contains("\"changed\"") && !symbols.contains("\"good\""), "{symbols}");
}

#[test]
fn test_bug92_lsp_takes_the_last_of_several_changes() {
    // Kept in Rust: it talks to the language server as an editor does.
    let uri = "file:///c:/tmp/bug92.str";
    let change = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{uri}","version":2}},"contentChanges":[{{"text":"fn one() {{}}\n"}},{{"text":"fn two() {{}}\n"}}]}}}}"#
    );
    let replies = tools_lsp_session(&[
        TOOLS_LSP_INIT.to_string(),
        tools_lsp_open(uri, "fn zero() {}\n"),
        change,
        format!(r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#),
        TOOLS_LSP_SHUTDOWN.to_string(),
        TOOLS_LSP_EXIT.to_string(),
    ]);
    let symbols = tools_lsp_reply(&replies, 2);
    assert!(symbols.contains("\"two\"") && !symbols.contains("\"one\""), "{symbols}");
}

#[test]
fn test_bug93_lsp_ranges_point_at_the_name() {
    // Kept in Rust: it talks to the language server as an editor does.
    let uri = "file:///c:/tmp/bug93.str";
    let text = "fn add(first: i64, second: i64) -> i64 { return first + second }\nup fn main() -> i64 { return add(1, 2) }\n";
    let replies = tools_lsp_session(&[
        TOOLS_LSP_INIT.to_string(),
        tools_lsp_open(uri, text),
        format!(r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#),
        tools_lsp_at(3, "definition", uri, 1, 30, ""),
        TOOLS_LSP_SHUTDOWN.to_string(),
        TOOLS_LSP_EXIT.to_string(),
    ]);
    let symbols = tools_lsp_reply(&replies, 2);
    // `add` is at columns 3..6; the whole declaration runs from 0 to the end of its line.
    assert!(
        symbols.contains(r#""selectionRange":{"start":{"line":0,"character":3},"end":{"line":0,"character":6}}"#),
        "{symbols}"
    );
    let definition = tools_lsp_reply(&replies, 3);
    assert!(definition.contains(r#""start":{"line":0,"character":3}"#), "{definition}");
}

#[test]
fn test_bug94_check_json_reports_a_manifest_error_as_json() {
    // Kept in Rust: it checks `strata check` as a user runs it.
    let dir = locate_test_dir("bug94");
    let store = dir.join("store");
    tooling_put(&dir.join("strata.toml"), "[package]\nname = \"app\"\nbogus = 1\n");
    tooling_put(&dir.join("src").join("main.str"), "up fn main() -> i64 { return 0 }\n");
    let (code, stdout, _) = strata_with_store(&dir, &store, &["check", "--json"]);
    assert_eq!(code, 1);
    assert!(stdout.starts_with("{\"ok\":false,\"diagnostics\":[") && stdout.contains("bogus"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug118_https_get_refuses_a_cut_off_body() {
    // Kept in Rust: a TCP server in the harness cuts a body short.
    use std::io::{Read as _, Write as _};
    // A loopback server: `/full` sends the 1000 bytes it announces, `/short` sends 10.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut req = [0u8; 4096];
            let n = s.read(&mut req).unwrap_or(0);
            let short = String::from_utf8_lossy(&req[..n]).contains("/short");
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(&vec![b'x'; if short { 10 } else { 1000 }]);
        }
    });
    let full = format!("http://127.0.0.1:{port}/full");
    let short = format!("http://127.0.0.1:{port}/short");
    let upper = format!("HTTP://127.0.0.1:{port}/full");
    let out = regress2("https.str", &[&full, &short, &upper]);
    let results: Vec<&str> = out.lines().filter(|l| l.contains("->")).collect();
    assert_eq!(results.len(), 3, "{out}");
    assert!(results[0].contains("ok status=200 body.len=1000"), "{out}");
    assert!(results[1].contains("error ReadFailed"), "{out}");
    assert!(results[2].contains("ok status=200 body.len=1000"), "{out}");
}

#[test]
fn test_bug132_runtime_messages_spell_a_non_ascii_file_name() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = std::env::temp_dir().join(format!("strata_bug132_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("café.str");
    fs::write(&file, "up fn main() -> i64 {\n    let x: i64 = 2\n    assert(x == 3)\n    return 0\n}\n").unwrap();
    let out = compile_file(&file, Some(std_dir())).expect("compile");
    let exe = dir.join("a.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let res = Command::new(&exe).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(res.status.code(), Some(1));
    assert_eq!(res.stderr, "café.str:3: assert(x == 3) failed\n    x: 2\n".as_bytes(), "{:?}", res.stderr);
}

#[test]
fn test_bug133_debug_stops_on_negation_and_division_overflow() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    for (name, body, wants) in [
        ("neg", "let m: i64 = id(-9223372036854775807) - 1\n    io.println_i64(-m)", "unary `-` on i64"),
        ("div", "let a: i8 = (id(-128)) as i8\n    let b: i8 = (id(-1)) as i8\n    io.println_i64((a / b) as i64)", "`/` on i8"),
        ("div_assign", "var m: i64 = id(-9223372036854775807) - 1\n    m /= id(-1)\n    io.println_i64(m)", "`/=` on i64"),
    ] {
        let src = format!("use std.io\nfn id(v: i64) -> i64 {{ return v }}\nup fn main() -> i64 {{\n    {body}\n    return 0\n}}\n");
        let (code, _, stderr) = std_regress_run(&format!("bug133_{name}"), &src, true, &|_| {});
        assert_eq!(code, 1, "{name}: {stderr}");
        assert!(stderr.contains("integer overflow") && stderr.contains(wants), "{name}: {stderr}");
    }
    // Ordinary negation and division are untouched.
    let ok_src = "use std.io\nfn id(v: i64) -> i64 { return v }\nup fn main() -> i64 {\n    let a: i64 = id(-7)\n    io.println_i64((-a) + a / id(2) + (-(a / id(-1))))\n    return 0\n}\n";
    assert_eq!(std_regress_both("bug133_ok", ok_src), "-3\n");
}

#[test]
fn test_bug134_signed_division_by_minus_one_at_run_time() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // The divisor comes from the command line, so nothing is folded at compile time: the
    // lowest value % -1 crashed the program (the divide instruction faults there), though
    // its answer is 0.
    let src = r#"
use std.io
use std.env
use std.mem

up fn main() -> i64 {
    var arena = mem.Arena.pages(4096)
    let n = env.args(&arena).len
    let minus_one: i64 = 0 - n
    let lowest: i64 = (0 - 9223372036854775807) - n
    io.println_i64(lowest % minus_one)
    let small: i32 = (0 - 2147483647) as i32 - (n as i32)
    io.println_i64((small % (minus_one as i32)) as i64)
    io.println_i64(17 % minus_one)
    io.println_i64(17 / minus_one)
    io.println_i64(-17 % (minus_one * 5))
    io.println_i64(-17 / (minus_one * 5))
    return 0
}
"#;
    assert_eq!(std_regress_both("bug134", src), "0\n0\n0\n-17\n-2\n3\n");
    // The quotient of the lowest value by -1 wraps round in a release build, as the
    // optimizer folds it; a --debug build stops on it (see 133).
    let quotient = src.replace("io.println_i64(lowest % minus_one)", "io.println_i64(lowest / minus_one)");
    let (code, stdout, stderr) = std_regress_run("bug134_div", &quotient, false, &|_| {});
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.starts_with("-9223372036854775808\n"), "{stdout}");
}

#[test]
fn test_bug136_defer_in_catch_handler_belongs_to_the_handler() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "bug136",
        r#"
use std.io
type E =
    | Bad
type Pair = { a: i64, b: i64 }
fn f(x: i64) -> i64 ! E {
    if x > 0 { return err(E.Bad) }
    return ok(x + 10)
}
fn fp(x: i64) -> Pair ! E {
    if x > 0 { return err(E.Bad) }
    return ok(Pair { a: x, b: 1 })
}
fn g(x: i64) -> i64 {
    let v = f(x) catch {
        defer io.println("h")
        -1
    }
    io.println("after")
    return v
}
fn gp(x: i64) -> i64 {
    let p = fp(x) catch {
        defer io.println("hp")
        Pair { a: -1, b: -1 }
    }
    io.println("after")
    return p.a + p.b
}
fn looped() -> i64 {
    var n: i64 = 0
    loop i in 0..4 {
        let v = f(i % 2) catch {
            defer n += 100
            0
        }
        n += v
    }
    return n
}
up fn main() -> i64 {
    io.println_i64(g(0))
    io.println_i64(g(5))
    io.println_i64(gp(0))
    io.println_i64(gp(5))
    io.println_i64(looped())
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    // The handler's defer runs only when the handler does, and as it finishes.
    assert_eq!(stdout, "after\n10\nh\nafter\n-1\nafter\n1\nhp\nafter\n-2\n220\n");
}

#[test]
fn test_bug137_exports_take_and_return_small_structs_the_windows_way() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    let dir = std::env::temp_dir().join(format!("strata_bug137_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let lib = r#"
type P = { x: i32, y: i32 }
type B = { a: i64, b: i64, c: i64 }
up fn mk(a: i32, b: i32) -> P { return P { x: a, y: b } }
up fn sum(p: P) -> i64 { return (p.x as i64) * 1000 + (p.y as i64) }
up fn big(n: i64, p: P) -> B { return B { a: n, b: p.x as i64, c: p.y as i64 } }
up fn plain(a: i64, b: i64) -> i64 { return a * 10 + b }
"#;
    let app = |from: &str| {
        format!(
            r#"
type P = {{ x: i32, y: i32 }}
type B = {{ a: i64, b: i64, c: i64 }}
extern "{from}" fn mk(a: i32, b: i32) -> P
extern "{from}" fn sum(p: P) -> i64
extern "{from}" fn big(n: i64, p: P) -> B
extern "{from}" fn plain(a: i64, b: i64) -> i64
up fn main() -> i64 {{
    let q = mk(3, 5)
    let r = big(7, P {{ x: 8, y: 9 }})
    return plain(1, 2) + sum(P {{ x: 1, y: 4 }}) + (q.x as i64) * 100 + (q.y as i64) + r.a * 10000 + r.b * 100000 + r.c * 1000000
}}
"#
        )
    };
    // 12 + 1004 + 300 + 5 + 70000 + 800000 + 9000000
    let expected = Some(9_871_321);

    // Through `--obj` and `strata link`.
    fs::write(dir.join("lib.str"), lib).unwrap();
    fs::write(dir.join("app.str"), app("obj")).unwrap();
    let lib_obj = compile_coff_obj(&dir.join("lib.str"), Some(std_dir())).expect("compile lib.obj");
    let app_obj = compile_coff_obj(&dir.join("app.str"), Some(std_dir())).expect("compile app.obj");
    let exe = strata::linker::link_coff_objects(&[&app_obj, &lib_obj]).expect("link");
    fs::write(dir.join("app.exe"), &exe).unwrap();
    let linked = Command::new(dir.join("app.exe")).output().expect("run app.exe");

    // Through a DLL.
    let dll = compile_dll(&dir.join("lib.str"), "b137.dll", Some(std_dir())).expect("compile dll");
    fs::write(dir.join("b137.dll"), &dll.link.exe_bytes).unwrap();
    fs::write(dir.join("caller.str"), app("b137.dll")).unwrap();
    let caller = compile_file(&dir.join("caller.str"), Some(std_dir())).expect("compile caller");
    fs::write(dir.join("caller.exe"), &caller.link.exe_bytes).unwrap();
    let loaded = Command::new(dir.join("caller.exe")).output().expect("run caller.exe");

    let _ = fs::remove_dir_all(&dir);
    assert_eq!(linked.status.code(), expected, "linked objects");
    assert_eq!(loaded.status.code(), expected, "DLL");
}

// ===== back end: splitting, 16-byte arguments, frames, jumps, addressing, scaling =====

/// The disassembly of one function of a compiled program, found by the end of its name.
fn function_disassembly(text: &str, name_end: &str) -> String {
    let start = text.find(&format!("{name_end}>:")).unwrap_or_else(|| panic!("no function `{name_end}` in:\n{text}"));
    let body = &text[start..];
    let end = body[2..].find("\n0x").map(|e| e + 2).unwrap_or(body.len());
    body[..end].to_string()
}

#[test]
fn test_exports_take_16_byte_values_by_address() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    // Inside a program a `str` or a 16-byte struct goes in two registers; an export still takes
    // it by address, as Windows code and `extern` calls pass it.
    let dir = std::env::temp_dir().join(format!("strata_pair_exports_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let lib = r#"
type Q = { a: i64, b: i64 }
up fn slen(s: str) -> i64 { return s.len * 100 + s[0] as i64 }
up fn pair(q: Q, k: i64) -> i64 { return q.a * 10 + q.b + k }
up fn both(s: str, q: Q) -> i64 { return s.len + q.a + q.b }
"#;
    let app = |from: &str| {
        format!(
            r#"
type Q = {{ a: i64, b: i64 }}
extern "{from}" fn slen(s: str) -> i64
extern "{from}" fn pair(q: Q, k: i64) -> i64
extern "{from}" fn both(s: str, q: Q) -> i64
up fn main() -> i64 {{
    return slen("hello") + pair(Q {{ a: 3, b: 4 }}, 5) * 1000 + both("abc", Q {{ a: 10, b: 20 }}) * 100000
}}
"#
        )
    };
    // 604 + 39 * 1000 + 33 * 100000
    let expected = Some(3_339_604);
    fs::write(dir.join("lib.str"), lib).unwrap();
    fs::write(dir.join("app.str"), app("obj")).unwrap();
    let lib_obj = compile_coff_obj(&dir.join("lib.str"), Some(std_dir())).expect("compile lib.obj");
    let app_obj = compile_coff_obj(&dir.join("app.str"), Some(std_dir())).expect("compile app.obj");
    let exe = strata::linker::link_coff_objects(&[&app_obj, &lib_obj]).expect("link");
    fs::write(dir.join("app.exe"), &exe).unwrap();
    let linked = Command::new(dir.join("app.exe")).output().expect("run app.exe");
    let dll = compile_dll(&dir.join("lib.str"), "pairs.dll", Some(std_dir())).expect("compile dll");
    fs::write(dir.join("pairs.dll"), &dll.link.exe_bytes).unwrap();
    fs::write(dir.join("caller.str"), app("pairs.dll")).unwrap();
    let caller = compile_file(&dir.join("caller.str"), Some(std_dir())).expect("compile caller");
    fs::write(dir.join("caller.exe"), &caller.link.exe_bytes).unwrap();
    let loaded = Command::new(dir.join("caller.exe")).output().expect("run caller.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(linked.status.code(), expected, "linked objects");
    assert_eq!(loaded.status.code(), expected, "DLL");
}

#[test]
fn test_structs_split_into_fields_including_narrow_ones() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // Copies, zeroing, field writes and calls on structs with 1-, 2-, 4- and 8-byte and float
    // fields, some kept whole because their address is taken.
    let src = r#"
use std.io

type N = { a: u8, b: i32, c: u16, d: u8 }
type F = { x: f32, y: f32 }
type W = { n: N, k: i64 }

fn mix(p: N, q: N) -> N { return N { a: p.a +% q.d, b: p.b ^ q.b, c: q.c, d: p.a } }
fn bump(p: *N) { p.b = p.b + 1000 }
fn swap(f: F) -> F { return F { x: f.y, y: f.x } }

up fn main() -> i64 {
    var n = N { a: 250, b: -7, c: 65535, d: 9 }
    var m = n
    m.a = m.a +% 10
    var kept = N { a: 1, b: 2, c: 3, d: 4 }
    bump(&kept)
    m = mix(m, kept)
    var w = W { n: m, k: 5 }
    w.n.c = 7
    var f = swap(F { x: 1.5, y: -2.25 })
    var z = N { a: 0, b: 0, c: 0, d: 0 }
    if w.k > 3 { z = n }
    io.println_i64(m.a as i64 + m.b as i64 * 10 + m.c as i64 * 1000 + m.d as i64 * 1000000)
    io.println_i64(w.n.c as i64 + w.k)
    io.println_i64((f.x * 100.0) as i64 + (f.y * 10000.0) as i64)
    io.println_i64(z.a as i64 + z.b as i64 + z.c as i64 + kept.b as i64)
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("split_narrow_fields", src);
    assert_eq!(code, 0, "{stdout}");
    // m = mix({4, -7, 65535, 9}, {1, 1002, 3, 4}): a = 4 + 4, b = -7 ^ 1002, c = 3, d = 4
    let b = (-7i64) ^ 1002;
    let line1 = 8 + b * 10 + 3 * 1000 + 4 * 1_000_000;
    // f = swap({1.5, -2.25}) = {-2.25, 1.5}: -225 + 15000
    assert_eq!(stdout, format!("{line1}\n12\n14775\n66780\n"));

    // A small function whose struct is split needs no frame at all.
    let dir = write_project(
        "split_leaf",
        &[(
            "main.str",
            "type P = { a: i64, b: i64 }\nvar seed: i64 = 4\nfn mulp(a: i64, b: i64) -> i64 {\n    let p = P { a: a, b: b }\n    let q = p\n    var r: i64 = 0\n    loop i in 0..q.a { r += q.b }\n    return r\n}\nup fn main() -> i64 { return mulp(seed, seed + 1) }\n",
        )],
    );
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    // The loop keeps it from being inlined into `main`.
    let f = function_disassembly(&text, "mulp");
    assert!(!f.contains("push rbp") && !f.contains("[rbp"), "a frame for a split struct:\n{f}");
}

#[test]
fn test_error_union_results_are_not_zeroed_before_being_written() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let dir = write_project(
        "no_zeroing",
        &[(
            "main.str",
            "type E =\n    | Empty\n    | Bad\nvar g: i64 = 3\nfn pick(n: i64) -> i64 ! E {\n    if n == 0 { return err(E.Empty) }\n    if n > 100 { return err(E.Bad) }\n    if n == 7 { return err(E.Bad) }\n    if n == 9 { return err(E.Bad) }\n    return ok(n * 2)\n}\nvar p: fn(i64) -> i64 ! E = pick\nup fn main() -> i64 { return p(g) catch { 0 } }\n",
        )],
    );
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let exe = dir.join("main.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(6));
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    let f = function_disassembly(&text, "pick");
    // Each return writes its tag and payload; zeroing the 16 bytes first was dead.
    assert!(!f.contains("xorps") && !f.contains("movups"), "zeroing before the result is written:\n{f}");
}

#[test]
fn test_near_jumps_are_short_and_addresses_fold_into_loads_and_stores() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let dir = write_project(
        "short_and_folded",
        &[(
            "main.str",
            "use std.mem\nfn sieve(limit: i64) -> i64 {\n    let flags = mem.alloc_pages((limit + 1) as u64)\n    defer mem.free_pages(flags)\n    var p: i64 = 2\n    loop p * p <= limit {\n        if flags[p] == 0 {\n            var m = p * p\n            loop m <= limit {\n                flags[m] = 1\n                m += p\n            }\n        }\n        p += 1\n    }\n    var count: i64 = 0\n    loop i in 2..(limit + 1) {\n        if flags[i] == 0 { count += 1 }\n    }\n    return count\n}\nup fn main() -> i64 { return sieve(1000) }\n",
        )],
    );
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let exe = dir.join("main.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(168), "primes below 1000");
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    let f = function_disassembly(&text, "sieve");
    // flags[m] = 1 is one store of a constant through base + index.
    assert!(f.contains("mov byte ptr [") && f.contains("], 1"), "no constant store through an index:\n{f}");
    assert!(f.contains("movzx") && f.contains(" + r"), "no load through base + index:\n{f}");
    // Every jump that reaches with a one-byte displacement has one.
    let could_be_short = |l: &&str| {
        let (long, hex) = (if l.contains(": E9 ") { 5 } else { 6 }, |s: &str| i64::from_str_radix(s, 16).unwrap());
        let at = hex(l.trim_start().split(':').next().unwrap());
        let to = hex(l.rsplit("0x").next().unwrap().trim());
        let rel = if to > at { to - (at + long) } else { to - (at + 2) };
        (-128..=127).contains(&rel)
    };
    let long_jumps: Vec<&str> =
        f.lines().filter(|l| l.contains(": E9 ") || l.contains(": 0F 8")).filter(could_be_short).collect();
    assert!(long_jumps.is_empty(), "long jumps that could be short:\n{}", long_jumps.join("\n"));
    assert!(f.contains(": EB ") || f.contains(": 7"), "no short jumps:\n{f}");
    assert!(!text.contains(" db 0x"), "undecoded bytes:\n{text}");
}

/// A `main` of `groups` groups of string and struct statements, as a code generator might
/// write; it prints a checksum.
fn long_main(groups: usize) -> String {
    let mut s = String::from("use std.io\n\ntype P = { a: i64, b: i64 }\n\nup fn main() -> i64 {\n    var s = \"hello world, this is a test\"\n    var p = P { a: 1, b: 2 }\n    var t: i64 = 0\n");
    for k in 0..groups {
        s.push_str(&format!(
            "    if s.len > {} {{\n        s = s[1..s.len]\n        p = P {{ a: p.b +% {k}, b: p.a ^ t }}\n    }} else {{\n        s = \"reset string {k}\"\n        t = t +% p.a\n    }}\n    loop i in 0..{} {{ t = t +% (s[0] as i64) *% {} }}\n",
            k % 7,
            k % 3 + 1,
            k % 13 + 1
        ));
    }
    s.push_str("    io.println_i64(t +% p.a +% p.b)\n    return 0\n}\n");
    s
}

/// A `main` of `groups` blocks that each fill and read a local array by a loop index.
fn array_main(groups: usize) -> String {
    let mut s = String::from("use std.io\n\nup fn main() -> i64 {\n    var t: i64 = 1\n");
    for k in 0..groups {
        s.push_str(&format!(
            "    {{\n        var buf{k}: [24]u8 = [0; 24]\n        loop i in 0..24 {{ buf{k}[i] = ((t +% i *% {}) & 255) as u8 }}\n        loop i in 0..24 {{ t = t *% 31 +% buf{k}[(i *% {}) % 24] as i64 }}\n    }}\n",
            k % 7 + 1,
            k % 5 + 3
        ));
    }
    s.push_str("    io.println_i64(t)\n    return 0\n}\n");
    s
}

#[test]
fn test_long_functions_compile_in_linear_time_with_small_frames() {
    // Kept in Rust: it times the compiler from outside.
    // BUGS 138 and 139: one 32k-line function took 26 s to compile and 3 GB of memory, and the
    // program it made overflowed the stack on entry with a 1.1 MB frame; 2,000 local arrays
    // took 73 s.
    for (name, src) in [("long_main", long_main(4000)), ("array_main", array_main(2000))] {
        let dir = write_project(name, &[("main.str", &src)]);
        let started = std::time::Instant::now();
        let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
        let took = started.elapsed();
        let exe = dir.join("main.exe");
        fs::write(&exe, &out.link.exe_bytes).unwrap();
        let run = Command::new(&exe).output().expect("run");
        let _ = fs::remove_dir_all(&dir);
        assert!(took.as_secs() < 15, "{name}: compiling took {took:?}");
        assert_eq!(run.status.code(), Some(0), "{name}: the program failed");
        assert!(!run.stdout.is_empty(), "{name}: no checksum printed");
        let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
        let main = function_disassembly(&text, "<main");
        let frame: usize = main
            .lines()
            .find_map(|l| l.split("sub rsp, ").nth(1).and_then(|n| n.trim().parse().ok()))
            .unwrap_or(0);
        assert!(frame < 4096, "{name}: main's frame is {frame} bytes");
    }
}

#[test]
fn test_a_frame_that_threatens_the_stack_is_warned_about() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    let dir = write_project(
        "large_frame",
        &[(
            "main.str",
            "use std.io\n\nup fn main() -> i64 {\n    var buf: [600000]u8 = [0; 600000]\n    loop i in 0..600000 {\n        buf[i] = (i & 7) as u8\n    }\n    io.println_i64(buf[7] as i64)\n    return 0\n}\n",
        )],
    );
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", "main.str", "-o", "main.exe"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stderr}");
    // A quarter of the 2 MiB a program's threads get is 512 KiB.
    assert!(stderr.contains("warning: `main` takes 587 KiB of stack each time it runs, a quarter or more"), "{stderr}");
    assert!(stderr.contains("most of it is `buf` (586 KiB)"), "{stderr}");
}

#[test]
fn test_a_result_field_set_from_the_old_value_of_its_target() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // `q2 = mq(p2, q2.x)` writes the result into a temporary that takes `q2.x` before `q2`
    // changes. Once the result is no longer zeroed first, the temporary's field is stored
    // once, from a variable reassigned before the field is read back; Mem2Reg must not take
    // the variable's later value for it.
    let src = r#"
use std.io

type P = { a: i64, b: i64 }
type Q = { x: i64, y: i64, z: i64 }

fn mk(a: i64, b: i64) -> P { return P { a: a, b: b } }
fn mq(p: P, c: i64) -> Q { return Q { x: p.a, y: p.b, z: c } }

up fn main() -> i64 {
    var p2 = mk(3, 15)
    var q2 = Q { x: 2, y: 6, z: 0 -% 2 }
    q2 = mq(p2, q2.x)
    io.println_i64(q2.x)
    io.println_i64(q2.z)
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("result_from_old_target", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "3\n2\n");
}

// ===== foreign calls: calling conventions, records by value, unwinding, alignment =====

/// Build a program from `tests/fixtures/ffi` beside the DLLs it calls, run it, and return its
/// exit code and output. The DLLs are built from the sources there by `build.sh`.
fn run_ffi_fixture(name: &str) -> (Option<i32>, String) {
    let fixtures = repo_root().join("tests/fixtures/ffi");
    let dir = std::env::temp_dir().join(format!("strata_ffi_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for file in ["cabi.dll", "eh.dll", "cdata.obj", &format!("{name}.str")] {
        fs::copy(fixtures.join(file), dir.join(file)).unwrap();
    }
    let out = compile_file(&dir.join(format!("{name}.str")), Some(std_dir())).expect("compile");
    let exe = dir.join(format!("{name}.exe"));
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe).current_dir(&dir).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    (run.status.code(), String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"))
}

#[test]
fn test_foreign_calls_pass_records_both_ways() {
    // Kept in Rust: it links Strata with DLLs and objects built from C, kept as fixtures.
    // Direct `extern` calls, `GetProcAddress` pointers typed `extern fn`, Strata functions
    // called back from C (wrapped where the conventions differ), C++ virtual methods through
    // `extern com fn`, a COM object implemented in Strata and called from C++, `extern fn`
    // definitions, a foreign function used as a value, and narrow integers whose upper bits
    // the other side leaves undefined.
    let (code, out) = run_ffi_fixture("boundary");
    assert_eq!(code, Some(0), "{out}");
    assert!(out.ends_with("wrong: 0\n"), "{out}");
    assert_eq!(out.matches("  ok\n").count(), 35, "{out}");
}

#[test]
fn test_errors_unwind_through_strata_frames() {
    // Kept in Rust: it links Strata with DLLs and objects built from C, kept as fixtures.
    // A C++ exception and a longjmp raised below Strata frames of every shape and caught in
    // C++ above them. The catcher must find every register a call preserves as it left them:
    // XMM6-XMM15 were lost until the unwind data described the XMM saves.
    let (code, out) = run_ffi_fixture("unwind");
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(out.matches("  ok\n").count(), 20, "{out}");
}

#[test]
fn test_imported_data_is_the_dlls_own_variable() {
    // Kept in Rust: it links Strata with DLLs and objects built from C, kept as fixtures.
    // `extern "dll" var`: integers, a record, an array, a float, a string pointer and a
    // function pointer a DLL exports, read and written in place from Strata, with the DLL's own
    // code seeing every write and Strata seeing the DLL's.
    let (code, out) = run_ffi_fixture("data");
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(out.matches("  ok\n").count(), 18, "{out}");
}

/// Build `name.str` from the ffi fixtures as an object, join it to the fixture objects listed
/// with Strata's object linker, and run the program with the fixture DLLs beside it.
fn run_linked_ffi_fixture(name: &str, src: Option<&str>, others: &[&str]) -> (Option<i32>, String, Vec<u8>) {
    let fixtures = repo_root().join("tests/fixtures/ffi");
    let dir = std::env::temp_dir().join(format!("strata_ffi_obj_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for file in ["cabi.dll", "eh.dll"] {
        fs::copy(fixtures.join(file), dir.join(file)).unwrap();
    }
    let path = dir.join(format!("{name}.str"));
    match src {
        Some(text) => fs::write(&path, text).unwrap(),
        None => {
            fs::copy(fixtures.join(format!("{name}.str")), &path).unwrap();
        }
    }
    let obj = compile_coff_obj(&path, Some(std_dir())).expect("compile object");
    // The other objects come first, so the Strata object's sections are placed after theirs.
    let other_bytes: Vec<Vec<u8>> = others.iter().map(|o| fs::read(fixtures.join(o)).unwrap()).collect();
    let mut inputs: Vec<&[u8]> = other_bytes.iter().map(|b| b.as_slice()).collect();
    inputs.push(&obj);
    let exe_bytes = strata::linker::link_coff_objects(&inputs).expect("link");
    let exe = dir.join(format!("{name}.exe"));
    fs::write(&exe, &exe_bytes).unwrap();
    let run = Command::new(&exe).current_dir(&dir).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    (run.status.code(), String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), exe_bytes)
}

#[test]
fn test_objects_carry_unwind_data() {
    // Kept in Rust: it links Strata with DLLs and objects built from C, kept as fixtures.
    // An object made with --obj carries `.xdata` and `.pdata`, and `strata link` gathers them
    // into the program's exception directory: a C++ exception unwinds through the Strata frames
    // of a program joined from objects as through one built directly. Both were missing.
    let (code, out, exe) = run_linked_ffi_fixture("unwind", None, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(out.matches("  ok\n").count(), 20, "{out}");
    let pe = u32::from_le_bytes(exe[0x3C..0x40].try_into().unwrap()) as usize;
    let exception_dir = pe + 24 + 112 + 3 * 8;
    let size = u32::from_le_bytes(exe[exception_dir + 4..exception_dir + 8].try_into().unwrap());
    assert!(size > 0 && size % 12 == 0, "exception directory size {size}");

    // In the object: one `RUNTIME_FUNCTION` per function, each field an ADDR32NB relocation.
    let fixtures = repo_root().join("tests/fixtures/ffi");
    let obj = compile_coff_obj(&fixtures.join("unwind.str"), Some(std_dir())).expect("compile object");
    let parsed = strata::linker::CoffObject::parse(&obj).expect("parse");
    let pdata = parsed.sections.iter().find(|s| s.name == ".pdata").expect(".pdata");
    let xdata = parsed.sections.iter().find(|s| s.name == ".xdata").expect(".xdata");
    assert!(!xdata.data.is_empty());
    assert_eq!(pdata.data.len() % 12, 0);
    assert_eq!(pdata.relocs.len(), pdata.data.len() / 4);
    assert!(pdata.relocs.iter().all(|r| r.reloc_type == 3), "ADDR32NB");
}

#[test]
fn test_object_data_joined_by_strata_link() {
    // Kept in Rust: it links Strata with DLLs and objects built from C, kept as fixtures.
    // `extern "obj" var`: variables defined in a C object, read and written from Strata, one
    // of them in `.bss`, which `strata link` did not place. The C object's 24 bytes of data
    // come first: the Strata object's `align(16)` globals were left 8 bytes off.
    let src = r#"use std.io

type Pt = { x: i32, y: i32 }
type V = align(16) { lo: u64, hi: u64 }

var v: V = V { lo: 1, hi: 2 }
let w: V = V { lo: 3, hi: 4 }

extern "obj" {
    var obj_counter: i32
    var obj_pt: Pt
    var obj_zero: [2]i64
    fn obj_get() -> i64
}

fn main() -> i32 {
    io.print_i64(obj_get())
    io.println("")
    obj_counter = 3
    obj_pt.x += 1
    obj_zero[1] = 2
    io.print_i64(obj_get())
    io.println("")
    io.print_i64(obj_pt.y as i64)
    io.println("")
    io.print_i64(((&v) as u64 % 16 + (&w) as u64 % 16) as i64)
    io.println("")
    return 0
}
"#;
    let (code, out, _) = run_linked_ffi_fixture("objvar", Some(src), &["cdata.obj"]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(out, "756\n2366\n6\n0\n");
}

#[test]
fn test_lua_host_example_type_checks() {
    // Kept in Rust: what the compiler says about a program it refuses.
    // The Lua binding and host (examples/lua_host) run only beside a lua54.dll, which is not
    // in the repository; checking them keeps the binding in step with the language.
    let main = repo_root().join("examples/lua_host/lua_host.str");
    let out = check_file(&main, Some(std_dir()));
    assert!(out.is_ok(), "{:?}", out.err());
}

#[test]
fn test_calling_convention_syntax_round_trips() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"type Pt = {
    x: i32,
    y: i32,
}

type Vtbl = {
    get: extern com fn(*u8) -> Pt,
    log: extern fn(*u8, ...) -> i32,
}

extern "user32.dll" fn MessageBeep(kind: u32) -> i32
extern "x.dll" win64 fn Fast(a: i64) -> i64

extern "ole32.dll" win64 {
    fn CoInitializeEx(reserved: *u8, flags: u32) -> i32
    up fn CoUninitialize()
}

extern "python3.dll" var _Py_NoneStruct: [16]u8
up extern "x.dll" var counter: i32

extern "x.dll" {
    var table: [4]i64
    fn tick() -> i64
}

extern fn on_event(p: Pt) -> i64 {
    return p.x as i64
}

extern com fn get(self: *u8) -> Pt {
    return Pt { x: 1, y: 2 }
}

up fn main() -> i64 {
    let f: extern fn(Pt) -> i64 = on_event
    return 0
}
"#;
    let once = strata::fmt::format_source(src, "conv.str").expect("format");
    assert_eq!(once, src, "the formatter changed the conventions or the block");
    let dir = write_project("conv_syntax", &[("main.str", src)]);
    let out = compile_file(&dir.join("main.str"), Some(std_dir()));
    let _ = fs::remove_dir_all(&dir);
    assert!(out.is_ok(), "{:?}", out.err());
}

#[test]
fn test_calling_convention_misuse_is_explained() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let cases = [
        (
            "conv_value",
            "type Pt = { x: i32, y: i32 }\nextern \"x.dll\" fn take(cb: extern fn(Pt) -> i64) -> i64\nfn cb(p: Pt) -> i64 { return 1 }\nup fn main() -> i64 {\n    let g = cb\n    return take(g)\n}\n",
            "a function value keeps its calling convention",
        ),
        (
            "conv_cast",
            "fn cb(a: i64) -> i64 { return a }\nup fn main() -> i64 {\n    let g = cb as extern fn(i64) -> i64\n    return 0\n}\n",
            "the two are called differently",
        ),
        ("conv_generic", "extern fn f[T](x: T) -> T { return x }\nup fn main() -> i64 { return 0 }\n", "cannot have type parameters"),
        ("conv_com_this", "extern com fn f(x: i64) -> i64 { return x }\nup fn main() -> i64 { return 0 }\n", "('this') as a pointer first"),
        ("conv_main", "extern fn main() -> i64 { return 0 }\n", "cannot be 'extern'"),
        ("conv_variadic", "fn f(g: fn(i32, ...) -> i32) -> i32 { return 0 }\nup fn main() -> i64 { return 0 }\n", "only a foreign function type"),
        ("conv_unknown", "extern \"x.dll\" stdcall fn f(a: i32) -> i32\nup fn main() -> i64 { return 0 }\n", "unknown calling convention 'stdcall'"),
        ("conv_up_block", "up extern \"x.dll\" {\n    fn f()\n}\nup fn main() -> i64 { return 0 }\n", "cannot be applied to an extern block"),
        ("conv_align", "type A = align(32) { a: u8 }\nup fn main() -> i64 { return 0 }\n", "expected alignment of 1, 2, 4, 8, or 16 bytes"),
        // A `com` function type without `this` crashed the compiler when a Strata function
        // was converted to it: the hidden result pointer had nowhere to go.
        ("conv_com_type", "type Pt = { x: i32, y: i32 }
fn mk() -> Pt { return Pt { x: 1, y: 2 } }
up fn main() -> i64 {
    let f: extern com fn() -> Pt = mk
    return 0
}
", "('this') as a pointer first"),
        ("data_conv", "extern \"x.dll\" win64 var v: i32\nup fn main() -> i64 { return 0 }\n", "applies to functions, not to imported data"),
        ("data_init", "extern \"x.dll\" var v = 3\nup fn main() -> i64 { return 0 }\n", "imported data has no initializer"),
        ("data_call", "extern \"x.dll\" var v: i32\nup fn main() -> i64 { v()\n return 0 }\n", "is data imported from \"x.dll\", not a function"),
        ("data_void", "extern \"x.dll\" var v: void\nup fn main() -> i64 { return 0 }\n", "must have a type with a size"),
    ];
    for (name, src, want) in cases {
        let err = check_snippet_error(name, src);
        assert!(err.contains(want), "{name}: {err}");
    }
}

#[test]
fn test_record_alignment() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"
use std.io

type M128 = align(16) {
    lo: u64,
    hi: i64,
}
type Small = align(16) { a: u8 }
type Holder = { tag: i32, m: M128 }
type Pk = align(8) packed(2) { a: u8, b: u32 }

var gm: M128 = M128 { lo: 1, hi: 2 }
var gpad: u8 = 0
var gm2: M128 = M128 { lo: 3, hi: 4 }

fn misaligned(n: i64) -> i64 {
    var x: u8 = 1
    var m = M128 { lo: n as u64, hi: n }
    let p = &m
    let off = (p as i64) & 15
    if n > 0 { return off + misaligned(n - 1) }
    return off + x as i64 - 1
}

up fn main() -> i64 {
    io.println_i64(sizeof(M128) as i64)
    io.println_i64(sizeof(Small) as i64)
    io.println_i64(sizeof(Holder) as i64)
    io.println_i64(sizeof(Pk) as i64)
    var h = Holder { tag: 1, m: M128 { lo: 5, hi: 6 } }
    io.println_i64((&h.m as i64) - (&h as i64))
    io.println_i64(misaligned(4))
    io.println_i64(((&gm as i64) & 15) + ((&gm2 as i64) & 15))
    var arr: [3]Small = [Small { a: 1 }, Small { a: 2 }, Small { a: 3 }]
    io.println_i64((&arr[1] as i64) - (&arr[0] as i64))
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("record_alignment", src);
    assert_eq!(code, 0);
    // sizes 16, 16, 32, 8; field offset 16; no misaligned local or global; array stride 16
    assert_eq!(stdout, "16\n16\n32\n8\n16\n0\n0\n16\n");
}

#[test]
fn test_bug147_main_returning_nothing_exits_with_zero() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // `main` ending in a call became a jump to it, and the startup passed on whatever the
    // callee left in RAX: printing a line made `strata run` report failure (WriteFile's 1).
    let (code, stdout) = compile_and_run_snippet(
        "bug147_void_main",
        "use std.io\n\nfn main() {\n    io.println(\"hi\")\n}\n",
    );
    assert_eq!((code, stdout.as_str()), (0, "hi\n"));
    let (code, _) = compile_and_run_snippet(
        "bug147_void_main_value",
        "fn seven() -> i64 {\n    return 7\n}\n\nfn main() {\n    let _ = seven()\n}\n",
    );
    assert_eq!(code, 0);
    // A narrow result is the exit code, extended.
    let (code, _) = compile_and_run_snippet(
        "bug147_u8_main",
        "fn wide(v: i64) -> i64 {\n    return v * 0x1001\n}\n\nfn main() -> u8 {\n    return wide(0x34) as u8\n}\n",
    );
    assert_eq!(code, 0x34);
}

#[test]
fn test_bug147_main_signature_is_checked() {
    // Kept in Rust: what the compiler says about a program it refuses.
    // The startup gives `main` no arguments and no memory for a result: a record result was
    // written through whatever RCX held at process start, and others exited with pointer bits.
    let dir = std::env::temp_dir().join(format!("strata_bug147_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.str");
    for (name, source) in [
        ("params", "fn main(a: i64) -> i64 {\n    return a\n}\n"),
        ("str", "fn main() -> str {\n    return \"x\"\n}\n"),
        ("record", "type R = {\n    a: i64,\n    b: i64,\n    c: i64,\n}\n\nfn main() -> R {\n    return R { a: 1, b: 2, c: 3 }\n}\n"),
        ("float", "fn main() -> f64 {\n    return 1.0\n}\n"),
        ("bool", "fn main() -> bool {\n    return true\n}\n"),
        ("error_union", "type E =\n    | Bad\n\nfn main() -> void ! E {\n    return ok()\n}\n"),
    ] {
        fs::write(&main, source).unwrap();
        let err = check_file(&main, Some(std_dir())).unwrap_err();
        assert!(err.message.contains("'main' takes no parameters and returns nothing or an integer"), "{name}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug148_long_functions_of_records_compile_quickly() {
    // Kept in Rust: it times the compiler from outside.
    // Each of these took time growing with the square (or worse) of the function's length:
    // local value numbering and the load/store cache scanned all they knew at every
    // redefinition or store, the zeroing pass shifted the block for each removal and scanned
    // to its end past padding, a padded record's fields were defined twice and so never
    // constant, and register assignment recorded a conflict with every live frame address.
    // With a release compiler these took 2, 9, 3, 7 and 13 seconds; now well under one each.
    fn padded(n: usize) -> String {
        let mut s = String::from("type P = {\n    a: u8,\n    b: i64,\n}\n\nfn keep(p: *P, q: *P) -> i64 {\n    return p.b + q.b\n}\n\nfn main() -> i64 {\n    var s: i64 = 0\n");
        for i in 0..n {
            s += &format!("    var p{i} = P {{ a: {}, b: s }}\n", i % 200);
        }
        s += "    var t: i64 = 0\n";
        for i in (0..n).step_by(2) {
            s += &format!("    t += keep(&p{i}, &p{})\n", i + 1);
        }
        s + "    return t & 1\n}\n"
    }
    fn records(n: usize) -> String {
        let mut s = String::from("type R = {\n    a: i64,\n    b: i64,\n}\n\nfn main() -> i64 {\n    var s: i64 = 0\n");
        for i in 0..n {
            s += &format!("    let r{i} = R {{ a: {i}, b: s }}\n    s = s +% r{i}.a +% r{i}.b\n");
        }
        s + "    return s & 1\n}\n"
    }
    fn array_stores(n: usize) -> String {
        let mut s = String::from("type P = {\n    a: u8,\n    b: i64,\n}\n\nfn main() -> i64 {\n    var a: [64]P = [P { a: 0, b: 0 }; 64]\n    var s: i64 = 1\n");
        for i in 0..n {
            s += &format!("    a[{}] = P {{ a: {}, b: s }}\n    s = s * 3 % 1000003 + {i}\n", i % 64, i % 200);
        }
        s + "    return (a[5].b + s) & 1\n}\n"
    }
    fn live_addresses(n: usize) -> String {
        let mut s = String::from("type P = {\n    a: i64,\n    b: i64,\n    c: i64,\n    d: i64,\n    e: i64,\n}\n\nfn big(p: *P, v: i64) -> i64 {\n    var s = v\n");
        for c in ["a", "b", "c", "d", "e"] {
            s += &format!("    s = s *% 31 +% p.{c}\n    p.{c} = s ^ 3\n");
        }
        s += "    loop k in 0..3 {\n        s = s +% k\n    }\n    return s\n}\n\nfn main() -> i64 {\n    var t: i64 = 0\n";
        for i in 0..n {
            s += &format!("    var p{i} = P {{ a: {i}, b: t, c: 1, d: 2, e: 3 }}\n    t = t +% big(&p{i}, {i})\n");
        }
        for i in 0..n {
            s += &format!("    t = t +% big(&p{i}, t)\n");
        }
        s + "    return t & 1\n}\n"
    }
    // The speed: each long function compiles well inside a limit the quadratic passes went far
    // past. These are stress inputs for the compiler, one function repeating one pattern, so
    // they are compiled in memory and never written out or run: a program that is nothing but
    // 6000 copies of one store looks enough like packed code that antivirus models can flag it.
    let limit = if cfg!(debug_assertions) { 60.0 } else { 5.0 };
    let dir = std::env::temp_dir().join(format!("strata_bug148_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for (name, src) in [
        ("padded", padded(6000)),
        ("records", records(6000)),
        ("array_stores", array_stores(6000)),
        ("live_addresses", live_addresses(3000)),
    ] {
        let file = dir.join(format!("{name}.str"));
        fs::write(&file, &src).unwrap();
        let started = std::time::Instant::now();
        let out = compile_file(&file, Some(std_dir())).unwrap_or_else(|e| panic!("{name}: {e}"));
        let took = started.elapsed().as_secs_f64();
        assert!(!out.link.exe_bytes.is_empty(), "{name}");
        assert!(took < limit, "{name} took {took:.2}s to compile; the limit is {limit}s");
    }
    let _ = fs::remove_dir_all(&dir);
    // The code: the same patterns at a size of ordinary code, built and run.
    let (code, _) = compile_and_run_snippet("bug148_padded", &padded(200));
    assert_eq!(code, 0);
    let (code, _) = compile_and_run_snippet("bug148_records", &records(200));
    // s becomes 2s + i (wrapping) each step, so its last bit is that of the last i, 199.
    assert_eq!(code, 1);
    let (code, _) = compile_and_run_snippet("bug148_array_stores", &array_stores(200));
    assert!(code == 0 || code == 1);
    let (code, _) = compile_and_run_snippet("bug148_live_addresses", &live_addresses(100));
    assert!(code == 0 || code == 1);
}

#[test]
fn test_bug149_walk_dir_lists_links_without_entering_them() {
    // Kept in Rust: it makes a directory junction with `mklink`, outside the program.
    // A junction back up to the root sent the walk round until the path was too long for
    // Windows, and the whole walk failed.
    let dir = std::env::temp_dir().join(format!("strata_bug149_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("root").join("sub")).unwrap();
    fs::write(dir.join("root").join("sub").join("f.txt"), "x").unwrap();
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(dir.join("root").join("sub").join("loop"))
        .arg(dir.join("root"))
        .output()
        .expect("run mklink");
    assert!(made.status.success(), "mklink: {}", String::from_utf8_lossy(&made.stderr));
    let root = dir.join("root").to_string_lossy().replace('\\', "/");
    let src = format!(
        r#"
use std.io
use std.fs
use std.mem

fn main() -> i64 {{
    var arena = mem.Arena.pages(16 * 1024 * 1024)
    let entries = fs.walk_dir("{root}", &arena) catch {{
        return 2
    }}
    loop i in 0..entries.len {{
        io.print(entries.ptr[i].rel_path)
        io.print(if entries.ptr[i].is_dir {{ " dir" }} else {{ " file" }})
        io.println("")
    }}
    return 0
}}
"#
    );
    let (code, stdout) = compile_and_run_snippet("bug149_walk", &src);
    let _ = Command::new("cmd").args(["/c", "rmdir"]).arg(dir.join("root").join("sub").join("loop")).output();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0);
    let mut lines: Vec<&str> = stdout.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, ["sub dir", "sub\\f.txt file", "sub\\loop dir"]);
}

#[test]
fn test_match_dispatch_uses_jump_tables_and_binary_search() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // Each function is checked against the same match written in Rust, on every value
    // near a pattern's edge. Inputs come from `var` arrays so nothing folds at compile time.
    let dense_in: Vec<i64> = (-2..=13).chain([i64::MAX, -i64::MAX, 1 << 40]).collect();
    let dense = |x: i64| match x {
        0 => 10,
        1 | 2 => 11,
        3..=6 => 12,
        8 => 13,
        9 => 14,
        10 => 15,
        _ => 16,
    };
    let lex = |c: u8| match c {
        b'0'..=b'9' => 1,
        b'a'..=b'z' | b'A'..=b'Z' | b'_' => 2,
        b' ' | 9 | 10 | 13 => 3,
        b'+' | b'-' | b'*' | b'/' => 4,
        b'(' | b')' => 5,
        _ => 0,
    };
    let sparse_keys = [-1_000_000i64, -7, 0, 5000, 65536, 1_000_000_007, i64::MAX];
    let sparse_in: Vec<i64> =
        sparse_keys.iter().flat_map(|&k| [k.wrapping_sub(1), k, k.wrapping_add(1)]).chain([-i64::MAX]).collect();
    let sparse = |x: i64| sparse_keys.iter().position(|&k| k == x).map_or(8, |p| p as i64 + 1);
    let wide_in: Vec<u64> = vec![
        0, 1, 5, 9, 10, 11, 12, 13, 0x7FFF_FFFF_FFFF_FFFD, 0x7FFF_FFFF_FFFF_FFFE, 0x7FFF_FFFF_FFFF_FFFF,
        0x8000_0000_0000_0000, 0x8000_0000_0000_0001, 0x8000_0000_0000_0002, u64::MAX - 1, u64::MAX,
    ];
    let wide = |x: u64| match x {
        0 => 1,
        1..=9 => 2,
        0x7FFF_FFFF_FFFF_FFFE..=0x8000_0000_0000_0001 => 3,
        u64::MAX => 4,
        10 | 12 => 5,
        _ => 6,
    };
    let small = |x: i8, g: i64| match x {
        -128 => 1,
        -3..=-1 => 2,
        0 if g > 0 => 3,
        0 => 4,
        1 | 3 | 5 => 5,
        127 => 6,
        _ => 7,
    };
    let op_cost = |k: i64| [1, 1, 3, 20, 2, 40 + k, 2 * k][k as usize];

    let list = |v: Vec<String>| v.join(", ");
    let src = format!(
        r#"use std.io

var DENSE: [{nd}]i64 = [{dense_vals}]
var SPARSE: [{ns}]i64 = [{sparse_vals}]
var WIDE: [{nw}]i64 = [{wide_vals}]

type Op = | Add | Sub | Mul | Div | Neg | Lit(i64) | Var(i64)

fn dense(x: i64) -> i64 {{
    match x {{
        0 => return 10
        1 | 2 => return 11
        3..=6 => return 12
        8 => return 13
        9 => return 14
        10 => return 15
        _ => return 16
    }}
    return 0
}}

fn lex(c: u8) -> i64 {{
    match c {{
        '0'..='9' => return 1
        'a'..='z' | 'A'..='Z' | '_' => return 2
        ' ' | 9 | 10 | 13 => return 3
        '+' | '-' | '*' | '/' => return 4
        '(' | ')' => return 5
        _ => return 0
    }}
    return 0
}}

fn sparse(x: i64) -> i64 {{
    match x {{
        -1000000 => return 1
        -7 => return 2
        0 => return 3
        5000 => return 4
        65536 => return 5
        1000000007 => return 6
        0x7FFFFFFFFFFFFFFF => return 7
        _ => return 8
    }}
    return 0
}}

fn wide(x: u64) -> i64 {{
    match x {{
        0 => return 1
        1..=9 => return 2
        0x7FFFFFFFFFFFFFFE..=0x8000000000000001 => return 3
        0xFFFFFFFFFFFFFFFF => return 4
        10 | 12 => return 5
        _ => return 6
    }}
    return 0
}}

fn small(x: i8, g: i64) -> i64 {{
    match x {{
        -128 => return 1
        -3..=-1 => return 2
        0 if g > 0 => return 3
        0 => return 4
        1 | 3 | 5 => return 5
        127 => return 6
    }}
    return 7
}}

fn make(k: i64) -> Op {{
    match k {{
        0 => return Op.Add
        1 => return Op.Sub
        2 => return Op.Mul
        3 => return Op.Div
        4 => return Op.Neg
        5 => return Op.Lit(40 + k)
        _ => return Op.Var(2 * k)
    }}
    return Op.Add
}}

fn op_cost(o: Op) -> i64 {{
    match o {{
        Op.Add | Op.Sub => return 1
        Op.Mul => return 3
        Op.Div => return 20
        Op.Neg => return 2
        Op.Lit(n) => return n
        Op.Var(n) => return n
    }}
}}

var COUNT: i64 = 256

fn main() -> i64 {{
    loop i in 0..{nd} {{ io.println_i64(dense(DENSE[i])) }}
    loop i in 0..COUNT {{ io.println_i64(lex(i as u8)) }}
    loop i in 0..{ns} {{ io.println_i64(sparse(SPARSE[i])) }}
    loop i in 0..{nw} {{ io.println_i64(wide(WIDE[i] as u64)) }}
    loop i in 0..COUNT {{ io.println_i64(small(i as i8, 0) * 10 + small(i as i8, 1)) }}
    loop k in 0..(COUNT - 249) {{ io.println_i64(op_cost(make(k))) }}
    return 0
}}
"#,
        nd = dense_in.len(),
        dense_vals = list(dense_in.iter().map(|v| v.to_string()).collect()),
        ns = sparse_in.len(),
        sparse_vals = list(sparse_in.iter().map(|v| v.to_string()).collect()),
        nw = wide_in.len(),
        wide_vals = list(wide_in.iter().map(|&v| (v as i64).to_string()).collect()),
    );

    let mut expected = String::new();
    let mut put = |v: i64| expected.push_str(&format!("{v}\n"));
    dense_in.iter().for_each(|&x| put(dense(x)));
    (0..=255u8).for_each(|c| put(lex(c)));
    sparse_in.iter().for_each(|&x| put(sparse(x)));
    wide_in.iter().for_each(|&x| put(wide(x)));
    (0..256).for_each(|i| put(small(i as u8 as i8, 0) * 10 + small(i as u8 as i8, 1)));
    (0..7).for_each(|k| put(op_cost(k)));

    let dir = std::env::temp_dir().join(format!("strata_switch_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(&file, &src).unwrap();
    let (code, stdout) = compile_and_run_file(&file);
    assert_eq!(code, 0);
    assert_eq!(stdout, expected);

    // The shapes: dense matches become jump tables; the sparse one, a binary search.
    let out = compile_file(&file, Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let dump = out.ir.dump();
    let body_of = |name: &str| -> String {
        let at = dump.find(&format!("_{name}(")).unwrap_or_else(|| panic!("no fn {name} in the IR"));
        dump[at..].split("\n}\n").next().unwrap().to_string()
    };
    // Where an arm does more than return a constant, a jump table; where every arm only
    // returns one, a table of the values instead
    // (`test_match_of_constants_reads_a_table_of_values`).
    for name in ["small", "make", "op_cost"] {
        assert!(body_of(name).contains("Switch {"), "{name} has no switch:\n{}", body_of(name));
    }
    for name in ["dense", "lex", "wide"] {
        let ir = body_of(name);
        assert!(!ir.contains("Switch {") && ir.contains("GlobalAddr {"), "{name} has no table of values:\n{ir}");
    }
    let sparse_ir = body_of("sparse");
    assert!(!sparse_ir.contains("Switch {") && sparse_ir.contains("op: Lt"), "{sparse_ir}");
    assert!(!sparse_ir.contains("op: Eq"), "the sparse match still compares for equality:\n{sparse_ir}");

    // The disassembly shows tables as data, and every entry lands on an instruction of its
    // own function.
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    assert!(text.contains("jump table"), "{text}");
    assert!(!text.contains(" db 0x"), "undecoded bytes:\n{text}");
    for func in text.split("\n0x").skip(1) {
        let starts: std::collections::HashSet<&str> = func
            .lines()
            .filter(|l| l.starts_with("  ") && !l.contains(".dd ") && !l.contains("jump table"))
            .map(|l| l.trim_start().split(':').next().unwrap())
            .collect();
        for entry in func.lines().filter(|l| l.contains(".dd 0x")) {
            let target = entry.split(".dd 0x").nth(1).unwrap().split_whitespace().next().unwrap();
            assert!(starts.contains(target), "table entry {target} is not an instruction of its function:\n{func}");
        }
    }
}

#[test]
fn test_match_of_constants_reads_a_table_of_values() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // A match whose arms only produce constants reads them from read-only tables instead
    // of jumping to an arm. Each function is checked against Rust on every key, its
    // neighbours and the extremes; inputs come from `var` arrays so nothing folds.
    // (first key, the values of the keys from it on, the load those values need)
    let widths: [(i64, &[i64], &str); 9] = [
        (0, &[-5, 100, -128, 127, 0], "B1, signed: true"),
        (10, &[0, 255, 200, 1, 2], "B1, signed: false"),
        (-3, &[-32768, 32767, 5, 6, 7], "B2, signed: true"),
        (0, &[65535, 40000, 0, 1, 2], "B2, signed: false"),
        (7, &[-2147483648, 2147483647, 1, 2, 3], "B4, signed: true"),
        (0, &[4294967295, 3000000000, 0, 1, 2], "B4, signed: false"),
        (5_000_000_000, &[i64::MAX, -i64::MAX, -1, 4294967296, 0], "B8"),
        (-i64::MAX, &[-129, 0, 1, 2, 3], "B2, signed: true"),
        (i64::MAX - 4, &[256, 0, 1, 2, 3], "B2, signed: true"),
    ];
    let extremes = [i64::MAX, -i64::MAX, 0, -1, 1];
    let keys_near = |base: i64, n: usize| -> Vec<i64> {
        (-2..n as i64 + 2).map(|d| base.wrapping_add(d)).chain(extremes).collect()
    };
    let width_fn = |base: i64, vals: &[i64], x: i64| -> i64 {
        let d = x.wrapping_sub(base);
        if (0..vals.len() as i64).contains(&d) { vals[d as usize] } else { 1 }
    };

    let by_return = |x: i64| match x {
        1 => 11,
        2 => 22,
        3 | 4 => 34,
        6 => 66,
        _ => -1,
    };
    let by_let = |c: u8| {
        let y = match c {
            b'a' => 5,
            b'b' => 7,
            b'c' | b'd' => 9,
            b'f' => 13,
            _ => -1,
        };
        y * 3 + 1
    };
    let pair = |x: i64| match x {
        0 => 102,
        1 => 304,
        2 => 506,
        3 => 708,
        4 => 910,
        _ => 0,
    };
    let scale = |x: i64| match x {
        0 => 0.5,
        1 => 1.25,
        2 => -2.75,
        3 => 1000.125,
        4 => 3.0,
        _ => 0.0,
    };
    let prime = |x: i64| matches!(x, 2 | 3 | 5 | 7 | 11 | 13);
    let holes = |x: i64| match x {
        0 => 1,
        1 => 2,
        3 => 4,
        4 => 5,
        5 => 6,
        _ => x.wrapping_mul(2),
    };
    let edge = |x: i64| match x {
        0..=4 => x + 1,
        _ => x.wrapping_mul(2),
    };

    let list = |v: &[i64]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ");
    let small_in: Vec<i64> = (-2..=16).chain(extremes).collect();
    let mut src = String::from("use std.io\n\n");
    src.push_str(&format!("var SMALL: [{}]i64 = [{}]\n", small_in.len(), list(&small_in)));
    for (k, &(base, vals, _)) in widths.iter().enumerate() {
        let keys = keys_near(base, vals.len());
        src.push_str(&format!("var IN{k}: [{}]i64 = [{}]\n", keys.len(), list(&keys)));
        src.push_str(&format!("\nfn w{k}(x: i64) -> i64 {{\n    return match x {{\n"));
        for (i, v) in vals.iter().enumerate() {
            src.push_str(&format!("        {} => {v}\n", base + i as i64));
        }
        src.push_str("        _ => 1\n    }\n}\n");
    }
    src.push_str(
        r#"
fn by_return(x: i64) -> i64 {
    match x {
        1 => return 11
        2 => return 22
        3 | 4 => return 34
        6 => return 66
        _ => return -1
    }
    return 0
}

fn by_let(c: u8) -> i64 {
    let y = match c {
        'a' => 5
        'b' => 7
        'c' | 'd' => 9
        'f' => 13
        _ => -1
    }
    return y * 3 + 1
}

fn pair(x: i64) -> i64 {
    var a: i64 = 0
    var b: i64 = 0
    match x {
        0 => { a = 1
               b = 2 }
        1 => { a = 3
               b = 4 }
        2 => { a = 5
               b = 6 }
        3 => { a = 7
               b = 8 }
        4 => { a = 9
               b = 10 }
        _ => {}
    }
    return a * 100 + b
}

fn scale(x: i64) -> f64 {
    return match x {
        0 => 0.5
        1 => 1.25
        2 => -2.75
        3 => 1000.125
        4 => 3.0
        _ => 0.0
    }
}

fn scale32(x: i64) -> f32 {
    return match x {
        0 => 0.5
        1 => 1.25
        2 => -2.75
        3 => 1000.125
        4 => 3.0
        _ => 0.0
    }
}

fn prime(x: i64) -> bool {
    return match x {
        2 | 3 | 5 | 7 | 11 | 13 => true
        _ => false
    }
}

fn holes(x: i64) -> i64 {
    return match x {
        0 => 1
        1 => 2
        3 => 4
        4 => 5
        5 => 6
        _ => x * 2
    }
}

fn edge(x: i64) -> i64 {
    return match x {
        0 => 1
        1 => 2
        2 => 3
        3 => 4
        4 => 5
        _ => x * 2
    }
}

// Called through these, each stays a function to look at.
var p_by_return: fn(i64) -> i64 = by_return
var p_by_let: fn(u8) -> i64 = by_let
var p_pair: fn(i64) -> i64 = pair
var p_scale: fn(i64) -> f64 = scale
var p_scale32: fn(i64) -> f32 = scale32
var p_prime: fn(i64) -> bool = prime
var p_holes: fn(i64) -> i64 = holes
var p_edge: fn(i64) -> i64 = edge

var COUNT: i64 = 256
"#,
    );
    let names: Vec<String> = (0..widths.len()).map(|k| format!("w{k}")).collect();
    src.push_str(&format!("var PW: [{}]fn(i64) -> i64 = [{}]\n\nfn main() -> i64 {{\n", names.len(), names.join(", ")));
    for (k, &(base, vals, _)) in widths.iter().enumerate() {
        let n = keys_near(base, vals.len()).len();
        src.push_str(&format!("    loop i in 0..{n} {{ io.println_i64((PW[{k}])(IN{k}[i])) }}\n"));
    }
    src.push_str(&format!(
        r#"    loop i in 0..{n} {{ io.println_i64(p_by_return(SMALL[i])) }}
    loop i in 0..COUNT {{ io.println_i64(p_by_let(i as u8)) }}
    loop i in 0..{n} {{ io.println_i64(p_pair(SMALL[i])) }}
    loop i in 0..{n} {{ io.println_i64((p_scale(SMALL[i]) * 1000.0) as i64) }}
    loop i in 0..{n} {{ io.println_i64((p_scale32(SMALL[i]) * 1000.0) as i64) }}
    loop i in 0..{n} {{ io.println_i64(p_prime(SMALL[i]) as i64) }}
    loop i in 0..{n} {{ io.println_i64(p_holes(SMALL[i])) }}
    loop i in 0..{n} {{ io.println_i64(p_edge(SMALL[i])) }}
    return 0
}}
"#,
        n = small_in.len()
    ));

    let mut expected = String::new();
    let mut put = |v: i64| expected.push_str(&format!("{v}\n"));
    for &(base, vals, _) in &widths {
        keys_near(base, vals.len()).into_iter().for_each(|x| put(width_fn(base, vals, x)));
    }
    small_in.iter().for_each(|&x| put(by_return(x)));
    (0..=255u8).for_each(|c| put(by_let(c)));
    small_in.iter().for_each(|&x| put(pair(x)));
    small_in.iter().for_each(|&x| put((scale(x) * 1000.0) as i64));
    small_in.iter().for_each(|&x| put((scale(x) as f32 * 1000.0) as i64));
    small_in.iter().for_each(|&x| put(prime(x) as i64));
    small_in.iter().for_each(|&x| put(holes(x)));
    small_in.iter().for_each(|&x| put(edge(x)));

    let dir = std::env::temp_dir().join(format!("strata_value_tables_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(&file, &src).unwrap();
    let (code, stdout) = compile_and_run_file(&file);
    assert_eq!(code, 0);
    assert_eq!(stdout, expected);

    let out = compile_file(&file, Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let dump = out.ir.dump();
    let body_of = |name: &str| -> String {
        let at = dump.find(&format!("_{name}(")).unwrap_or_else(|| panic!("no fn {name} in the IR"));
        dump[at..].split("\n}\n").next().unwrap().to_string()
    };
    let table_of_values = |name: &str| {
        let ir = body_of(name);
        assert!(!ir.contains("Switch {") && ir.contains("GlobalAddr {"), "{name} has no table of values:\n{ir}");
        ir
    };
    // Each table's entries are as narrow as its values allow.
    for (k, &(_, _, load)) in widths.iter().enumerate() {
        let ir = table_of_values(&format!("w{k}"));
        assert!(ir.contains(&format!("size: {load}")), "w{k} should load {load}:\n{ir}");
    }
    for name in ["by_return", "by_let", "prime", "edge"] {
        table_of_values(name);
    }
    assert_eq!(table_of_values("pair").matches("Load {").count(), 2, "pair reads one table per value");
    assert!(table_of_values("scale").contains("size: F64"));
    assert!(table_of_values("scale32").contains("size: F32"));
    // A key inside the table that goes to an arm computing its value keeps the jump table.
    assert!(body_of("holes").contains("Switch {"), "{}", body_of("holes"));

    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    assert!(text.contains("_w0_values_"), "{text}");
    assert!(!text.contains(" db 0x"), "undecoded bytes:\n{text}");
}

#[test]
fn test_if_and_match_expression_blocks() {
    // Kept in Rust: it checks the formatter on source text.
    // A branch of an `if` or `match` expression may be a block: statements, then the value
    // of its last line. Results are checked against the same code in Rust.
    let src = r#"use std.io

type Pt = { x: i64, y: i64 }
type Shape = | Dot | Line(i64) | Rect(i64, i64)

var IN: [6]i64 = [0, 1, 2, 3, 4, 7]
var LOG: i64 = 0

fn note(k: i64) {
    LOG = LOG * 10 + k
}

// Statements before the value, in both branches.
fn grade(x: i64) -> i64 {
    let g = if x > 2 {
        let doubled = x * 2
        var bonus = 1
        bonus += doubled
        bonus
    } else {
        note(1)
        x - 10
    }
    return g
}

// Block arms with bindings and a guard; an `if` and a `match` as the last line.
fn area(s: Shape, scale: i64) -> i64 {
    return match s {
        Shape.Dot => 0
        Shape.Line(n) => {
            let len = n * scale
            if len > 10 { 10 } else { len }
        }
        Shape.Rect(w, h) if w == h => {
            let side = w * scale
            side * side
        }
        Shape.Rect(w, h) => {
            var a = w * h
            a = a * scale
            match a % 2 {
                0 => a
                _ => a + 1
            }
        }
    }
}

// A record built in a block while the variable it replaces is still read.
fn swap_if(p: Pt, flip: bool) -> Pt {
    var q = p
    q = if flip {
        let t = q.x
        Pt { x: q.y, y: t }
    } else {
        q
    }
    return q
}

fn ratio(x: i64) -> f64 {
    return if x == 0 {
        let base = 0.5
        base * 2.0
    } else {
        let f = x as f64
        f / 4.0
    }
}

// The block's `defer` runs after its value is worked out.
fn deferred(x: i64) -> i64 {
    var t = x
    let v = if x > 0 {
        defer {
            t = 100
        }
        t + 1
    } else {
        0
    }
    return v * 1000 + t
}

// `return` inside a block.
fn early(x: i64) -> i64 {
    let v = if x < 0 {
        if x < -5 {
            return -100
        }
        x * 2
    } else {
        x
    }
    return v + 1
}

// `break` and `continue` inside blocks.
fn sum_until(limit: i64) -> i64 {
    var sum = 0
    loop i in 0..10 {
        let v = match i % 3 {
            0 => {
                if i > limit {
                    break
                }
                i
            }
            1 => {
                if i == 4 {
                    continue
                }
                i * 10
            }
            _ => 0
        }
        sum += v
    }
    return sum
}

// Branches with no value still run.
fn side(k: i64) {
    let _ = match k {
        0 => note(3)
        _ => {
            note(4)
            note(5)
        }
    }
    let _ = if k == 0 { note(6) } else { note(7) }
}

fn main() -> i64 {
    loop i in 0..6 {
        let x = IN[i]
        io.println_i64(grade(x))
        io.println_i64(early(x - 3))
        io.println_i64(deferred(x))
        io.println_i64((ratio(x) * 1000.0) as i64)
        let p = swap_if(Pt { x: x, y: 100 }, x % 2 == 1)
        io.println_i64(p.x * 1000 + p.y)
    }
    io.println_i64(early(-9))
    io.println_i64(area(Shape.Dot, 2))
    io.println_i64(area(Shape.Line(3), 2))
    io.println_i64(area(Shape.Line(30), 2))
    io.println_i64(area(Shape.Rect(3, 3), 2))
    io.println_i64(area(Shape.Rect(3, 5), 1))
    io.println_i64(area(Shape.Rect(2, 5), 1))
    io.println_i64(sum_until(6))
    io.println_i64(sum_until(100))
    side(0)
    side(1)
    io.println_i64(LOG)
    return 0
}
"#;
    let mut log = 0i64;
    let mut note = |k: i64| log = log * 10 + k;
    let mut expected = String::new();
    let mut put = |v: i64| expected.push_str(&format!("{v}\n"));
    let early = |x: i64| if x < 0 { if x < -5 { -100 } else { x * 2 + 1 } } else { x + 1 };
    for x in [0i64, 1, 2, 3, 4, 7] {
        put(if x > 2 { 1 + x * 2 } else { note(1); x - 10 });
        put(early(x - 3));
        put(if x > 0 { (x + 1) * 1000 + 100 } else { 0 });
        put(((if x == 0 { 1.0 } else { x as f64 / 4.0 }) * 1000.0) as i64);
        put(if x % 2 == 1 { 100 * 1000 + x } else { x * 1000 + 100 });
    }
    put(early(-9));
    let rect = |w: i64, h: i64, scale: i64| if w == h { (w * scale) * (w * scale) } else { let a = w * h * scale; if a % 2 == 0 { a } else { a + 1 } };
    // Line(3) at scale 2 is 6; Line(30) is 60, capped at 10.
    for v in [0, 6, 10, rect(3, 3, 2), rect(3, 5, 1), rect(2, 5, 1)] {
        put(v);
    }
    let sum_until = |limit: i64| {
        let mut sum = 0;
        for i in 0..10 {
            let v = match i % 3 {
                0 => {
                    if i > limit {
                        break;
                    }
                    i
                }
                1 => {
                    if i == 4 {
                        continue;
                    }
                    i * 10
                }
                _ => 0,
            };
            sum += v;
        }
        sum
    };
    put(sum_until(6));
    put(sum_until(100));
    for k in [3, 6, 4, 5, 7] {
        note(k);
    }
    put(log);

    let (code, stdout) = compile_and_run_snippet("expr_blocks", src);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(stdout, expected);

    // The formatter keeps the blocks, settles at once, and what it prints runs the same.
    let formatted = format_source(src, "main.str").unwrap();
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);
    assert!(formatted.contains("    let g = if x > 2 {\n        let doubled = x * 2\n"), "{formatted}");
    assert!(formatted.contains("        Shape.Line(n) => {\n            let len = n * scale\n"), "{formatted}");
    let (code, stdout) = compile_and_run_snippet("expr_blocks_formatted", &formatted);
    assert_eq!((code, stdout), (0, expected));
}

#[test]
fn test_expression_block_errors_and_warnings() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let no_value = check_snippet_error(
        "block_no_value",
        "fn main() -> i64 {\n    let y = if true {\n        let t = 1\n    } else {\n        2\n    }\n    return y\n}\n",
    );
    assert!(no_value.contains("an 'if' expression branch must end with a value"), "{no_value}");

    let no_else = check_snippet_error(
        "block_no_else",
        "fn main() -> i64 {\n    let y = match 3 {\n        0 => {\n            if true { 1 }\n        }\n        _ => 2\n    }\n    return y\n}\n",
    );
    assert!(no_else.contains("a 'match' arm ends with an 'if' that has no 'else'"), "{no_else}");

    // A block's variables end with it.
    let scoped = check_snippet_error(
        "block_scope",
        "fn main() -> i64 {\n    let y = if true {\n        let t = 1\n        t\n    } else {\n        2\n    }\n    return y + t\n}\n",
    );
    assert!(scoped.contains("undefined symbol 't'"), "{scoped}");

    // A pointer to a local may not leave through a block, nor through a `match` expression.
    for (name, body) in [
        ("block_escape", "    return if c {\n        let k = 1\n        &x\n    } else {\n        &x\n    }\n"),
        ("match_escape", "    return match c {\n        true => &x\n        _ => &x\n    }\n"),
    ] {
        let msg = check_snippet_error(name, &format!("fn leak(c: bool) -> *i64 {{\n    var x = 5\n{body}}}\n\nfn main() -> i64 {{\n    return leak(true).*\n}}\n"));
        assert!(msg.contains("referencing local variable 'x'"), "{name}: {msg}");
    }

    let dir = std::env::temp_dir().join(format!("strata_block_warn_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, "fn main() -> i64 {\n    let y = if true {\n        let spare = 4\n        1\n    } else {\n        2\n    }\n    return y\n}\n").unwrap();
    let (_ir, warnings) = strata::check_file_with_warnings(&path, Some(std_dir())).expect("checks");
    let _ = fs::remove_dir_all(&dir);
    assert!(warnings.iter().any(|w| w.message.contains("unused variable 'spare'")), "{warnings:?}");
}


#[test]
fn test_formatter_keeps_numbers_as_written_and_blank_lines() {
    // Kept in Rust: it checks the formatter on source text.
    // Numbers keep their spelling, array lengths included; a blank line between statements
    // stays (several become one), and so does one after a comment.
    let src = "var MASKS: [0x4]u64 = [0xFF, 0b1010, 0o17, 1_000_000]

fn f(x: i64) -> i64 {
    let big: u64 = 0xFFFF_FFFF_FFFF_FFFF
    let tiny = 1.5e-9


    let top = 0x7fffffffffffffff
    // why the next line is apart

    let y = if x > 0 {
        let t = top - x

        t
    } else { 0 }
    return y + if tiny > 0.0 { 1 } else if big == 0 { 2 } else { 3 }
}
";
    let formatted = format_source(src, "main.str").unwrap();
    let want = "var MASKS: [0x4]u64 = [0xFF, 0b1010, 0o17, 1_000_000]

fn f(x: i64) -> i64 {
    let big: u64 = 0xFFFF_FFFF_FFFF_FFFF
    let tiny = 1.5e-9

    let top = 0x7fffffffffffffff
    // why the next line is apart

    let y = if x > 0 {
        let t = top - x

        t
    } else {
        0
    }
    return y + (if tiny > 0.0 { 1 } else if big == 0 { 2 } else { 3 })
}
";
    assert_eq!(formatted, want);
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);
    assert_eq!(shape_of(src, "a").0, shape_of(&formatted, "b").0);
}


#[test]
fn test_numbers_run_into_nothing_and_stray_values_are_reported() {
    // Kept in Rust: what the compiler says about a program it refuses.
    // A number followed straight away by a letter or digit it cannot use is an error, not a
    // number and then something else (`0b102` was `0b10` then `2`).
    for (name, body, expected) in [
        ("num_binary_digit", "let m = 0b102", "invalid binary digit '2'"),
        ("num_hex_letter", "let m = 0x1fz", "invalid character 'z' in number literal"),
        ("num_decimal_letter", "let m = 12abc", "invalid character 'a' in number literal"),
        ("num_float_letter", "let m = 1.5e3x", "invalid character 'x' in number literal"),
    ] {
        let msg = check_snippet_error(name, &format!("fn main() -> i64 {{\n    {body}\n    return 0\n}}\n"));
        assert!(msg.contains(expected), "{name}: {msg}");
    }

    // Statements may share a line, so a value left on its own is a statement that does
    // nothing: it is reported. A call there is not.
    let dir = std::env::temp_dir().join(format!("strata_no_effect_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(
        &path,
        "var P: [2]i64 = [5, 6]\nfn tick() -> i64 { return 1 }\nfn main() -> i64 {\n    let price = P[0]\n    let discount = P[1]\n    let total = price discount\n    let m = 5 6\n    let k = 3 tick()\n    return total + m + k\n}\n",
    )
    .unwrap();
    let (_ir, warnings) = strata::check_file_with_warnings(&path, Some(std_dir())).expect("checks");
    let _ = fs::remove_dir_all(&dir);
    let lines: Vec<usize> =
        warnings.iter().filter(|w| w.message.contains("has no effect")).map(|w| w.span.line).collect();
    assert_eq!(lines, [6, 7], "{warnings:?}");
}


#[test]
fn test_debug_checks_cover_slices() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    // A `--debug` build stops a slice that starts after it ends or ends past what it slices;
    // an empty slice, of a null pointer too, is fine.
    let dir = std::env::temp_dir().join(format!("strata_slice_checks_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for (name, range, expected) in [
        ("reversed", "lo..1", Some("slice starts after it ends")),
        ("past_end", "0..lo + 6", Some("slice ends past the array")),
        ("negative", "lo - 4..2", Some("slice starts after it ends")),
        ("empty", "lo..lo", None),
        ("whole", "0..4", None),
    ] {
        let src = format!(
            "use std.io\nuse std.vec\nuse std.mem\nvar N: [1]i64 = [3]\nfn main() -> i64 {{\n    var a: [4]i64 = [1, 2, 3, 4]\n    let lo = N[0]\n    let s = a[{range}]\n    var none = vec.Vec.new[i64](&mem.heap)\n    let e = none.slice()\n    io.println_i64(s.len + e.len)\n    return 0\n}}\n"
        );
        let file = dir.join(format!("{name}.str"));
        fs::write(&file, &src).unwrap();
        let exe = dir.join(format!("{name}.exe"));
        let build = Command::new(env!("CARGO_BIN_EXE_strata"))
            .args(["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap(), "--debug"])
            .output()
            .unwrap();
        assert!(build.status.success(), "{name}: {}", String::from_utf8_lossy(&build.stderr));
        let run = Command::new(&exe).output().unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        match expected {
            Some(msg) => {
                assert_ne!(run.status.code(), Some(0), "{name} should stop");
                assert!(stderr.contains(msg), "{name}: {stderr}");
            }
            None => assert_eq!(run.status.code(), Some(0), "{name}: {stderr}"),
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_constant_index_and_zero_divisor_are_errors() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    for (name, body, expected) in [
        ("const_index_past", "var a: [3]i64 = [1, 2, 3]\n    return a[3]", "index 3 is out of bounds for an array of 3 elements"),
        ("const_index_negative", "var a: [3]i64 = [1, 2, 3]\n    return a[-1]", "index -1 is out of bounds for an array of 3 elements"),
        ("divide_by_zero", "return N[0] / 0", "division by zero: the divisor is always 0"),
        ("remainder_by_zero", "return N[0] % 0", "remainder by zero: the divisor is always 0"),
    ] {
        let msg = check_snippet_error(name, &format!("var N: [1]i64 = [3]\nfn main() -> i64 {{\n    {body}\n}}\n"));
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    let (code, _) = compile_and_run_snippet(
        "const_index_in_bounds",
        "var N: [1]i64 = [6]\nfn main() -> i64 {\n    var a: [3]i64 = [1, 2, 3]\n    return a[2] + N[0] / 2\n}\n",
    );
    assert_eq!(code, 6);
}

#[test]
fn test_integer_match_covering_every_value_needs_no_wildcard() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let src = r#"use std.io

var N: [4]i64 = [5, 200, 128, -3]

fn half(b: u8) -> i64 {
    match b {
        0..=127 => return 1
        128..=255 => return 2
    }
}

fn sign(x: i8) -> i64 {
    return match x {
        -128..=-1 => -1
        0 => 0
        1..=127 => 1
    }
}

fn top_bit(x: u64) -> i64 {
    return match x {
        0..=0x7FFFFFFFFFFFFFFF => 0
        0x8000000000000000..=0xFFFFFFFFFFFFFFFF => 1
    }
}

fn main() -> i64 {
    loop i in 0..4 {
        io.println_i64(half(N[i] as u8) * 100 + sign(N[i] as i8) * 10 + top_bit(N[i] as u64))
    }
    return 0
}
"#;
    let (code, stdout) = compile_and_run_snippet("int_match_cover", src);
    assert_eq!(code, 0, "{stdout}");
    // 5, 200 (as i8: -56), 128 (as i8: -128), -3 (as u8: 253, as u64: top bit set)
    assert_eq!(stdout, "110\n190\n190\n191\n");
    let gap = check_snippet_error(
        "int_match_gap",
        "fn main() -> i64 {\n    let b: u8 = 3\n    return match b {\n        0..=127 => 1\n        129..=255 => 2\n    }\n}\n",
    );
    assert!(gap.contains("requires a wildcard '_' arm"), "{gap}");
}


/// Build `src` with or without `--debug`, run it, and return its exit code, output and errors.
fn build_and_run(name: &str, src: &str, debug: bool) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("strata_{name}_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(&file, src).unwrap();
    let exe = dir.join("main.exe");
    let mut args = vec!["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()];
    if debug {
        args.push("--debug");
    }
    let build = Command::new(env!("CARGO_BIN_EXE_strata")).args(&args).output().unwrap();
    assert!(build.status.success(), "{name}: {}", String::from_utf8_lossy(&build.stderr));
    let run = Command::new(&exe).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    (
        run.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&run.stderr).replace("\r\n", "\n"),
    )
}

/// Build `src`, run it in a console of its own that has no window, and give what it wrote in `shown.txt`.
fn run_on_a_console(name: &str, src: &str) -> String {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dir = std::env::temp_dir().join(format!("strata_{name}_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (file, exe) = (dir.join("main.str"), dir.join("main.exe"));
    fs::write(&file, src).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_strata")).args(["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()]).output().unwrap();
    assert!(build.status.success(), "{name}: {}", String::from_utf8_lossy(&build.stderr));
    let run = Command::new(&exe).current_dir(&dir).creation_flags(CREATE_NO_WINDOW).output().unwrap();
    let shown = fs::read_to_string(dir.join("shown.txt"));
    let _ = fs::remove_dir_all(&dir);
    shown.unwrap_or_else(|e| panic!("{name}: {e}: {:?} {}", run.status, String::from_utf8_lossy(&run.stderr)))
}

/// What the programs below share: the console itself as their standard streams, and what it shows.
const CONSOLE: &str = r#"use std.env
use std.fmt
use std.fs
use std.io
use std.mem

extern "kernel32.dll" fn CreateFileW(name: ?^u16, access: u32, share: u32, security: ?*u8, disposition: u32, flags: u32, template: ?*u8) -> ?*u8
extern "kernel32.dll" fn SetStdHandle(which: i32, h: ?*u8) -> i32
extern "kernel32.dll" fn GetConsoleOutputCP() -> u32
extern "kernel32.dll" fn SetConsoleOutputCP(page: u32) -> i32
extern "kernel32.dll" fn Sleep(ms: u32)
extern "kernel32.dll" fn WinExec(line: ^u8, show: u32) -> u32
extern "kernel32.dll" fn ReadConsoleOutputCharacterW(h: ?*u8, out: ^u16, n: u32, at: u32, got: *u32) -> i32
extern "kernel32.dll" fn WriteConsoleInputW(h: ?*u8, records: ^Key, n: u32, wrote: *u32) -> i32

type Key = { kind: u16, down: i32, times: u16, key: u16, scan: u16, unit: u16, state: u32 }

fn opened(name: str) -> ?*u8 {
    return CreateFileW(mem.wide_temp(name), 0xC0000000, 3, null, 3, 0, null)
}

// The first `n` places of the console as it is, what is not ASCII by its number.
fn show(out: *fmt.StringBuilder, h: ?*u8, n: i64) {
    var cells: [2000]u16 = [0; 2000]
    var got: u32 = 0
    ReadConsoleOutputCharacterW(h, ^cells[0], n as u32, 0, &got)
    loop c in cells[0..n] {
        if c >= 32 && c < 127 { out.push_byte(c as u8) } else { fmt.write(out, "<{:x}>", c) }
    }
}
"#;

#[test]
fn test_a_console_shows_and_gives_text_and_not_its_code_page() {
    // Kept in Rust: it takes a console (BUG 391). 437 is what most consoles read bytes in.
    let src = format!(
        r#"{CONSOLE}
up fn main() -> i64 {{
    let h = opened("CONOUT$")
    SetStdHandle(-11, h)
    SetConsoleOutputCP(437)
    let keys = opened("CONIN$")
    SetStdHandle(-10, keys)
    io.print("\xC3\xA9\xE2\x82\xAC!")
    // Cut inside a character, and bytes that are none.
    io.print("\xE2")
    io.print("\x82\xAC")
    io.print("\xFFz\xE2\x82")
    io.print("a")
    fmt.print(" {{}}", "\xC3\xA9")
    var out = fmt.StringBuilder.new(&mem.heap)
    show(&out, h, 10)
    fmt.write(&out, " {{}}", GetConsoleOutputCP())
    let typed: [11]u16 = [0xE9, 0x20AC, 0xD83D, 0xDE00, 'z', 13, 'q', 0xE9, 13, 0x1A, 13]
    var records: [11]Key = [Key {{ kind: 1, down: 1, times: 1, key: 0, scan: 0, unit: 0, state: 0 }}; 11]
    loop i in 0..11 {{ records[i].unit = typed[i] }}
    var wrote: u32 = 0
    WriteConsoleInputW(keys, ^records[0], 11, &wrote)
    let line = io.read_line(&mem.heap)
    if line != null {{ loop c in line {{ fmt.write(&out, " {{:x}}", c) }} }}
    // A byte at a time, though a character is two of them; then Ctrl+Z.
    var one: [1]u8 = [0]
    loop _ in 0..5 {{
        let n = io.read(one[..])
        fmt.write(&out, " {{}}:{{:x}}", n, one[0])
    }}
    fmt.write(&out, " {{}}", io.read(one[..]))
    return fs.write_file("shown.txt", out.as_str()) catch {{ 1 }}
}}
"#
    );
    let shown = run_on_a_console("console_text", &src);
    assert_eq!(shown, "<e9><20ac>!<20ac><fffd>z<fffd>a <e9> 437 c3 a9 e2 82 ac f0 9f 98 80 7a 1:71 1:c3 1:a9 1:d 1:a 0");
}

#[test]
fn test_what_stops_a_program_is_text_on_a_console_too() {
    // The program runs itself, on the console it has, to stop in each way; what it leaves is read
    // after it, and the console's code page is what it was.
    let src = format!(
        r#"{CONSOLE}
fn one(n: i64) {{ assert(n == 1, "\xC3\xA9") }}

up fn main() -> i64 {{
    let h = opened("CONOUT$")
    SetStdHandle(-11, h)
    SetStdHandle(-12, h)
    let args = env.args(&mem.heap)
    if args.len > 1 {{
        if args.ptr[1][0] == 'p' {{ panic("\xE2\x82\xAC") }}
        one(args.len)
    }}
    SetConsoleOutputCP(437)
    WinExec("main.exe p".ptr, 0)
    Sleep(1000)
    WinExec("main.exe a".ptr, 0)
    Sleep(1000)
    var out = fmt.StringBuilder.new(&mem.heap)
    show(&out, h, 2000)
    fmt.write(&out, " {{}}", GetConsoleOutputCP())
    return fs.write_file("shown.txt", out.as_str()) catch {{ 1 }}
}}
"#
    );
    let shown = run_on_a_console("console_stop", &src);
    assert!(shown.contains("panic at main.str") && shown.contains(": <20ac> "), "{shown}");
    assert!(shown.contains("assert(n == 1) failed") && shown.contains("  <e9> ") && shown.ends_with(" 437"), "{shown}");
}

#[test]
fn test_a_generic_distinct_type_is_named_once() {
    let message = check_snippet_error("seq_name", "type Seq[T] = distinct []T\nup fn main() -> i64 {\n    var x: [1]i64 = [1]\n    let a = x[..] as Seq[i64]\n    return if a == a { 1 } else { 0 }\n}\n");
    assert!(message.contains("values of type Seq[i64]") && !message.contains("[i64][i64]"), "{message}");
}

#[test]
fn test_shift_amounts_are_checked_and_of_any_integer_type() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // The amount counts positions, so any integer type will do, and a literal being shifted
    // takes the type its surroundings ask for.
    let src = r#"use std.io

var A: [3]i64 = [3, 40, -2]

fn main() -> i64 {
    let k8 = A[0] as u8
    let k64 = A[1]
    let hi: u64 = 0x10
    io.println_i64(((A[0] as u64) << k8) as i64)
    io.println_i64(((A[2] as i32) >> (k64 - 20)) as i64)
    io.println_i64(((200 as u8) >> (A[0] as u64)) as i64)
    io.println_i64((hi | (1 << k64)) as i64)
    var w: u16 = 0x8001
    w <<= k8
    w >>= (A[0] as i64)
    io.println_i64(w as i64)
    let m: u64 = (1 << k64) - 1
    io.println_i64(m as i64)
    // An amount of its own type, made by an expression that is not a literal.
    io.println_i64(((A[0] as u64) << (match k8 { 3 => 2 as i16, _ => 1 as i16 })) as i64)
    // The amount never decides the shifted value's type: with nothing asking, a literal is i64.
    let wide = 1 << (k8 + 6)
    io.println_i64(wide)
    return 0
}
"#;
    let want = format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n",
        3u64 << 3,
        (-2i32 >> 20) as i64,
        200u8 >> 3,
        0x10u64 | (1 << 40),
        ((0x8001u16 << 3) >> 3) as i64,
        (1u64 << 40) - 1
    ) + "12\n512\n";
    for debug in [false, true] {
        let (code, out, err) = build_and_run("shift_any_amount", src, debug);
        assert_eq!((code, out.as_str()), (0, want.as_str()), "debug {debug}: {err}");
    }

    // An amount the compiler can see is out of range is refused, in a compound assignment too.
    for (name, body, expected) in [
        ("shift_const_wide", "let x: u32 = 7\n    return (x << 32) as i64", "shift amount 32 is out of range for `u32`, which takes 0 to 31"),
        ("shift_const_negative", "let x: i64 = 7\n    return x >> -1", "shift amount -1 is out of range for `i64`, which takes 0 to 63"),
        ("shift_const_compound", "var y: u16 = 9\n    y <<= 16\n    return y as i64", "shift amount 16 is out of range for `u16`, which takes 0 to 15"),
    ] {
        let msg = check_snippet_error(name, &format!("fn main() -> i64 {{\n    {body}\n}}\n"));
        assert!(msg.contains(expected), "{name}: {msg}");
    }

    // One the compiler cannot see stops a --debug build, with where it happened.
    for (op, amount, ty) in [("<<", "70", "u8"), (">>", "-1", "i32"), ("<<=", "64", "u64"), (">>=", "8", "u8")] {
        let line = if op.ends_with('=') {
            format!("var y = A[1] as {ty}\n    y {op} n\n    return y as i64")
        } else {
            format!("return ((A[1] as {ty}) {op} n) as i64")
        };
        let src = format!("var A: [2]i64 = [{amount}, 5]\nfn main() -> i64 {{\n    let n = A[0] as {ty}\n    {line}\n}}\n");
        let (code, _, err) = build_and_run("shift_debug_stop", &src, true);
        assert_ne!(code, 0, "{op} {amount} on {ty}");
        let at = if op.ends_with('=') { 5 } else { 4 };
        assert!(err.contains(&format!("shift amount out of range in main (main.str:{at}: `{op}` on {ty}")), "{op}: {err}");
    }
}

#[test]
fn test_std_bits_shifts_and_rotations() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // Every type, amounts at and past the edges, against Rust.
    let types: [(&str, u32, bool); 8] = [
        ("u8", 8, false), ("u16", 16, false), ("u32", 32, false), ("u64", 64, false),
        ("i8", 8, true), ("i16", 16, true), ("i32", 32, true), ("i64", 64, true),
    ];
    let wrap = |v: i128, bits: u32, signed: bool| -> i64 {
        let m = v & ((1i128 << bits) - 1);
        (if signed && m >= 1i128 << (bits - 1) { m - (1i128 << bits) } else { m }) as i64
    };
    let mut body = String::new();
    let mut want = String::new();
    for &(t, bits, signed) in &types {
        for v in [0i128, 1, 0x5A, -1, -77, 0x7F3C, 0x0123_4567_89AB_CDEF] {
            let x = wrap(v, bits, signed);
            let bits_of = (x as i128) & ((1i128 << bits) - 1);
            for n in [0i64, 1, bits as i64 / 2, bits as i64 - 1, bits as i64, bits as i64 + 1, 200] {
                body.push_str(&format!("    io.println_i64(bits.shl(({x}) as {t}, {n}) as i64)\n"));
                body.push_str(&format!("    io.println_i64(bits.shr(({x}) as {t}, {n} as u8) as i64)\n"));
                let shl = if (n as u32) < bits { wrap((x as i128) << n, bits, signed) } else { 0 };
                let shr = if (n as u32) < bits { x >> n } else if x < 0 { -1 } else { 0 };
                let shr = if signed { shr } else { ((bits_of as u128) >> (n.min(127) as u32)) as i64 * ((n as u32) < bits) as i64 };
                want.push_str(&format!("{shl}\n{shr}\n"));
                for r in [n, -n] {
                    body.push_str(&format!("    io.println_i64(bits.rotl(({x}) as {t}, {r}) as i64)\n"));
                    body.push_str(&format!("    io.println_i64(bits.rotr(({x}) as {t}, {r} as i16) as i64)\n"));
                    let k = r.rem_euclid(bits as i64) as u32;
                    let rot = |left: bool| {
                        let m = (1i128 << bits) - 1;
                        let (a, b) = if left { (k, (bits - k) % bits) } else { ((bits - k) % bits, k) };
                        wrap(((bits_of << a) | (bits_of >> b)) & m, bits, signed)
                    };
                    want.push_str(&format!("{}\n{}\n", rot(true), rot(false)));
                }
            }
        }
    }
    let src = format!("use std.io\nuse std.bits\n\nfn main() -> i64 {{\n{body}    return 0\n}}\n");
    for debug in [false, true] {
        let (code, out, err) = build_and_run("std_bits", &src, debug);
        assert_eq!(code, 0, "{err}");
        let (got, exp): (Vec<&str>, Vec<&str>) = (out.lines().collect(), want.lines().collect());
        let bad = got.iter().zip(&exp).position(|(g, e)| g != e);
        assert!(bad.is_none() && got.len() == exp.len(), "debug {debug}: first difference at case {bad:?}");
    }

    // The bodies in std/bits.str say what each one means; the compiler is held to them.
    let lib = fs::read_to_string(repo_root().join("std").join("bits.str")).unwrap();
    let reference = lib.replace("up fn shl[", "fn ref_shl[").replace("up fn shr[", "fn ref_shr[")
        .replace("up fn rotl[", "fn ref_rotl[").replace("up fn rotr[", "fn ref_rotr[");
    let mut calls = String::new();
    for &(t, bits, _) in &types {
        for x in ["0", "1", "-77", "0x5A"] {
            for n in [0, 1, 7, bits as i64 - 1, bits as i64, 100] {
                for f in ["shl", "shr", "rotl", "rotr"] {
                    calls.push_str(&format!(
                        "    if bits.{f}(({x}) as {t}, {n}) != ref_{f}(({x}) as {t}, {n}) {{ io.println(\"{f} {t} {x} {n}\") }}\n"
                    ));
                }
                calls.push_str(&format!(
                    "    if bits.rotl(({x}) as {t}, -{n}) != ref_rotl(({x}) as {t}, -{n}) {{ io.println(\"rotl {t} {x} -{n}\") }}\n"
                ));
            }
        }
    }
    let src = format!("use std.io\nuse std.bits\n{reference}\nfn main() -> i64 {{\n{calls}    io.println(\"same\")\n    return 0\n}}\n");
    let (code, out, err) = build_and_run("std_bits_reference", &src, false);
    assert_eq!((code, out.as_str()), (0, "same\n"), "{err}");

    // A 64- or 32-bit rotation is one instruction.
    let dir = std::env::temp_dir().join(format!("strata_bits_code_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(
        &file,
        "use std.bits\nvar A: [2]i64 = [5, 9]\nfn main() -> i64 {\n    let a = bits.rotl(A[0] as u64, 13)\n    let b = bits.rotr(A[1] as u32, A[0])\n    return (a as i64) + (b as i64)\n}\n",
    )
    .unwrap();
    let out = compile_file(&file, Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    assert!(text.lines().any(|l| l.contains("rol r") && l.trim_end().ends_with(", 13")), "{text}");
    assert!(text.lines().any(|l| l.contains("ror ") && l.trim_end().ends_with("d, cl")), "{text}");

    // Mistakes in a call.
    for (name, body, expected) in [
        ("bits_float", "return bits.rotl(1.5, 2) as i64", "`bits.rotl` works on integers, found f64"),
        ("bits_negative", "return bits.shl(A[0], -3)", "shift amount -3 is negative; `bits.shl` takes an amount from 0 up"),
        ("bits_arity", "return bits.shr(A[0])", "`bits.shr` takes a value and an amount"),
    ] {
        let msg = check_snippet_error(name, &format!("use std.bits\nvar A: [1]i64 = [5]\nfn main() -> i64 {{\n    {body}\n}}\n"));
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    let (code, _, err) = build_and_run(
        "bits_negative_debug",
        "use std.bits\nvar A: [1]i64 = [-1]\nfn main() -> i64 {\n    return bits.shl(5 as u64, A[0]) as i64\n}\n",
        true,
    );
    assert_ne!(code, 0);
    assert!(err.contains("negative shift amount in main (`bits.shl`"), "{err}");
}


#[test]
fn test_division_by_a_constant_multiplies_by_its_reciprocal() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    // Every integer type, divisors that take each path (powers of two, negative ones, those
    // whose reciprocal needs a 65th bit, the largest), dividends at the edges, against Rust.
    macro_rules! case {
        ($t:ty, $name:expr, $divisors:expr) => {{
            let mut values: Vec<$t> = vec![0, 1, 2, 3, 7, 100, <$t>::MAX, <$t>::MAX - 1, <$t>::MIN, <$t>::MIN.wrapping_add(1)];
            if <$t>::MIN != 0 {
                values.extend([(0 as $t).wrapping_sub(1), (0 as $t).wrapping_sub(7), (0 as $t).wrapping_sub(100)]);
            }
            let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
            for _ in 0..12 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                values.push(seed as $t);
            }
            let divisors: Vec<$t> = $divisors;
            let list: Vec<String> = values.iter().map(|v| format!("{v}")).collect();
            let mut body = format!("    var A: [{}]{} = [{}]\n", values.len(), $name, list.join(", "));
            body.push_str(&format!("    loop i in 0..{} {{\n        let x = A[i]\n", values.len()));
            let mut want = String::new();
            for d in &divisors {
                // A bare literal takes `x`'s type; a negative one is cast.
                let lit = if format!("{d}").starts_with('-') { format!("({d} as {})", $name) } else { format!("{d}") };
                body.push_str(&format!("        io.println_i64((x / {lit}) as i64)\n        io.println_i64((x % {lit}) as i64)\n"));
            }
            body.push_str("    }\n");
            for v in &values {
                for d in &divisors {
                    want.push_str(&format!("{}\n{}\n", v.wrapping_div(*d) as i64, v.wrapping_rem(*d) as i64));
                }
            }
            (body, want)
        }};
    }
    let cases = [
        case!(u8, "u8", vec![2, 3, 5, 7, 10, 128, 255]),
        case!(i8, "i8", vec![2, 3, -3, 7, -8, 127, -128]),
        case!(u16, "u16", vec![3, 7, 1000, 4096, 65535]),
        case!(i16, "i16", vec![3, -5, 7, 1000, -32768]),
        case!(u32, "u32", vec![3, 5, 7, 10, 641, 1 << 31, u32::MAX]),
        case!(i32, "i32", vec![3, -3, 7, -7, 10, 1 << 16, -(1 << 20), i32::MAX, i32::MIN]),
        case!(u64, "u64", vec![3, 5, 7, 10, 1_000_000_007, 1 << 40, 1 << 63, (1 << 63) + 1, u64::MAX, u64::MAX - 1]),
        case!(i64, "i64", vec![2, 3, -3, 5, 7, -7, 10, -10, 1 << 40, -(1 << 40), 1 << 62, i64::MAX, -i64::MAX, i64::MIN]),
    ];
    let mut body = String::new();
    let mut want = String::new();
    for (b, w) in &cases {
        body.push_str(b);
        want.push_str(w);
    }
    let src = format!("use std.io\n\nfn main() -> i64 {{\n{body}    return 0\n}}\n");
    for debug in [false, true] {
        let (code, out, err) = build_and_run("div_by_constant", &src, debug);
        assert_eq!(code, 0, "{err}");
        let (got, exp): (Vec<&str>, Vec<&str>) = (out.lines().collect(), want.lines().collect());
        let bad = got.iter().zip(&exp).position(|(g, e)| g != e);
        assert!(bad.is_none() && got.len() == exp.len(), "debug {debug}: first difference at line {bad:?} ({} lines)", got.len());
    }

    // The machine code multiplies instead of dividing.
    let dir = std::env::temp_dir().join(format!("strata_div_code_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(
        &file,
        "var A: [2]i64 = [17, 4]\nfn main() -> i64 {\n    let a = A[0] % 5\n    let b = (A[1] as u64) / 10\n    return a + (b as i64)\n}\n",
    )
    .unwrap();
    let out = compile_file(&file, Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    let main = &text[text.find("<main>").unwrap()..];
    assert!(!main.contains("div "), "{main}");
    assert!(main.contains("imul r11") && main.contains("mul r11"), "{main}");
}


/// Build `src` and return the build's error output; the build must fail.
fn build_error(name: &str, src: &str) -> String {
    let dir = std::env::temp_dir().join(format!("strata_builderr_{name}_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(&file, src).unwrap();
    let exe = dir.join("main.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_strata"))
        .args(["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(!out.status.success(), "{name}: the build should have failed");
    String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout)
}

#[test]
fn test_types_cannot_hold_themselves_by_value() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // Held by value, a type would contain itself without end; it used to get a 1-byte
    // stand-in for itself and a size that left writes running past the end.
    for (name, decl, expected) in [
        ("self_field", "type A = { x: i64, next: A }", "field 'next' holds `A` by value inside `A` itself"),
        ("self_array", "type A = { x: i64, b: [2]A }", "field 'b' holds `A` by value"),
        ("self_tuple", "type A = { x: i64, t: (i64, A) }", "field 't' holds `A` by value"),
        ("self_result", "type E = | Bad\ntype A = { x: i64, r: A ! E }", "field 'r' holds `A` by value"),
        ("self_union", "type L = | Nil | Cons(i64, L)", "variant 'Cons' holds `L` by value"),
        ("self_wrapped", "type Box2[T] = { v: T }\ntype N = { x: i64, b: Box2[N] }", "holds `N` by value"),
        ("self_generic", "type N[T] = { v: T, next: N[T] }", "holds `N[i64]` by value"),
        ("self_alias", "type A[T] = *A[T]", "type 'A' is defined in terms of itself"),
    ] {
        let uses = if name == "self_generic" || name == "self_alias" { "sizeof(A[i64])".replace('A', if name == "self_generic" { "N" } else { "A" }) } else { "0".to_string() };
        let msg = check_snippet_error(name, &format!("{decl}\nfn main() -> i64 {{\n    return {uses} as i64\n}}\n"));
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    // Through a pointer it is fine, generic or not (a generic one used to overflow the
    // compiler's stack).
    let src = "type N[T] = { v: T, next: ?*N[T] }\ntype List[T] = { items: *T, len: i64 }\ntype M = { x: i64, kids: List[M], next: *M }\ntype T2[K] = | Leaf(K) | Node(*T2[K], *T2[K])\nfn main() -> i64 {\n    var a = N[i64] { v: 3, next: null }\n    var b = N[i64] { v: 4, next: &a }\n    let next = b.next\n    if next == null { return 0 }\n    return next.v + sizeof(N[i64]) as i64 + sizeof(M) as i64 + sizeof(T2[i64]) as i64\n}\n";
    let (code, _, err) = build_and_run("self_pointer", src, false);
    assert_eq!(code, 3 + 16 + 32 + 24, "{err}");
}

#[test]
fn test_values_larger_than_two_gib_are_refused() {
    // Kept in Rust: what the compiler says about a program it refuses.
    // The byte size of an array used to wrap: `[2^61 + 1]u64` took 8 bytes.
    for (name, body, expected) in [
        ("huge_array", "return sizeof([0x2000000000000001]u64) as i64", "would take more than 2^64 bytes"),
        ("big_array", "return sizeof([3000000000]u8) as i64", "`[3000000000]u8` would take 3000000000 bytes"),
        ("big_tuple", "let x: ([2000000000]u8, [2000000000]u8) ! i64 = err(1)\n    return 0", "would take 4000000000 bytes"),
        ("big_repeat", "var a = [0 as u8; 3000000000]\n    return 0", "would take 3000000000 bytes"),
    ] {
        let msg = check_snippet_error(name, &format!("fn main() -> i64 {{\n    {body}\n}}\n"));
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    let msg = check_snippet_error("big_record", "type T = { a: [1500000000]u8, b: [1500000000]u8 }\nfn main() -> i64 { return 0 }\n");
    assert!(msg.contains("`T` would take 3000000000 bytes"), "{msg}");
    // Values that fit one by one, but not together: 32-bit frame offsets and RIP-relative
    // addresses would wrap.
    let msg = build_error("big_frame", "var AT: i64 = 1\nfn main() -> i64 {\n    var a: [600000000]u8 = [0; 600000000]\n    var b: [600000000]u8 = [0; 600000000]\n    a[AT] = 1\n    b[AT] = 2\n    return a[AT] as i64 + b[AT] as i64\n}\n");
    assert!(msg.contains("`main` keeps 1200000000 bytes on the stack"), "{msg}");
    let msg = build_error("big_globals", "var A: [700000000]u8 = [0; 700000000]\nvar B: [700000000]u8 = [0; 700000000]\nfn main() -> i64 { return A[0] as i64 + B[0] as i64 }\n");
    assert!(msg.contains("the program's globals take 1400000000 bytes"), "{msg}");
}

#[test]
fn test_compound_assignment_follows_the_operator_rules() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // `x op= y` used to skip the operator's own type rules: records, bools, strings and
    // pointers were "added", and `%=` on a float crashed the compiler.
    for (name, decl, stmt, expected) in [
        ("ca_record", "var a = P { x: 1, y: 2 }\n    let b = P { x: 3, y: 4 }", "a += b", "operator '+=' requires integer or float operands, found P"),
        ("ca_bool", "var a = true", "a += true", "operator '+=' requires integer or float operands, found bool"),
        ("ca_str", "var a: str = \"ab\"", "a += \"cd\"", "operator '+=' requires integer or float operands, found str"),
        ("ca_ptr", "var a = &G[0]\n    let b = &G[1]", "a *= b", "operator '*=' requires integer or float operands, found *i64"),
        ("ca_float", "var a: f64 = 7.5", "a %= 2.0", "operator '%=' requires integer operands, found f64"),
        ("ca_float_bits", "var a: f64 = 6.0", "a &= 3.0", "operator '&=' requires integer operands, found f64"),
        ("ca_zero", "var a = G[0]", "a /= 0", "division by zero: the divisor is always 0"),
        ("ca_zero_rem", "var a = G[0]", "a %= 0", "remainder by zero: the divisor is always 0"),
    ] {
        let src = format!("type P = {{ x: i64, y: i64 }}\nvar G: [2]i64 = [1, 2]\nfn main() -> i64 {{\n    {decl}\n    {stmt}\n    return 0\n}}\n");
        let msg = check_snippet_error(name, &src);
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    let (code, out, err) = build_and_run(
        "ca_fine",
        "use std.io\nvar G: [1]i64 = [7]\nfn main() -> i64 {\n    var a = G[0]\n    a += 5\n    a %= 7\n    a <<= 2\n    var f: f64 = 1.5\n    f *= 4.0\n    io.println_i64(a)\n    io.println_i64(f as i64)\n    return 0\n}\n",
        true,
    );
    assert_eq!((code, out.as_str()), (0, "20\n6\n"), "{err}");
}

#[test]
fn test_constants_the_compiler_works_out_must_fit_their_type() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // `sizeof` and its kin, and a character, used to be cut to fit: 300 became 44 in a `u8`.
    for (name, body, expected) in [
        ("cf_sizeof", "let n: u8 = sizeof([300]u8)", "300 does not fit in `u8`"),
        ("cf_offsetof", "let n: i8 = offsetof(Big, b)", "304 does not fit in `i8`"),
        ("cf_char", "let c: i8 = '\\xff'", "character value 255 does not fit in `i8`"),
    ] {
        let src = format!("type Big = {{ a: [300]u8, b: i64 }}\nfn main() -> i64 {{\n    {body}\n    return 0\n}}\n");
        let msg = check_snippet_error(name, &src);
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    let (code, _, err) = build_and_run(
        "cf_fine",
        "type Big = { a: [300]u8, b: i64 }\nfn main() -> i64 {\n    let n: u16 = sizeof([300]u8)\n    let c: u8 = '\\xff'\n    let o: u16 = offsetof(Big, b)\n    return (n as i64) + (c as i64) + (o as i64) - 800\n}\n",
        false,
    );
    assert_eq!(code, 300 + 255 + 304 - 800, "{err}");
}

#[test]
fn test_review_fixes_in_checking() {
    // Kept in Rust: what the compiler says about a program it refuses.
    // A slice bound that is not an integer made nonsense, or crashed the compiler.
    let msg = check_snippet_error("slice_float", "var A: [4]i64 = [1, 2, 3, 4]\nfn main() -> i64 {\n    let f: f64 = 1.5\n    let s = A[f..3]\n    return s.len\n}\n");
    assert!(msg.contains("a slice bound must be an integer, found f64"), "{msg}");
    let msg = check_snippet_error("slice_str", "var A: [4]i64 = [1, 2, 3, 4]\nfn main() -> i64 {\n    let s = A[0..\"ab\"]\n    return s.len\n}\n");
    assert!(msg.contains("a slice bound must be an integer, found str"), "{msg}");
    // The last line of a `catch` handler with no value to give is a statement like any other:
    // an error union left there is still refused.
    let msg = check_snippet_error(
        "catch_must_use",
        "type E = | Bad\nfn may_fail(x: i64) -> void ! E {\n    if x > 0 { return err(E.Bad) }\n    return ok()\n}\nfn main() -> i64 {\n    may_fail(1) catch { may_fail(2) }\n    return 0\n}\n",
    );
    assert!(msg.contains("unused error union result of type 'void ! E'"), "{msg}");
    // A method call on a variadic foreign function with no parameter for its receiver
    // crashed the compiler.
    let msg = check_snippet_error("variadic_ufcs", "extern \"msvcrt.dll\" fn vf(...) -> i32\nfn main() -> i64 {\n    let x: i64 = 5\n    let r = x.vf()\n    return 0\n}\n");
    assert!(msg.contains("'vf' has no parameter before its variable arguments"), "{msg}");
    // Array lengths worked out at compile time are exact: they used to wrap.
    for (name, len, expected) in [
        ("len_shift", "1 << 70", "shift amount 70 is out of range for `i64`"),
        ("len_mul", "0x4000000000000000 * 4", "is 18446744073709551616, which does not fit in `i64`"),
    ] {
        let msg = check_snippet_error(name, &format!("fn main() -> i64 {{\n    return sizeof([{len}]u8) as i64\n}}\n"));
        assert!(msg.contains(expected), "{name}: {msg}");
    }
}

#[test]
fn test_nested_generic_calls_are_checked_once() {
    // Kept in Rust: it times the compiler from outside.
    // Each level used to check its arguments twice: 20 levels took two seconds.
    let mut e = "5".to_string();
    for _ in 0..200 {
        e = format!("id({e})");
    }
    let src = format!("fn id[T](x: T) -> T {{ return x }}\nfn main() -> i64 {{\n    return {e}\n}}\n");
    let start = std::time::Instant::now();
    let (code, _, err) = build_and_run("nested_generic", &src, false);
    assert_eq!(code, 5, "{err}");
    assert!(start.elapsed() < std::time::Duration::from_secs(20), "took {:?}", start.elapsed());
}

#[test]
fn test_zeroed_globals_take_no_room_in_the_file() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    // A 50 MB buffer that starts as zeros used to make a 50 MB program.
    let dir = std::env::temp_dir().join(format!("strata_bss_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.str");
    fs::write(
        &file,
        "use std.io\nvar BUF: [50000000]u8 = [0; 50000000]\nvar A: [3]i64 = [7, 8, 9]\nvar S: str = \"hello\"\nvar Z: [4]i64 = [0; 4]\nvar IDX: [1]i64 = [49999999]\nfn main() -> i64 {\n    BUF[IDX[0]] = 5\n    io.println_i64(A[0] + A[1] + A[2] + (BUF[IDX[0]] as i64) + Z[3])\n    io.println(S)\n    return 0\n}\n",
    )
    .unwrap();
    let exe = dir.join("main.exe");
    let build = Command::new(env!("CARGO_BIN_EXE_strata"))
        .args(["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    let size = fs::metadata(&exe).unwrap().len();
    let run = Command::new(&exe).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(size < 64 * 1024, "{size} bytes");
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), "29\nhello\n");
}

/// The stack size a linked program asks Windows for: SizeOfStackReserve in its header.
fn stack_reserve_of(exe: &Path) -> u64 {
    let bytes = fs::read(exe).unwrap();
    let pe = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
    let opt = pe + 24;
    u64::from_le_bytes(bytes[opt + 72..opt + 80].try_into().unwrap())
}

#[test]
fn test_loops_go_through_slices_not_arrays() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // `loop x in arr` copied the whole array onto the stack first: an 800 KB array cost an
    // 800 KB copy on every call, and 1.2 MB ran off the end of the stack. Arrays are looped
    // over through a slice, which the loop reads in place.
    for (name, src, expected) in [
        (
            "arr_global",
            "var T: [3]i64 = [1, 2, 3]\nfn main() -> i64 {\n    var s: i64 = 0\n    loop x in T { s += x }\n    return s\n}\n",
            "cannot loop over an array ([3]i64); loop over a slice of it, `T[0..T.len]`, or count with `loop i in 0..T.len`",
        ),
        (
            "arr_indexed",
            "fn main() -> i64 {\n    let a: [2]i64 = [4, 5]\n    var s: i64 = 0\n    loop i, x in a { s += i * x }\n    return s\n}\n",
            "loop over a slice of it, `a[0..a.len]`",
        ),
        (
            "arr_field",
            "type S = { items: [2]i64 }\nfn main() -> i64 {\n    let s = S { items: [1, 2] }\n    var t: i64 = 0\n    loop x in s.items { t += x }\n    return t\n}\n",
            "`s.items[0..s.items.len]`",
        ),
        (
            "arr_literal",
            "fn main() -> i64 {\n    var t: i64 = 0\n    loop x in [1, 2, 3] { t += x }\n    return t\n}\n",
            "store it with `let` first and loop over a slice of that",
        ),
    ] {
        let msg = check_snippet_error(name, src);
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    // The case that crashed, through a slice: 1.2 MB looped over 200 times, with no copy.
    let (code, out, err) = build_and_run(
        "arr_big_slice",
        "use std.io\nvar T: [150000]i64 = [1; 150000]\nfn sum() -> i64 {\n    var s: i64 = 0\n    loop x in T[0..T.len] { s += x }\n    return s\n}\nup fn main() -> i64 {\n    var t: i64 = 0\n    loop k in 0..200 { t += sum() }\n    io.println_i64(t)\n    return 0\n}\n",
        false,
    );
    assert_eq!((code, out.as_str()), (0, "30000000\n"), "{err}");
}

#[test]
fn test_a_frame_larger_than_the_stack_is_refused() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let big = "var T: [400000]i64 = [1; 400000]\nfn main() -> i64 {\n    let c = T\n    return c[0] + c[399999]\n}\n";
    let msg = build_error("frame_3mib", big);
    assert!(
        msg.contains("`main` needs 3.1 MiB of stack each time it runs, but a program's threads have 2 MiB, so every call would end the program; most of it is `c` (3.1 MiB)"),
        "{msg}"
    );
    assert!(msg.contains("`mem.alloc_pages(n)` and `defer mem.free_pages(p)`"), "{msg}");
    assert!(msg.contains("`stack = \"8MiB\"` in strata.toml, or `--stack 8MiB`"), "{msg}");
    // A parameter passed by value is named as one.
    let msg = build_error(
        "frame_param",
        "var T: [400000]i64 = [1; 400000]\nfn first(a: [400000]i64) -> i64 {\n    var s: i64 = 0\n    loop i in 0..3 { s += a[i] }\n    return s\n}\nfn main() -> i64 {\n    return first(T)\n}\n",
    );
    // The caller's copy of the argument is the only one: the function reads it in place.
    assert!(msg.contains("`main` needs 3.1 MiB of stack"), "{msg}");
    assert!(msg.contains("most of it is a copy of an argument passed by value (3.1 MiB);"), "{msg}");

    let dir = std::env::temp_dir().join(format!("strata_stackflag_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.str"), big).unwrap();
    // The same program with a larger stack builds and runs.
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["run", "main.str", "--stack", "8MiB"]);
    assert_eq!(code, 2, "{stderr}");
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", "main.str", "-o", "big.exe", "--stack", "8MiB"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stack_reserve_of(&dir.join("big.exe")), 8 << 20);
    // Without one, a program asks for 2 MiB, and a frame of 1.2 MB fits.
    fs::write(dir.join("fits.str"), "var T: [150000]i64 = [1; 150000]\nfn main() -> i64 {\n    let c = T\n    return c[0] + c[149999]\n}\n").unwrap();
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", "fits.str", "-o", "fits.exe"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stack_reserve_of(&dir.join("fits.exe")), 2 << 20);
    assert_eq!(Command::new(dir.join("fits.exe")).status().unwrap().code(), Some(2));
    // Sizes are written in binary units and whole 64 KiB steps; libraries cannot set one.
    for (size, expected) in [
        ("8MB", "write the size in binary units, such as \"8MiB\""),
        ("100KiB", "is not a whole number of 64KiB steps"),
        ("2GiB", "can be from 64KiB to 1GiB"),
        ("big", "is not a stack size"),
    ] {
        let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", "fits.str", "--stack", size]);
        assert_ne!(code, 0, "{size}");
        assert!(stderr.contains(expected), "{size}: {stderr}");
        assert!(!stderr.contains("Building"), "{size}: the size is checked before building: {stderr}");
    }
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", "fits.str", "--dll", "--stack", "8MiB"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("a stack size is for programs: a library runs on the threads of the program that uses it"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_project_sets_its_stack_in_its_manifest() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    let src = "var T: [400000]i64 = [1; 400000]\nup fn main() -> i64 {\n    let c = T\n    return c[0] + c[399999]\n}\n";
    let dir = write_project("stack_manifest", &[("strata.toml", "[package]\nname = \"deep\"\nentry = \"main.str\"\nstack = \"8MiB\"\n"), ("main.str", src)]);
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build"]);
    assert_eq!(code, 0, "{stderr}");
    let exe = dir.join("build").join("release").join("deep.exe");
    assert_eq!(stack_reserve_of(&exe), 8 << 20);
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(2));
    // A project's stack is its manifest's to say.
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", "--stack", "4MiB"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("'--stack' is for building one file"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);

    for (name, manifest, expected) in [
        ("stack_dll", "[package]\nname = \"lib\"\nkind = \"dll\"\nentry = \"main.str\"\nstack = \"8MiB\"\n", "`stack` is for programs: a library runs on the threads"),
        ("stack_units", "[package]\nname = \"app\"\nentry = \"main.str\"\nstack = \"8MB\"\n", "`stack`: \"8MB\": write the size in binary units"),
    ] {
        let dir = write_project(name, &[("strata.toml", manifest), ("main.str", src)]);
        let (code, out, stderr) = strata_in(&dir, Some(&repo_root()), &["build"]);
        let _ = fs::remove_dir_all(&dir);
        assert_ne!(code, 0, "{name}");
        assert!((out + &stderr).contains(expected), "{name}: {stderr}");
    }
}

/// `exe` with the first `from` after `after` in it changed to `to`, of the same length: the
/// processor's answer to the start-up check, as another processor would give it.
fn answered_as(exe: &[u8], after: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let find = |from_at: usize, what: &[u8]| from_at + exe[from_at..].windows(what.len()).position(|w| w == what).expect("the check is there");
    let at = find(find(0, after), from);
    let mut other = exe.to_vec();
    other[at..at + to.len()].copy_from_slice(to);
    other
}

#[test]
fn test_a_program_says_so_on_a_processor_it_cannot_run_on() {
    // Kept in Rust: it changes the built program, to have the processor answer as an older one.
    let dir = write_project("processor", &[
        ("main.str", "use std.io\nfn main() -> i64 {\n    io.println(\"ran\")\n    return 7\n}\n"),
        ("lib.str", "up fn one() -> i64 {\n    return 1\n}\n"),
        ("asks.str", "use std.cpu\nvar ask: fn() -> bool = cpu.can_run\nfn main() -> i64 {\n    if ask() { return 1 }\n    return 0\n}\n"),
    ]);
    for args in [&["build", "main.str", "-o", "main.exe"][..], &["build", "lib.str", "--dll", "-o", "lib.dll"]] {
        let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), args);
        assert_eq!(code, 0, "{stderr}");
    }
    let exe = fs::read(dir.join("main.exe")).unwrap();
    let run = |name: &str, bytes: &[u8]| {
        let path = dir.join(format!("{name}.exe"));
        fs::write(&path, bytes).unwrap();
        let out = Command::new(&path).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    assert_eq!(run("as_built", &exe), (Some(7), "ran\n".to_string(), String::new()));

    // The check begins by keeping RBX in R9.
    const START: &[u8] = &[0x49, 0x89, 0xD9, 0x31, 0xC0, 0x31, 0xC9, 0x0F, 0xA2];
    // `cpuid; not rcx` and `cpuid; not rbx`, made `or rcx, -1; nop` and the like: none of it there.
    let (leaf_1, leaf_7) = ([0x0F, 0xA2, 0x48, 0xF7, 0xD1], [0x0F, 0xA2, 0x48, 0xF7, 0xD3]);
    let (none_1, none_7) = ([0x48, 0x83, 0xC9, 0xFF, 0x90], [0x48, 0x83, 0xCB, 0xFF, 0x90]);
    let all_1 = "SSE3, SSSE3, CMPXCHG16B, SSE4.1, SSE4.2, POPCNT, AVX, AVX's registers, ";
    let cases: [(&str, Vec<u8>, String); 5] = [
        // Leaf 0 says there is no leaf 7: nothing of the set, and nothing more is asked.
        ("too_old", answered_as(&exe, START, &[0x0F, 0xA2], &[0x90, 0x90]), format!("{all_1}AVX2, FMA, F16C, BMI1, BMI2, LZCNT, MOVBE")),
        ("no_leaf_1", answered_as(&exe, START, &leaf_1, &none_1), format!("{all_1}FMA, F16C, MOVBE")),
        ("no_leaf_7", answered_as(&exe, START, &leaf_7, &none_7), "AVX2, BMI1, BMI2".to_string()),
        // The last `not rcx` is of what leaf 0x8000_0001 said: `xor ecx, ecx` there first.
        ("no_lzcnt", answered_as(&exe, &[0xB8, 0x01, 0x00, 0x00, 0x80], &leaf_1, &none_1), "LZCNT".to_string()),
        // `xgetbv` made `xor eax, eax`: a system that keeps no wide register.
        ("not_kept", answered_as(&exe, START, &[0x0F, 0x01, 0xD0], &[0x31, 0xC0, 0x90]), "AVX's registers".to_string()),
    ];
    for (name, bytes, missing) in &cases {
        let (code, out, err) = run(name, bytes);
        assert_eq!((code, out.as_str()), (Some(216), ""), "{name}: {err}");
        assert!(err.starts_with("\nerror: this program needs a processor with the x86-64-v3 instructions"), "{name}: {err}");
        assert!(err.ends_with(&format!(" Missing here: {missing}.\n")), "{name}: {err}");
    }

    // A library answers Windows that it will not load: ERROR_DLL_INIT_FAILED.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut u8;
        fn GetLastError() -> u32;
    }
    let load = |name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        let wide: Vec<u16> = path.to_str().unwrap().encode_utf16().chain([0]).collect();
        unsafe { if LoadLibraryW(wide.as_ptr()).is_null() { GetLastError() } else { 0 } }
    };
    let dll = fs::read(dir.join("lib.dll")).unwrap();
    assert_eq!(load("good.dll", &dll), 0);
    assert_eq!(load("refused.dll", &answered_as(&dll, START, &leaf_7, &none_7)), 1114);

    // `cpu.can_run` is asked on those processors too, so it has no instruction they lack: none
    // of the float registers', whichever way the compiler clears and copies a record.
    let (code, listing, stderr) = strata_in(&dir, Some(&repo_root()), &["disasm", "asks.str"]);
    assert_eq!(code, 0, "{stderr}");
    let asks = listing.split_once("_can_run>:").expect("the check is called").1.split("\n\n").next().unwrap();
    assert!(asks.contains("cpuid") && asks.contains("xgetbv") && asks.contains("ret"), "{asks}");
    for not_there in ["mm0", "mm1", "mm2", "lzcnt", "tzcnt", "movbe", "call"] {
        assert!(!asks.contains(not_there), "{not_there}: {asks}");
    }
    // A windowed program has no console, so its refusal shows a message as well.
    for (args, shows) in [(&["build", "main.str", "--gui", "-o", "gui.exe"][..], true), (&["build", "main.str", "-o", "cui.exe"], false)] {
        assert_eq!(strata_in(&dir, Some(&repo_root()), args).0, 0);
        let built = fs::read(dir.join(args[args.len() - 1])).unwrap();
        assert_eq!(built.windows(11).any(|w| w == b"MessageBoxA"), shows);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_running_out_of_stack_is_reported() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A program that ran out of stack used to vanish without a word. It still ends, with the
    // same exit code, but says what happened and on which thread.
    const STATUS_STACK_OVERFLOW: i32 = 0xC000_00FD_u32 as i32;
    let deep = "var T: [2000000]i64 = [1; 2000000]\nfn sum(a: []i64, i: i64) -> i64 {\n    if i == a.len { return 0 }\n    return a[i] + sum(a, i + 1)\n}\n";
    let (code, _, err) = build_and_run("overflow_main", &format!("{deep}fn main() -> i64 {{\n    return sum(T[0..T.len], 0) % 256\n}}\n"), false);
    assert_eq!(code, STATUS_STACK_OVERFLOW, "{err}");
    assert!(err.contains("error: the program ran out of stack on its main thread (stack overflow)"), "{err}");
    let (code, _, err) = build_and_run(
        "overflow_thread",
        &format!("use std.sync\n{deep}fn worker(p: *u8) -> u32 {{\n    return sum(T[0..T.len], 0) as u32\n}}\nup fn main() -> i64 {{\n    (sync.spawn(worker, \"\".ptr as *u8)).join()\n    return 0\n}}\n"),
        false,
    );
    assert_eq!(code, STATUS_STACK_OVERFLOW, "{err}");
    assert!(err.contains("ran out of stack on a thread it started"), "{err}");
    assert!(err.contains("`sync.spawn_with_stack`"), "{err}");
    // A thread given room for it finishes the same work.
    let (code, out, err) = build_and_run(
        "overflow_room",
        &format!("use std.io\nuse std.sync\n{deep}var RESULT: i64 = 0\nfn worker(p: *u8) -> u32 {{\n    RESULT = sum(T[0..T.len], 0)\n    return 0\n}}\nup fn main() -> i64 {{\n    (sync.spawn_with_stack(worker, \"\".ptr as *u8, 256 * 1024 * 1024)).join()\n    io.println_i64(RESULT)\n    return 0\n}}\n"),
        false,
    );
    assert_eq!((code, out.as_str()), (0, "2000000\n"), "{err}");
    // Exceptions that are not about the stack pass the handler by: a null read still ends the
    // program as an access violation.
    let (code, _, err) = build_and_run("overflow_other", "fn main() -> i64 {\n    var z: i64 = 0\n    let p = z as *i64\n    return p.*\n}\n", false);
    assert_eq!(code, 0xC000_0005_u32 as i32, "{err}");
    assert!(!err.contains("ran out of stack"), "{err}");
}

#[test]
fn test_a_large_value_passed_by_value_is_copied_once() {
    // Kept in Rust: it checks `strata ir` as a user runs it.
    // A record or array passed by value was copied twice: by the caller into a temporary for
    // the call, and again by the function into a slot of its own. The function now reads the
    // caller's copy, which belongs to that one call, so it is still the function's own.
    let (code, out, err) = build_and_run(
        "byval_semantics",
        "use std.io\ntype Big = { a: i64, b: i64, c: i64, d: i64, e: i64, f: i64, g: i64, h: i64, i: i64 }\nfn bump(p: *i64) { p.* += 100 }\nfn change(x: Big) -> i64 {\n    bump(&x.b)\n    return x.a + x.b\n}\nfn pass_on(x: Big) -> i64 {\n    let r = change(x)\n    return r * 1000 + x.a + x.b\n}\nfn sum_ptr(p: *Big) -> i64 { return p.a + p.i }\nfn addr(x: Big) -> i64 { return sum_ptr(&x) }\nup fn main() -> i64 {\n    var v = Big { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9 }\n    io.println_i64(change(v))\n    io.println_i64(v.a + v.b)\n    io.println_i64(pass_on(v))\n    io.println_i64(v.a + v.b)\n    io.println_i64(addr(v))\n    return 0\n}\n",
        false,
    );
    assert_eq!((code, out.as_str()), (0, "103\n3\n103003\n3\n10\n"), "{err}");

    // One 4096-byte copy per call, where there were two.
    let dir = std::env::temp_dir().join(format!("strata_byval_ir_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("main.str"),
        "type Block = { data: [512]i64 }\nfn score(b: Block, k: i64) -> i64 {\n    return b.data[k & 511] + b.data[(k * 7) & 511]\n}\nfn main() -> i64 {\n    var b = Block { data: [3; 512] }\n    var acc: i64 = 0\n    loop k in 0..1000 { acc +%= score(b, k) }\n    return acc & 255\n}\n",
    )
    .unwrap();
    let (code, ir, stderr) = strata_in(&dir, Some(&repo_root()), &["ir", "main.str"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stderr}");
    let copies = ir.lines().filter(|l| l.contains("MemCopy") && l.contains("size: 4096 }")).count();
    assert_eq!(copies, 1, "{ir}");

    // A function that calls itself keeps its own copy, so a call to itself in tail position
    // still reuses the frame: two million levels with a 72-byte record by value.
    let (code, out, err) = build_and_run(
        "byval_tail",
        "use std.io\ntype Big = { a: i64, b: i64, c: i64, d: i64, e: i64, f: i64, g: i64, h: i64, n: i64 }\nfn walk(x: Big, acc: i64) -> i64 {\n    if x.n == 0 { return acc }\n    var y = x\n    y.n = x.n - 1\n    y.a = x.a + 1\n    return walk(y, acc + x.a)\n}\nup fn main() -> i64 {\n    let b = Big { a: 0, b: 0, c: 0, d: 0, e: 0, f: 0, g: 0, h: 0, n: 2000000 }\n    io.println_i64(walk(b, 0))\n    return 0\n}\n",
        false,
    );
    assert_eq!((code, out.as_str()), (0, "1999999000000\n"), "{err}");
}

// ---------------------------------------------------------------- M253: built-ins in one table

#[test]
fn test_completion_offers_the_builtins_that_exist() {
    // Kept in Rust: it talks to the language server as an editor does.
    use std::io::Cursor;
    fn frame(json: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{}", json.len(), json).into_bytes()
    }
    let text = "up fn main() -> i64 {\\n    let a = debu\\n    let b = simd_f64x2_a\\n    let c = sizeo\\n    return 0\\n}\\n";
    let mut input = Vec::new();
    input.extend(frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    ));
    input.extend(frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///b.str","languageId":"strata","version":1,"text":"{text}"}}}}}}"#
    )));
    for (id, line, ch) in [(2, 1, 16), (3, 2, 24), (4, 3, 17)] {
        input.extend(frame(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"textDocument/completion","params":{{"textDocument":{{"uri":"file:///b.str"}},"position":{{"line":{line},"character":{ch}}}}}}}"#
        )));
    }
    input.extend(frame(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#));
    input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));
    let mut out = Vec::new();
    strata::lsp::serve_lsp(&mut Cursor::new(input), &mut out).expect("serve_lsp");
    let mut reader = Cursor::new(out);
    let mut msgs = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut reader).expect("read_lsp") {
        msgs.push(m);
    }
    let reply = |id: i32| msgs.iter().find(|m| m.contains(&format!("\"id\":{id},"))).cloned().unwrap_or_default();
    let debu = reply(2);
    let def = strata::builtins::globals().find(|d| d.name == "debug_build").unwrap();
    assert!(debu.contains("\"label\":\"debug_build\""), "{debu}");
    assert!(!debu.contains("\"label\":\"debug\""), "offers a name that does not exist: {debu}");
    assert!(debu.contains(&def.doc[..12]), "no description: {debu}");
    assert!(reply(3).contains("\"label\":\"simd_f64x2_add\""), "{}", reply(3));
    let sizes = reply(4);
    assert!(sizes.contains("\"label\":\"sizeof\""), "{sizes}");
}

#[test]
fn test_every_builtin_round_trips_through_the_formatter() {
    // Kept in Rust: it checks the formatter on source text.
    use strata::builtins::{Args, Builtin};
    let mut body = String::new();
    for def in strata::builtins::globals() {
        let call = match def.args {
            Args::Type => format!("{}(i64)", def.name),
            Args::TypeAndField => format!("{}(S, a)", def.name),
            Args::Values(ps) => format!("{}({})", def.name, vec!["x"; ps.len()].join(", ")),
            Args::Declared => unreachable!("only std functions are declared"),
        };
        if def.op == Builtin::Assert {
            body.push_str(&format!("    {call}\n"));
        } else {
            body.push_str(&format!("    let v_{} = {call}\n", def.name));
        }
    }
    let src = format!("type S = {{ a: i64 }}\nfn f(x: i64) {{\n{body}}}\n");
    let once = strata::fmt::format_source(&src, "b.str").expect("every built-in parses");
    for def in strata::builtins::globals() {
        assert!(once.contains(&format!("{}(", def.name)), "`{}` lost: {once}", def.name);
    }
    let twice = strata::fmt::format_source(&once, "b.str").unwrap();
    assert_eq!(once, twice, "formatting is not stable");
}

#[test]
fn test_builtins_from_the_table_compile_and_run() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, out) = compile_and_run_snippet(
        "m253_builtins",
        r#"
use std.bits
use std.io
use std.atomic

type Pair = { a: u8, b: i64 }
// Measured from types, where a constant is required.
let PAIR_BYTES: i64 = sizeof(Pair) + alignof(Pair) + offsetof(Pair, b) + type_info(Pair).fields.len
let B_AT: i64 = type_info(Pair).fields[1].offset + type_info(Pair).fields[1].info.size

up fn main() -> i64 {
    assert(PAIR_BYTES == 16 + 8 + 8 + 2)
    assert(B_AT == 16)
    var n: i64 = 40
    let before = atomic.fetch_add(&n, 2, atomic.Order.SeqCst)
    let seen = atomic.compare_exchange(&n, 42, 7, atomic.Order.SeqCst)
    assert(before == 40 && seen == 42 && n == 7)
    assert(bits.rotl(1 as u64, 65) == 2)
    var a: [2]f64 = [1.5, 2.0]
    var b: [2]f64 = [0.5, 3.0]
    var c: [2]f64 = [0.0, 0.0]
    simd_f64x2_add(&c[0] as *u8, &a[0] as *u8, &b[0] as *u8)
    assert(c[0] == 2.0 && c[1] == 5.0)
    io.println(type_info(Pair).name)
    io.println(type_info(Pair).fields[1].name)
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Pair") && out.contains("b"), "{out}");
}

#[test]
fn test_builtin_arguments_are_checked_against_the_table() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let dir = std::env::temp_dir().join(format!("strata_m253_err_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cases = [
        ("let v = debug_build(1)", "`debug_build` takes 0 values, found 1"),
        ("var n: i32 = 0\n    simd_f64x2_add(n, n, n)", "`simd_f64x2_add` takes a pointer, found i32"),
        ("simd_f64x2_add()", "`simd_f64x2_add` takes 3 values, found 0"),
        // What these did is a function of `std.math`, and nothing else.
        ("let v = sqrt_f64(1.0)", "math.sqrt(x)"),
        ("let v = popcnt_u64(1)", "bits.popcnt(x)"),
    ];
    for (i, (body, want)) in cases.iter().enumerate() {
        let src = dir.join(format!("c{i}.str"));
        fs::write(&src, format!("up fn main() -> i64 {{\n    {body}\n    return 0\n}}\n")).unwrap();
        let err = check_file(&src, Some(std_dir())).unwrap_err();
        assert!(err.message.contains(want), "case {i}: wanted {want:?}, got {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- M254: one error-union lowering

#[test]
fn test_try_and_catch_give_every_kind_of_value() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, out) = compile_and_run_snippet(
        "m254_try_catch",
        r#"
use std.io

type E = | Small | Big(i64)
type Rec = { a: i64, b: f64, c: u8 }
type Shape = | Dot | Box(i64, i64) | Disc(f64)

fn int_of(n: i64) -> i32 ! E {
    if n < 0 { return err(E.Big(n)) }
    if n > 100 { return err(E.Small) }
    return ok(n as i32)
}
fn float_of(n: i64) -> f64 ! E {
    if n == 0 { return err(E.Small) }
    return ok(1.5 * (n as f64))
}
fn rec_of(n: i64) -> Rec ! E {
    if n == 0 { return err(E.Big(9)) }
    return ok(Rec { a: n, b: 0.25, c: 200 })
}
fn nothing(n: i64) -> void ! E {
    if n == 0 { return err(E.Small) }
    return ok()
}
// `try` in each position: a scalar, a float, a record, nothing.
fn chain(n: i64) -> i64 ! E {
    let i = try int_of(n)
    let f = try float_of(n)
    let r = try rec_of(n)
    try nothing(n)
    return ok((i as i64) + (f as i64) + r.a + (r.c as i64))
}
fn code_of(e: E) -> i64 {
    return match e {
        E.Small => -1,
        E.Big(v) => v,
    }
}
fn area(s: Shape) -> f64 {
    return match s {
        Shape.Dot => 0.0,
        Shape.Box(w, h) => (w * h) as f64,
        Shape.Disc(r) => 3.0 * r * r,
    }
}

fn early() -> i64 ! E {
    let v = int_of(-1) catch {
        return ok(42)
    }
    return ok(v as i64)
}

up fn main() -> i64 {
    // catch giving a scalar, a float and a record, with and without a binding.
    let a = int_of(7) catch |e| { code_of(e) as i32 }
    let b = int_of(-4) catch |e| { code_of(e) as i32 }
    let c = int_of(500) catch { 11 as i32 }
    let d = float_of(0) catch { 2.5 }
    let r1 = rec_of(3) catch |e| { Rec { a: code_of(e), b: 1.0, c: 1 } }
    let r2 = rec_of(0) catch |e| { Rec { a: code_of(e), b: 1.0, c: 1 } }
    var failed: i64 = 0
    nothing(0) catch { failed = 1 }
    assert(a == 7 && b == -4 && c == 11 && d == 2.5)
    assert(r1.a == 3 && r1.b == 0.25 && r1.c == 200)
    assert(r2.a == 9 && r2.c == 1 && failed == 1)
    // try's error path returns the callee's error, payload and all.
    let good = chain(4) catch { -100 }
    let bad = chain(-3) catch |e| { code_of(e) * 1000 }
    assert(good == 4 + 6 + 4 + 200)
    assert(bad == -3000)
    // A handler that leaves the function.
    let z = early() catch { -1 }
    assert(z == 42)
    assert(area(Shape.Box(3, 4)) == 12.0 && area(Shape.Disc(2.0)) == 12.0 && area(Shape.Dot) == 0.0)
    io.println("all good")
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("all good"), "{out}");
}

#[test]
fn test_try_and_catch_hold_under_debug_checks() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // The same paths with run-time checks on, where a wrong offset or size is caught.
    let dir = std::env::temp_dir().join(format!("strata_m254_dbg_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"
type E = | A(i64) | B
type Big = { x: [8]i64 }
fn mk(n: i64) -> Big ! E {
    if n == 0 { return err(E.A(5)) }
    var v = Big { x: [0; 8] }
    v.x[7] = n
    return ok(v)
}
fn sum(n: i64) -> i64 ! E {
    let b = try mk(n)
    return ok(b.x[7])
}
up fn main() -> i64 {
    let s = sum(9) catch { 0 }
    let t = sum(0) catch |e| {
        let code = match e {
            E.A(v) => v,
            E.B => 0,
        }
        code
    }
    let u = mk(0) catch |e| { Big { x: [1; 8] } }
    assert(s == 9 && t == 5 && u.x[7] == 1)
    return 0
}
"#,
    )
    .unwrap();
    let bin = env!("CARGO_BIN_EXE_strata");
    let run = Command::new(bin).args(["run", src.to_str().unwrap(), "--debug"]).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(run.status.code(), Some(0), "{}", String::from_utf8_lossy(&run.stderr));
}

// ---------------------------------------------------------------- M255: one match lowering

#[test]
fn test_match_statements_and_expressions_take_one_path() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, out) = compile_and_run_snippet(
        "m255_match",
        r#"
use std.io

type Op = | Push(i64) | Pop | Add | Jump(i64, bool)

fn weight(op: Op) -> i64 {
    // An expression: bindings, a guard that fails over to the next arm, an or-pattern.
    return match op {
        Op.Push(v) if v > 100 => 3,
        Op.Push(v) => v,
        Op.Pop | Op.Add => 1,
        Op.Jump(to, back) if back => -to,
        Op.Jump(to, _) => to,
    }
}

fn bucket(n: i64) -> i64 {
    // A statement on integers need not cover them all.
    var b: i64 = -1
    match n {
        0 => { b = 0 }
        1..=9 => { b = 1 }
        10 | 20 | 30 => { b = 2 }
    }
    return b
}

fn run(ops: []Op) -> i64 {
    var total: i64 = 0
    loop i, op in ops {
        // A statement whose arms break, continue and return.
        match op {
            Op.Pop => { continue }
            Op.Jump(_, back) if back => { break }
            Op.Push(v) => {
                if v == 999 { return -999 }
                total += weight(op)
            }
            _ => { total += weight(op) * 10 }
        }
    }
    return total
}

up fn main() -> i64 {
    assert(weight(Op.Push(5)) == 5 && weight(Op.Push(500)) == 3)
    assert(weight(Op.Add) == 1 && weight(Op.Pop) == 1)
    assert(weight(Op.Jump(4, true)) == -4 && weight(Op.Jump(4, false)) == 4)
    assert(bucket(0) == 0 && bucket(5) == 1 && bucket(20) == 2 && bucket(15) == -1)
    var ops: [5]Op = [Op.Push(2), Op.Pop, Op.Add, Op.Jump(1, true), Op.Push(7)]
    assert(run(ops[0..5]) == 2 + 10)
    var bad: [2]Op = [Op.Push(1), Op.Push(999)]
    assert(run(bad[0..2]) == -999)
    // A match expression as a value inside a match statement's arm.
    var seen: i64 = 0
    match weight(Op.Push(3)) {
        3 => { seen = match Op.Add { Op.Add => 30, _ => 0 } }
        _ => { seen = -1 }
    }
    assert(seen == 30)
    io.println("matched")
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("matched"), "{out}");
}

// ---------------------------------------------------------------- M256: one constant evaluator

#[test]
fn test_constants_give_the_same_answers_everywhere() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Every case BUGS 174 found refused, and each worked out three ways: as a module-level
    // constant, as an array length, and at run time.
    let (code, out) = compile_and_run_snippet(
        "m256_same",
        r#"
use std.io

let A: i64 = 4
let B: i64 = A * A
let C: u8 = (300 & 255) as u8
let D: bool = 3 > 2 && true
let E: i64 = if D { B + 1 } else { 0 }
let F: i64 = match B { 16 => 100, _ => 0 }
let NAME: str = "strata"
let G: i64 = NAME.len
let H: [4]i64 = [A; 4]
let I: i64 = H[3] + H[0]
let J: u32 = 0xFFFFFFFF +% 2
let K: f32 = 0.1 + 0.2
let L: i64 = (-7) / 2 + (-7) % 2

type Rgb = { r: u8, g: u8, b: u8 }
type Mode = | Off | Level(i64)
let GREY: Rgb = Rgb { r: C, g: C, b: C }
let M: i64 = GREY.g as i64
let LOUD: Mode = Mode.Level(B)
let TABLE: [3]Rgb = [GREY, Rgb { r: 1, g: 2, b: 3 }, GREY]
let N: i64 = TABLE[1].b as i64

// The same expressions as array lengths.
var la: [A * A]u8 = [0; A * A]
var lb: [(300 & 255) as u8]u8 = [0; 44]
var lc: [if D { B + 1 } else { 0 }]u8 = [0; 17]
var ld: [NAME.len]u8 = [0; 6]
var le: [TABLE[1].b]u8 = [0; 3]

assert(B == 16 && C == 44 && E == 17 && F == 100 && G == 6 && I == 8)
assert(J == 1 && L == -3 - 1 && M == 44 && N == 3)

fn lev(m: Mode) -> i64 {
    return match m { Mode.Off => 0, Mode.Level(v) => v }
}

up fn main() -> i64 {
    var a: i64 = 4
    // At run time, from variables the optimizer cannot see through.
    let b = a * a
    let c = (((a * 75) & 255)) as u8
    var k: f32 = 0.1
    k = k + 0.2
    assert(b == B && c == C && k == K)
    assert(la.len == B && lb.len == 44 && lc.len == 17 && ld.len == 6 && le.len == 3)
    assert(lev(LOUD) == 16 && GREY.b == 44)
    io.println("same")
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("same"), "{out}");
}

#[test]
fn test_constants_are_checked_as_debug_builds_check() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let cases = [
        ("overflow", "let X: u8 = 200\nlet Y: u8 = X + X\n", "`200 + 200` is 400, which does not fit in `u8`"),
        ("index", "let T: [3]i64 = [1, 2, 3]\nlet I: i64 = 3\nlet X: i64 = T[I]\n", "index 3 is out of bounds for an array of 3 elements"),
        ("divide", "let Z: i64 = 0\nlet X: i64 = 10 / Z\n", "division by zero"),
        ("shift", "let S: i64 = 64\nlet X: i64 = 1 << S\n", "shift amount 64 is out of range for `i64`"),
        ("var", "var V: i64 = 3\nlet X: i64 = V + 1\n", "it reads `V`, a `var`, which may change"),
        ("foreign", "extern \"kernel32.dll\" fn GetTickCount() -> u32\nlet X: u32 = GetTickCount()\n", "it uses foreign code, `kernel32.dll!GetTickCount`"),
        ("length", "var V: i64 = 3\nvar A: [V]u8 = [0; 3]\n", "an array length must be known when compiling"),
        ("assert", "let X: i64 = 3\nassert(X * 2 == 7)\n", "assertion failed when compiling"),
        ("assert_var", "var X: i64 = 3\nassert(X == 3)\n", "a module-level `assert` must be known when compiling"),
    ];
    for (name, decls, want) in cases {
        let msg = check_snippet_error(&format!("m256_{name}"), &format!("{decls}fn main() -> i64 {{\n    return 0\n}}\n"));
        assert!(msg.contains(want), "{name}: wanted {want:?}, got {msg}");
    }
}

#[test]
fn test_module_level_assert_is_formatted_and_passes() {
    // Kept in Rust: it checks the formatter on source text.
    let src = "let A: i64 = 3\nassert(A*2==6)\nfn main() -> i64 {\n    return 0\n}\n";
    let formatted = strata::fmt::format_source(src, "a.str").unwrap();
    assert!(formatted.contains("assert(A * 2 == 6)\n"), "{formatted}");
    let (code, out) = compile_and_run_snippet("m256_assert_ok", src);
    assert_eq!(code, 0, "{out}");
}

// ---------------------------------------------------------------- M257: kit k-d tree

#[test]
fn test_reading_a_large_constant_does_not_copy_it() {
    // Kept in Rust: it times the compiler from outside.
    // BUGS 179: each element read from a named constant copied the whole of it first. 4000
    // reads of an 8 MB table took about 7 seconds to check; they take milliseconds now.
    let mut src = String::from("let T: [1000000]i64 = [7; 1000000]\nfn main() -> i64 {\n    var x: i64 = 0\n");
    for k in 0..4000 {
        src.push_str(&format!("    x = x + T[{}]\n", k % 1000));
    }
    src.push_str("    return x\n}\n");
    let dir = std::env::temp_dir().join(format!("strata_m256_big_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, &src).unwrap();
    let start = std::time::Instant::now();
    let checked = check_file(&path, Some(std_dir()));
    let took = start.elapsed();
    let _ = fs::remove_dir_all(&dir);
    assert!(checked.is_ok(), "{:?}", checked.err());
    assert!(took < std::time::Duration::from_secs(3), "took {took:?}");
}

// ---------------------------------------------------------------- M258: source positions through the IR

#[test]
fn test_debug_builds_mark_each_statement_in_the_machine_code() {
    // Kept in Rust: it checks `strata disasm` as a user runs it.
    let dir = std::env::temp_dir().join(format!("strata_m258_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("lines.str");
    fs::write(
        &src,
        "use std.io\n\
         fn count(n: i64, acc: i64) -> i64 {\n\
         \x20   if n == 0 {\n\
         \x20       return acc\n\
         \x20   }\n\
         \x20   return count(n - 1, acc + n)\n\
         }\n\
         up fn main() -> i64 {\n\
         \x20   var a: i64 = 3\n\
         \x20   a = count(a, 0)\n\
         \x20   if a > 5 {\n\
         \x20       io.println(\"more\")\n\
         \x20   }\n\
         \x20   return 0\n\
         }\n",
    )
    .unwrap();
    let bin = env!("CARGO_BIN_EXE_strata");
    let run = |debug: bool| {
        let mut args = vec!["disasm", src.to_str().unwrap()];
        if debug {
            args.push("--debug");
        }
        let out = Command::new(bin).args(&args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
    };
    let debug = run(true);
    let release = run(false);
    let _ = fs::remove_dir_all(&dir);
    // Lines marked within one function, in the order they appear.
    let marks_in = |text: &str, func: &str| -> Vec<String> {
        let start = text.find(&format!("<{func}>:\n")).unwrap_or_else(|| panic!("no {func}: {text}"));
        let body = &text[start..];
        let end = body[1..].find("\n0x").map_or(body.len(), |e| e + 1);
        body[..end].lines().filter_map(|l| l.trim().strip_prefix("; ")).map(str::to_string).collect()
    };
    let main = marks_in(&debug, "main");
    // Each statement of `main`, in order, in its own file; the inlined `println` keeps
    // the lines of `io.str`.
    let mine: Vec<&String> = main.iter().filter(|m| m.starts_with("lines.str:")).collect();
    // The call inside the `if` (line 12) has code of its own, the load of `a`, which a
    // `--debug` build keeps in memory (M265).
    assert_eq!(mine, ["lines.str:9:5", "lines.str:10:5", "lines.str:11:5", "lines.str:12:9", "lines.str:14:5"], "{main:?}");
    assert!(main.iter().any(|m| m.starts_with("io.str:")), "inlined code lost its lines: {main:?}");
    // The self tail call became a loop and keeps the marks of its statements.
    // Named `m<module>_count`, the module's number being where the loader put it.
    let count_name = debug
        .lines()
        .find_map(|l| l.split_once(" <").and_then(|(_, rest)| rest.strip_suffix(">:")).filter(|n| n.starts_with('m') && n.ends_with("_count")))
        .expect("a function count")
        .to_string();
    let count = marks_in(&debug, &count_name);
    assert!(count.iter().any(|m| m == "lines.str:3:5") && count.iter().any(|m| m == "lines.str:6:5"), "{count:?}");
    assert!(!release.contains("; lines.str:"), "a release build has no line marks");
}

// ---------------------------------------------------------------- M259: compile-time function calls

#[test]
fn test_functions_run_where_a_constant_is_required() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, out) = compile_and_run_snippet(
        "m259_calls",
        r#"
use std.io
use std.hash

type Shape = interface { fn area() -> i64 }
type Square = { side: i64 }
fn Square.area(self: *Square) -> i64 { return self.side * self.side }
fn total(s: Shape) -> i64 { return s.area() }
fn square_area(n: i64) -> i64 {
    var sq = Square { side: n }
    return total(&sq)
}

fn fib(n: i64) -> i64 {
    if n < 2 { return n }
    return fib(n - 1) + fib(n - 2)
}
fn biggest[T](a: T, b: T) -> T {
    if a > b { return a }
    return b
}
type P = { x: i64, y: f64, tag: u8 }
fn make(n: i64) -> P { return P { x: n * 2, y: 0.25 * (n as f64), tag: 7 } }
fn word(n: i64) -> str {
    if n > 0 { return "positive" }
    return "not"
}
fn squares() -> [5]i64 {
    var a: [5]i64 = [0; 5]
    loop i, x in a[0..5] {
        a[i] = (i as i64) * (i as i64)
    }
    return a
}
fn sum_to(n: i64) -> i64 {
    var s: i64 = 0
    var i: i64 = 1
    loop i <= n {
        s += i
        i += 1
    }
    return s
}

let F: i64 = fib(15)
let B: f64 = biggest[f64](2.5, -1.0)
let PT: P = make(4)
let W: str = word(3)
let SQ: [5]i64 = squares()
let AREA: i64 = square_area(6)
var BUF: [sum_to(10)]u8 = [0; 55]
assert(F == 610 && B == 2.5 && PT.x == 8 && PT.tag == 7 && SQ[4] == 16 && AREA == 36)

up fn main() -> i64 {
    // The same functions at run time give the same answers.
    var n: i64 = 15
    assert(fib(n) == F && make(4).y == PT.y && square_area(6) == AREA && BUF.len == 55)
    io.println(W)
    io.println_i64(hash.crc32("123456789") as i64)
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.replace("\r\n", "\n"), "positive\n3421780262\n");
}

#[test]
fn test_compile_time_errors_name_the_chain_of_calls() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let cases = [
        (
            "bounds",
            "fn step(t: [4]i64, i: i64) -> i64 {\n    return t[i]\n}\nfn walk() -> i64 {\n    var t: [4]i64 = [1, 2, 3, 4]\n    var s: i64 = 0\n    loop i in 0..5 {\n        s += step(t, i)\n    }\n    return s\n}\nlet X: i64 = walk()\n",
            "`X` -> walk (line 8) -> step (line 2): bounds check failed",
        ),
        (
            "foreign",
            "use std.vec\nuse std.mem\nfn grow() -> i64 {\n    var heap = mem.HeapAllocator.new()\n    var v = vec.Vec.new[i64](&heap)\n    v.push(1)\n    return v.len\n}\nlet X: i64 = grow()\n",
            "-> Vec.push (line",
        ),
        ("var", "var COUNT: i64 = 3\nfn get() -> i64 { return COUNT }\nlet X: i64 = get()\n", "`X` -> get (line 2): it reads `COUNT`, a `var`, which may change"),
        ("deep", "fn deep(n: i64) -> i64 {\n    return deep(n + 1) + 1\n}\nlet X: i64 = deep(0)\n", "deep (line 2) x 1000: goes more than 1000 calls deep"),
        ("self", "fn g() -> i64 {\n    var a: [g()]u8 = [0; 3]\n    return 3\n}\n", "`g`, which is still being checked"),
        ("overflow", "fn add(a: u8, b: u8) -> u8 { return a + b }\nlet X: u8 = add(200, 100)\n", "`X` -> add (line 1): integer overflow"),
    ];
    for (name, decls, want) in cases {
        let msg = check_snippet_error(&format!("m259_{name}"), &format!("{decls}fn main() -> i64 {{\n    return 0\n}}\n"));
        assert!(msg.contains(want), "{name}: wanted {want:?}, got {msg}");
    }
    // The foreign call is named at the end of the chain.
    let msg = check_snippet_error("m259_foreign2", "use std.vec\nuse std.mem\nfn grow() -> i64 {\n    var heap = mem.HeapAllocator.new()\n    var v = vec.Vec.new[i64](&heap)\n    v.push(1)\n    return v.len\n}\nlet X: i64 = grow()\nfn main() -> i64 {\n    return 0\n}\n");
    assert!(msg.contains("compile time cannot use foreign code, `kernel32.dll!"), "{msg}");
}

#[test]
fn test_constants_that_run_no_code_cost_nothing_extra() {
    // Kept in Rust: it times the compiler from outside.
    // BUGS 181: each constant prepared a compile-time interpreter, copying every global
    // declared so far. 5000 constants after a 2 MB table would copy 10 GB.
    let mut src = String::from("let BIG: [262144]i64 = [3; 262144]\n");
    for k in 0..5000 {
        src.push_str(&format!("let C{k}: i64 = {k} * 2 + 1\n"));
    }
    src.push_str("fn main() -> i64 {\n    return C4999 + BIG[7]\n}\n");
    let dir = std::env::temp_dir().join(format!("strata_m259_many_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.str");
    fs::write(&path, &src).unwrap();
    let start = std::time::Instant::now();
    let checked = check_file(&path, Some(std_dir()));
    let took = start.elapsed();
    let _ = fs::remove_dir_all(&dir);
    assert!(checked.is_ok(), "{:?}", checked.err());
    assert!(took < std::time::Duration::from_secs(3), "took {took:?}");
}

// ---------------------------------------------------------------- M260: value generic parameters

#[test]
fn test_value_generic_parameters() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, out) = compile_and_run_snippet(
        "m260_values",
        r#"
use std.io

type Ring[T, N: i64] = { items: [N]T, head: i64, len: i64 }

fn Ring.cap[T, N: i64](self: *Ring[T, N]) -> i64 { return N }
fn Ring.push[T, N: i64](self: *Ring[T, N], x: T) {
    self.items[(self.head + self.len) % N] = x
    if self.len < N {
        self.len += 1
    } else {
        self.head = (self.head + 1) % N
    }
}
fn Ring.oldest[T, N: i64](self: *Ring[T, N]) -> T { return self.items[self.head] }

// `N` is read from the argument's length.
fn sum[N: i64](a: [N]i64) -> i64 {
    var s: i64 = 0
    loop i in 0..N {
        s += a[i]
    }
    return s
}
fn pick[B: bool](yes: i64, no: i64) -> i64 {
    if B { return yes }
    return no
}
fn twice[K: u8]() -> i64 { return (K as i64) * 2 }

let SIZE: i64 = 3

up fn main() -> i64 {
    var r = Ring[i64, 4] { items: [0; 4], head: 0, len: 0 }
    loop i in 1..7 {
        r.push(i * 10)
    }
    var small = Ring[u8, SIZE] { items: [0; 3], head: 0, len: 0 }
    small.push(5)
    var a: [5]i64 = [1, 2, 3, 4, 5]
    var b: [3]i64 = [10, 20, 30]
    assert(r.cap() == 4 && r.oldest() == 30 && small.cap() == 3 && small.oldest() == 5)
    assert(sum(a) == 15 && sum(b) == 60 && sum[3](b) == 60)
    assert(pick[true](1, 2) == 1 && pick[false](1, 2) == 2 && twice[200]() == 400)
    io.println("values")
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("values"), "{out}");
}

#[test]
fn test_value_generic_mistakes_are_refused() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let ring = "type Ring[T, N: i64] = { items: [N]T }\nfn small[K: u8]() -> i64 { return K as i64 }\nfn bad[N: i64]() -> i64 {\n    var x: N = 1\n    return x\n}\nlet SIZE: i64 = 3\n";
    let cases = [
        // Different values make different types.
        ("distinct", "    var a = Ring[i64, 4] { items: [0; 4] }\n    var b: Ring[i64, 8] = a\n", "Ring[i64,8]"),
        ("range", "    let x = small[300]()\n", "`K` takes a value of type u8, found 300"),
        ("type_for_value", "    var a: Ring[i64, i64] = Ring[i64, i64] { items: [0; 4] }\n", "`N` takes a value of type i64, found the type i64"),
        ("value_for_type", "    var a: Ring[4, 4] = Ring[4, 4] { items: [0; 4] }\n", "`T` takes a type, found the value 4"),
        ("not_a_type", "    var x: SIZE = 3\n", "'SIZE' is not a type"),
        ("param_not_a_type", "    var x: [2]4 = [1, 2]\n", "`4` is a value, not a type"),
        ("value_param_as_type", "    let y = bad[2]()\n", "`N` is a value, not a type"),
    ];
    for (name, body, want) in cases {
        let msg = check_snippet_error(&format!("m260_{name}"), &format!("{ring}fn main() -> i64 {{\n{body}    return 0\n}}\n"));
        assert!(msg.contains(want), "{name}: wanted {want:?}, got {msg}");
    }
}

#[test]
fn test_calling_an_element_of_an_array_of_functions() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // BUGS 182: `fs[i](x)` read `[i]` as a type argument and refused `i`.
    let (code, out) = compile_and_run_snippet(
        "bug182",
        r#"
use std.io
fn one(x: i64) -> i64 { return x + 1 }
fn two(x: i64) -> i64 { return x * 2 }
type H = { fs: [2]fn(i64) -> i64 }
let PICK: i64 = 1
up fn main() -> i64 {
    var fs: [2]fn(i64) -> i64 = [one, two]
    var h = H { fs: fs }
    var i: i64 = 1
    let s = fs[0..2]
    io.println_i64(fs[i](10) + fs[0](10) + h.fs[i](7) + s[PICK](1) + h.fs[PICK](2))
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.trim(), (20 + 11 + 14 + 2 + 4).to_string());
}

// ---------------------------------------------------------------- M262: kit CRC checksums

#[test]
fn test_an_endless_empty_loop_at_compile_time_stops() {
    // Kept in Rust: it times the compiler from outside.
    // BUGS 183: a loop with an empty body is only jumps, which the step limit did not count,
    // so the compiler hung.
    let start = std::time::Instant::now();
    let msg = check_snippet_error("bug183", "fn spin() -> i64 {\n    loop {}\n    return 0\n}\nlet X: i64 = spin()\nfn main() -> i64 {\n    return X\n}\n");
    assert!(msg.contains("runs more than 100000000 steps"), "{msg}");
    assert!(start.elapsed() < std::time::Duration::from_secs(30), "took {:?}", start.elapsed());
}

// ---------------------------------------------------------------- M264: atomic operations

#[test]
fn test_std_atomic_misuse_is_refused() {
    // Kept in Rust: what the compiler says about a program it refuses.
    let cases = [
        ("load_release", "    var x: i64 = 0\n    let v = atomic.load(&x, atomic.Order.Release)\n", "`atomic.load` cannot be `Release`"),
        ("store_acquire", "    var x: i64 = 0\n    atomic.store(&x, 1, atomic.Order.Acquire)\n", "`atomic.store` cannot be `Acquire`"),
        ("order_unknown", "    var x: i64 = 0\n    var o = atomic.Order.SeqCst\n    let v = atomic.load(&x, o)\n", "must be known when compiling"),
        ("fetch_pointer", "    var x: u8 = 0\n    var p = &x\n    let v = atomic.fetch_add(&p, &x, atomic.Order.SeqCst)\n", "`atomic.fetch_add` works on an integer, found *u8"),
        ("float", "    var x: f64 = 0.0\n    let v = atomic.load(&x, atomic.Order.SeqCst)\n", "works on an integer, a pointer or a bool, found f64"),
        ("not_pointer", "    let v = atomic.load(5, atomic.Order.SeqCst)\n", "`atomic.load` takes a pointer first"),
        ("relaxed_fence", "    atomic.fence(atomic.Order.Relaxed)\n", "a fence takes `Acquire`, `Release`, `AcqRel` or `SeqCst`"),
        ("old_builtin", "    var x: i64 = 0\n    let v = atomic_add(&x, 1)\n", "undefined symbol 'atomic_add'"),
    ];
    for (name, body, want) in cases {
        let msg = check_snippet_error(&format!("m264_{name}"), &format!("use std.atomic\nfn main() -> i64 {{\n{body}    return 0\n}}\n"));
        assert!(msg.contains(want), "{name}: wanted {want:?}, got {msg}");
    }
}

// ---------------------------------------------------------------- M265: PDB debug information

/// What Windows' own `dbghelp` reads from a program's `.pdb`: the PDB loaded and matched, each
/// function's address and first source line, and the names and sizes of its locals.
mod dbghelp {
    use std::ffi::{CStr, CString, c_void};

    #[link(name = "dbghelp")]
    unsafe extern "system" {
        fn SymSetOptions(options: u32) -> u32;
        fn SymInitialize(process: isize, search: *const i8, invade: i32) -> i32;
        fn SymLoadModuleEx(process: isize, file: *mut c_void, image: *const i8, module: *const i8, base: u64, size: u32, data: *mut c_void, flags: u32) -> u64;
        fn SymGetModuleInfo64(process: isize, addr: u64, info: *mut u8) -> i32;
        fn SymFromName(process: isize, name: *const i8, info: *mut u8) -> i32;
        fn SymGetLineFromAddr64(process: isize, addr: u64, disp: *mut u32, line: *mut Line64) -> i32;
        fn SymSetContext(process: isize, frame: *mut u8, ctx: *mut c_void) -> i32;
        fn SymEnumSymbols(process: isize, base: u64, mask: *const i8, cb: extern "system" fn(*const u8, u32, *mut c_void) -> i32, user: *mut c_void) -> i32;
        fn SymCleanup(process: isize) -> i32;
        fn SymGetTypeInfo(process: isize, base: u64, id: u32, kind: i32, out: *mut c_void) -> i32;
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
    }

    unsafe fn type_info(h: isize, base: u64, id: u32, kind: i32) -> Option<u64> {
        let mut v = 0u64;
        (unsafe { SymGetTypeInfo(h, base, id, kind, &mut v as *mut u64 as *mut c_void) } != 0).then_some(v)
    }

    unsafe fn type_name(h: isize, base: u64, id: u32) -> String {
        let Some(p) = (unsafe { type_info(h, base, id, 1) }) else { return "?".into() };
        let p = p as *mut u16;
        let mut n = 0;
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
        unsafe { LocalFree(p as *mut c_void) };
        s
    }

    /// Each local of `func` with its type's name and, for each field that is a pointer, the
    /// name and size of what it points to: (local, type, [(field, pointee, size)]).
    /// A local: its name, its type's name, and its pointer fields (field, pointee, size).
    pub type LocalType = (String, String, Vec<(String, String, u64)>);

    pub fn local_types(exe: &std::path::Path, func: &str) -> Vec<LocalType> {
        static NEXT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0x6150);
        let h = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = CString::new(exe.parent().unwrap().to_str().unwrap()).unwrap();
        let image = CString::new(exe.to_str().unwrap()).unwrap();
        let name = CString::new(func).unwrap();
        unsafe {
            SymSetOptions(0x10 | 0x2);
            assert!(SymInitialize(h, dir.as_ptr(), 0) != 0, "SymInitialize");
            let base = SymLoadModuleEx(h, std::ptr::null_mut(), image.as_ptr(), std::ptr::null(), 0x1000_0000, 0, std::ptr::null_mut(), 0);
            let mut info = symbol_info();
            assert!(SymFromName(h, name.as_ptr(), info.as_mut_ptr()) != 0, "no {func}");
            let addr = u64::from_le_bytes(info[56..64].try_into().unwrap());
            let mut frame = vec![0u8; 160];
            frame[0..8].copy_from_slice(&(addr + 16).to_le_bytes());
            SymSetContext(h, frame.as_mut_ptr(), std::ptr::null_mut());
            extern "system" fn ids(info: *const u8, _size: u32, user: *mut c_void) -> i32 {
                unsafe {
                    let out = &mut *(user as *mut Vec<(String, u32)>);
                    let ty = *(info.add(4) as *const u32);
                    let len = *(info.add(76) as *const u32) as usize;
                    out.push((String::from_utf8_lossy(std::slice::from_raw_parts(info.add(84), len)).into_owned(), ty));
                }
                1
            }
            let mut locals: Vec<(String, u32)> = Vec::new();
            SymEnumSymbols(h, 0, std::ptr::null(), ids, &mut locals as *mut _ as *mut c_void);
            let mut out = Vec::new();
            for (local, ty) in locals {
                let mut ptr_fields = Vec::new();
                let count = type_info(h, base, ty, 13).unwrap_or(0) as usize;
                if count > 0 {
                    let mut kids = vec![0u32; 2 + count];
                    kids[0] = count as u32;
                    if SymGetTypeInfo(h, base, ty, 7, kids.as_mut_ptr() as *mut c_void) != 0 {
                        for &k in &kids[2..] {
                            let field = type_name(h, base, k);
                            let Some(fty) = type_info(h, base, k, 4) else { continue };
                            if let Some(target) = type_info(h, base, fty as u32, 4) {
                                let size = type_info(h, base, target as u32, 2).unwrap_or(0);
                                ptr_fields.push((field, type_name(h, base, target as u32), size));
                            }
                        }
                    }
                }
                out.push((local, type_name(h, base, ty), ptr_fields));
            }
            SymCleanup(h);
            out
        }
    }

    /// A field as `dbghelp` reports it: its name, byte offset, and bit position and length.
    pub type FieldInfo = (String, u64, Option<(u64, u64)>);

    /// The fields of `func`'s local `local`, as `dbghelp` reports them: (name, byte offset,
    /// bit position and bit length for a bit field).
    pub fn fields_of(exe: &std::path::Path, func: &str, local: &str) -> Vec<FieldInfo> {
        static NEXT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0x7150);
        let h = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = CString::new(exe.parent().unwrap().to_str().unwrap()).unwrap();
        let image = CString::new(exe.to_str().unwrap()).unwrap();
        let name = CString::new(func).unwrap();
        unsafe {
            SymSetOptions(0x10 | 0x2);
            assert!(SymInitialize(h, dir.as_ptr(), 0) != 0, "SymInitialize");
            let base = SymLoadModuleEx(h, std::ptr::null_mut(), image.as_ptr(), std::ptr::null(), 0x1000_0000, 0, std::ptr::null_mut(), 0);
            let mut info = symbol_info();
            assert!(SymFromName(h, name.as_ptr(), info.as_mut_ptr()) != 0, "no {func}");
            let addr = u64::from_le_bytes(info[56..64].try_into().unwrap());
            let mut frame = vec![0u8; 160];
            frame[0..8].copy_from_slice(&(addr + 16).to_le_bytes());
            SymSetContext(h, frame.as_mut_ptr(), std::ptr::null_mut());
            extern "system" fn ids(info: *const u8, _size: u32, user: *mut c_void) -> i32 {
                unsafe {
                    let out = &mut *(user as *mut Vec<(String, u32)>);
                    let ty = *(info.add(4) as *const u32);
                    let len = *(info.add(76) as *const u32) as usize;
                    out.push((String::from_utf8_lossy(std::slice::from_raw_parts(info.add(84), len)).into_owned(), ty));
                }
                1
            }
            let mut locals: Vec<(String, u32)> = Vec::new();
            SymEnumSymbols(h, 0, std::ptr::null(), ids, &mut locals as *mut _ as *mut c_void);
            let mut out = Vec::new();
            if let Some(&(_, ty)) = locals.iter().find(|(n, _)| n == local) {
                let count = type_info(h, base, ty, 13).unwrap_or(0) as usize;
                let mut kids = vec![0u32; 2 + count];
                kids[0] = count as u32;
                if count > 0 && SymGetTypeInfo(h, base, ty, 7, kids.as_mut_ptr() as *mut c_void) != 0 {
                    for &k in &kids[2..] {
                        let offset = type_info(h, base, k, 10).unwrap_or(u64::MAX) & 0xFFFF_FFFF;
                        let bits = type_info(h, base, k, 14).map(|pos| (pos & 0xFFFF_FFFF, type_info(h, base, k, 2).unwrap_or(0)));
                        out.push((type_name(h, base, k), offset, bits));
                    }
                }
            }
            SymCleanup(h);
            out
        }
    }

    #[repr(C)]
    pub struct Line64 {
        size: u32,
        key: *mut c_void,
        line: u32,
        file: *const i8,
        address: u64,
    }

    /// One function as `dbghelp` reports it.
    pub struct Func {
        pub first_line: Option<(u32, String)>,
        /// (name, size in bytes)
        pub locals: Vec<(String, u32)>,
    }

    pub struct Report {
        pub pdb_loaded: bool,
        pub funcs: Vec<(String, Option<Func>)>,
    }

    extern "system" fn collect(info: *const u8, _size: u32, user: *mut c_void) -> i32 {
        unsafe {
            let out = &mut *(user as *mut Vec<(String, u32)>);
            let size = *(info.add(28) as *const u32);
            let len = *(info.add(76) as *const u32) as usize;
            let name = std::slice::from_raw_parts(info.add(84), len);
            out.push((String::from_utf8_lossy(name).into_owned(), size));
        }
        1
    }

    fn symbol_info() -> Vec<u8> {
        let mut info = vec![0u8; 88 + 512];
        info[0..4].copy_from_slice(&88u32.to_le_bytes());
        info[80..84].copy_from_slice(&511u32.to_le_bytes());
        info
    }

    pub fn read(exe: &std::path::Path, funcs: &[&str]) -> Report {
        // One process handle per call: dbghelp keys its state by it.
        static NEXT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0x5150);
        let h = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = CString::new(exe.parent().unwrap().to_str().unwrap()).unwrap();
        let image = CString::new(exe.to_str().unwrap()).unwrap();
        unsafe {
            SymSetOptions(0x10 | 0x2); // SYMOPT_LOAD_LINES | SYMOPT_DEFERRED_LOADS off
            assert!(SymInitialize(h, dir.as_ptr(), 0) != 0, "SymInitialize");
            let base = SymLoadModuleEx(h, std::ptr::null_mut(), image.as_ptr(), std::ptr::null(), 0x1000_0000, 0, std::ptr::null_mut(), 0);
            assert!(base != 0, "SymLoadModuleEx");
            let mut mi = vec![0u8; 0x690];
            mi[0..4].copy_from_slice(&(0x690u32).to_le_bytes());
            let pdb_loaded = SymGetModuleInfo64(h, base, mi.as_mut_ptr()) != 0
                // SymType, after the size, padding to 8, the base, and four u32s.
                && u32::from_le_bytes(mi[32..36].try_into().unwrap()) == 3; // SymPdb
            let mut out = Vec::new();
            for &f in funcs {
                let name = CString::new(f).unwrap();
                let mut info = symbol_info();
                if SymFromName(h, name.as_ptr(), info.as_mut_ptr()) == 0 {
                    out.push((f.to_string(), None));
                    continue;
                }
                let addr = u64::from_le_bytes(info[56..64].try_into().unwrap());
                let mut first_line = None;
                let mut at = addr;
                while at < addr + 256 {
                    let mut line = Line64 { size: std::mem::size_of::<Line64>() as u32, key: std::ptr::null_mut(), line: 0, file: std::ptr::null(), address: 0 };
                    let mut disp = 0u32;
                    if SymGetLineFromAddr64(h, at, &mut disp, &mut line) != 0 && disp == 0 {
                        let file = CStr::from_ptr(line.file).to_string_lossy().into_owned();
                        let short = file.rsplit(['\\', '/']).next().unwrap_or(&file).to_string();
                        first_line = Some((line.line, short));
                        break;
                    }
                    at += 1;
                }
                // IMAGEHLP_STACK_FRAME: the instruction the scope is read at comes first.
                let mut frame = vec![0u8; 160];
                frame[0..8].copy_from_slice(&at.to_le_bytes());
                SymSetContext(h, frame.as_mut_ptr(), std::ptr::null_mut());
                let mut locals: Vec<(String, u32)> = Vec::new();
                SymEnumSymbols(h, 0, std::ptr::null(), collect, &mut locals as *mut _ as *mut c_void);
                out.push((f.to_string(), Some(Func { first_line, locals })));
            }
            SymCleanup(h);
            Report { pdb_loaded, funcs: out }
        }
    }
}

#[test]
fn test_debug_builds_write_a_pdb_debuggers_read() {
    // Kept in Rust: it reads the PDB the compiler writes.
    let dir = std::env::temp_dir().join(format!("strata_m265_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("pdbprog.str");
    fs::write(
        &src,
        "use std.io\n\
         type P = { x: i64, y: f64 }\n\
         fn twice(x: i64) -> i64 {\n\
         \x20   var p = P { x: x, y: 2.5 }\n\
         \x20   let y = p.x * 2\n\
         \x20   return y\n\
         }\n\
         fn table(n: i64) -> i64 {\n\
         \x20   var rows: [4]i32 = [1, 2, 3, 4]\n\
         \x20   var name: str = \"strata\"\n\
         \x20   var flag: bool = n > 2\n\
         \x20   if flag {\n\
         \x20       return rows[1] as i64 + name.len\n\
         \x20   }\n\
         \x20   return 0\n\
         }\n\
         up fn main() -> i64 {\n\
         \x20   var a: i64 = 3\n\
         \x20   a = twice(a) + table(a)\n\
         \x20   io.println_i64(a)\n\
         \x20   return 0\n\
         }\n",
    )
    .unwrap();
    let exe = dir.join("pdbprog.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_strata"))
        .args(["build", src.to_str().unwrap(), "--debug", "-o", exe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(dir.join("pdbprog.pdb").exists(), "no .pdb beside the program");
    let run = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "14");

    let report = dbghelp::read(&exe, &["main", "twice", "table"]);
    let _ = fs::remove_dir_all(&dir);
    assert!(report.pdb_loaded, "dbghelp did not load the .pdb as one");
    let func = |n: &str| report.funcs.iter().find(|(f, _)| f == n).and_then(|(_, x)| x.as_ref()).unwrap_or_else(|| panic!("`{n}` not found"));
    assert_eq!(func("main").first_line, Some((18, "pdbprog.str".to_string())));
    assert_eq!(func("twice").first_line, Some((4, "pdbprog.str".to_string())));
    let locals = |n: &str| {
        let mut l = func(n).locals.clone();
        l.sort();
        l
    };
    assert_eq!(locals("twice"), [("p".to_string(), 16), ("x".to_string(), 8), ("y".to_string(), 8)]);
    assert_eq!(locals("table"), [("flag".to_string(), 1), ("n".to_string(), 8), ("name".to_string(), 16), ("rows".to_string(), 16)]);
    assert!(locals("main").iter().any(|(n, s)| n == "a" && *s == 8), "{:?}", locals("main"));
}

/// M377: a function that reaches its frame a few times keeps no register for it, and a debugger is
/// told where each local is from RSP; one that reaches it often keeps RBP.
#[test]
fn test_a_local_is_where_the_debugger_is_told_in_either_kind_of_frame() {
    // Kept in Rust: it reads the machine code the compiler writes.
    let source = "fn seen(p: *i64) -> i64 { return p.* }\n\
        var see: fn(*i64) -> i64 = seen\n\
        fn once(x: i64) -> i64 {\n    var few: i64 = 77\n    return see(&few)\n}\n\
        fn often(x: i64) -> i64 {\n    var many: i64 = 78\n    var t = x\n    t += see(&many)\n    t += see(&many)\n    t += see(&many)\n    t += see(&many)\n    t += see(&many)\n    return t\n}\n\
        var f: fn(i64) -> i64 = once\n\
        var g: fn(i64) -> i64 = often\n\
        up fn main() -> i64 { return f(1) + g(2) - 463 }\n";
    let dir = write_project("frames", &[("main.str", source)]);
    let out = strata::compile_source(&dir.join("main.str"), source, Some(std_dir()), true).expect("compile");
    let exe = dir.join("main.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    assert_eq!(Command::new(&exe).output().unwrap().status.code(), Some(78 * 5 + 2 + 77 - 463));
    let _ = fs::remove_dir_all(&dir);
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    for (name, local, value, by) in [("once", "few", 77, "rsp"), ("often", "many", 78, "rbp")] {
        let f = out.obj.fn_symbols.iter().find(|f| f.name.ends_with(&format!("_{name}"))).unwrap();
        let l = f.locals.iter().find(|l| l.name == local).unwrap_or_else(|| panic!("no `{local}` among the locals of `{name}`"));
        let body = function_disassembly(&text, name);
        let at = if l.offset < 0 { format!("- {}", -l.offset) } else { format!("+ {}", l.offset) };
        assert_eq!(l.from_rsp, by == "rsp", "{body}");
        assert!(body.contains(&format!("mov qword ptr [{by} {at}], {value}")), "`{local}` is told to be at {by} {at}:\n{body}");
        assert_eq!(body.contains("push rbp"), by == "rbp", "{body}");
    }
}

// ---------------------------------------------------------------- M267: kit bounded MPMC queue

// ---------------------------------------------------------------- BUGS 185: disasm reads atomics

#[test]
fn test_bug185_disasm_reads_every_atomic_instruction() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let dir = std::env::temp_dir().join(format!("strata_bug185_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("atomics.str");
    fs::write(
        &src,
        "use std.atomic\nvar X: i64 = 0\nvar B: u8 = 0\nvar W: i16 = 0\n\
         up fn main() -> i64 {\n\
         \x20   let _ = atomic.exchange(&X, 7, atomic.Order.SeqCst)\n\
         \x20   atomic.store(&B, 3 as u8, atomic.Order.SeqCst)\n\
         \x20   let _ = atomic.fetch_add(&W, 2 as i16, atomic.Order.Relaxed)\n\
         \x20   let _ = atomic.compare_exchange(&B, 3 as u8, 4 as u8, atomic.Order.SeqCst)\n\
         \x20   let _ = atomic.fetch_or(&W, 1 as i16, atomic.Order.Relaxed)\n\
         \x20   atomic.fence(atomic.Order.SeqCst)\n\
         \x20   atomic.spin_hint()\n\
         \x20   return atomic.load(&X, atomic.Order.Relaxed) + B as i64 + W as i64\n\
         }\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_strata")).args(["disasm", src.to_str().unwrap()]).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let main = &text[text.find("<main>:").expect("main")..];
    let main = &main[..main.find("\n\n").unwrap_or(main.len())];
    for want in ["xchg [rcx], rax", "xchg byte ptr [rcx], al", "lock xadd [rcx], ax", "lock cmpxchg byte ptr [rcx], dl", "lock cmpxchg [rcx], dx", "mfence", "pause"] {
        assert!(main.contains(want), "no `{want}` in:\n{main}");
    }
    // Read in step to its end: nothing the disassembler does not know.
    assert!(!main.contains("db 0x"), "{main}");
    assert!(main.trim_end().ends_with("ret"), "{main}");
}

// ---------------------------------------------------------------- BUGS 186: records of one name

#[test]
fn test_bug186_pdb_tells_apart_records_of_one_name() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    let dir = std::env::temp_dir().join(format!("strata_bug186_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("other.str"), "up type Node = { next: ?*Node, a: f64, b: f64 }\nup fn make() -> Node { return Node { next: null, a: 1.5, b: 2.5 } }\n").unwrap();
    let src = dir.join("m.str");
    fs::write(
        &src,
        "use other\ntype Node = { next: ?*Node, v: i64 }\n\
         up fn main() -> i64 {\n\
         \x20   var a = Node { next: null, v: 3 }\n\
         \x20   var o = other.make()\n\
         \x20   a.next = &a\n\
         \x20   o.next = &o\n\
         \x20   return a.v + o.a as i64\n\
         }\n",
    )
    .unwrap();
    let exe = dir.join("m.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_strata")).args(["build", src.to_str().unwrap(), "--debug", "-o", exe.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut locals = dbghelp::local_types(&exe, "main");
    let _ = fs::remove_dir_all(&dir);
    locals.sort();
    // Each `next` leads to its own module's `Node`, with its own size.
    assert_eq!(
        locals,
        [
            ("a".to_string(), "main.Node".to_string(), vec![("next".to_string(), "main.Node".to_string(), 16)]),
            ("o".to_string(), "other.Node".to_string(), vec![("next".to_string(), "other.Node".to_string(), 24)]),
        ]
    );
}

// ---------------------------------------------------------------- M268: right-sized tags

#[test]
fn test_tags_are_sized_to_their_variant_count() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, out) = compile_and_run_snippet(
        "m268_tags",
        r#"
use std.io
type Small = | A(u8) | B(u8) | C
type Dir = | N | E | S | W
type Holder = { d: Dir, b: u8 }
type Err = | Bad | Worse
type Big = | P(i64) | Q(f64, u8)
type Wide = | One(u16) | Two(u32)
let K: Dir = Dir.S
let SMALLS: [3]Small = [Small.B(4), Small.C, Small.A(250)]

fn pick(i: i64) -> Small {
    if i == 0 { return Small.A(7) }
    if i == 1 { return Small.B(9) }
    return Small.C
}
fn may(i: i64) -> u8 ! Err {
    if i < 0 { return err(Err.Worse) }
    return ok(i as u8)
}
fn twice(i: i64) -> u8 ! Err {
    let v = try may(i)
    return ok(v * 2)
}
fn val(s: Small) -> i64 {
    return match s { Small.A(x) => x as i64, Small.B(x) => 100 + x as i64, Small.C => -1 }
}
fn code(e: Err) -> u8 {
    return match e { Err.Bad => 1 as u8, Err.Worse => 2 as u8 }
}
up fn main() -> i64 {
    io.println_i64(sizeof(Small))
    io.println_i64(sizeof(Holder))
    io.println_i64(sizeof(Dir))
    io.println_i64(sizeof(u8 ! Err))
    io.println_i64(sizeof(i64 ! Err))
    io.println_i64(sizeof(Big))
    io.println_i64(sizeof(Wide))
    io.println_i64(alignof(Small))
    io.println_i64(val(pick(0)) + val(pick(1)) + val(pick(2)))
    let a = twice(5) catch { 0 as u8 }
    let b = twice(-1) catch |e| { code(e) }
    io.println_i64(a as i64 * 10 + b as i64)
    var arr: [5]Small = [Small.A(1), Small.B(2), Small.C, Small.A(4), Small.B(5)]
    var t: i64 = 0
    loop s in arr[0..5] { t += val(s) }
    io.println_i64(t)
    io.println_i64(match K { Dir.S => 1, _ => 0 })
    io.println_i64(val(SMALLS[0]) + val(SMALLS[1]) + val(SMALLS[2]))
    var h = Holder { d: Dir.W, b: 200 }
    h.b += 1
    io.println_i64(match h.d { Dir.W => h.b as i64, _ => 0 })
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    // Sizes: a union of bytes and a record holding a choice beside a byte take 2 bytes, not 16.
    assert_eq!(out.replace("\r\n", "\n"), "2\n2\n1\n2\n16\n24\n8\n1\n115\n102\n211\n1\n353\n201\n");
}

#[test]
fn test_tags_widen_past_256_variants() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Unions of 256 and of 300 variants: the first numbers its variants in a byte, the second
    // needs two. Checked when compiling, so the program is never written out.
    let mut src = String::from("type Byte =\n");
    for i in 0..256 {
        src += &format!("    | B{i}\n");
    }
    src += "type Many =\n";
    for i in 0..299 {
        src += &format!("    | V{i}\n");
    }
    src += "    | Last(u16)\n";
    src += "fn rank(m: Many) -> i64 {\n    return match m { Many.V0 => 0, Many.V298 => 298, Many.Last(x) => 1000 + x as i64, _ => -1 }\n}\n";
    src += "fn last_of(b: Byte) -> i64 {\n    return match b { Byte.B255 => 255, _ => -1 }\n}\n";
    src += "assert(sizeof(Byte) == 1)\n";
    src += "assert(sizeof(Many) == 4 && alignof(Many) == 2)\n";
    src += "assert(rank(Many.V298) == 298 && rank(Many.Last(7)) == 1007 && rank(Many.V5) == -1)\n";
    src += "assert(last_of(Byte.B255) == 255 && last_of(Byte.B0) == -1)\n";
    src += "up fn main() -> i64 { return rank(Many.Last(1)) }\n";
    let dir = std::env::temp_dir().join(format!("strata_m268_wide_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("wide.str");
    fs::write(&file, &src).unwrap();
    let out = compile_file(&file, Some(std_dir()));
    let _ = fs::remove_dir_all(&dir);
    let out = out.unwrap_or_else(|e| panic!("{e}"));
    assert!(!out.link.exe_bytes.is_empty());
}

// ---------------------------------------------------------------- M270: errdefer

#[test]
fn test_errdefer_runs_only_when_the_function_returns_an_error() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, out) = compile_and_run_snippet(
        "m270_errdefer",
        r#"
use std.io
type E = | Bad | Worse
var LOG: i64 = 0
fn note(d: i64) { LOG = LOG * 10 + d }

fn step(i: i64) -> i64 ! E {
    if i == 0 { return err(E.Bad) }
    return ok(i)
}
fn build(i: i64) -> i64 ! E {
    note(1)
    defer note(2)
    errdefer note(3)
    if i == 1 { return err(E.Worse) }
    let v = try step(i - 2)
    if i == 5 { return step(0) }
    if i == 6 { return step(6) }
    {
        errdefer note(9)
        note(4)
    }
    loop k in 0..2 {
        errdefer note(8)
        if k == 1 { break }
    }
    errdefer { note(5) }
    if i == 7 { return err(E.Bad) }
    return ok(v)
}
fn show(i: i64) {
    LOG = 0
    let r = build(i) catch { -1 }
    io.println_i64(r)
    io.println_i64(LOG)
}
up fn main() -> i64 {
    show(1)
    show(2)
    show(3)
    show(5)
    show(6)
    show(7)
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    // `return err` and `try` run the errdefer before the defer declared above it (132); a
    // success runs neither errdefer, and the inner block and loop drop theirs (142); an error
    // union from a call is told apart when it runs (132, then 12); a late error runs every
    // errdefer still in scope, latest first (14532).
    assert_eq!(out.replace("\r\n", "\n"), "-1\n132\n-1\n132\n1\n142\n-1\n132\n6\n12\n-1\n14532\n");
}

#[test]
fn test_errdefer_is_refused_where_no_error_is_returned() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    for (name, src, want) in [
        (
            "m270_no_error",
            "fn f() -> i64 {\n    errdefer f()\n    return 1\n}\nup fn main() -> i64 { return f() }\n",
            "`errdefer` runs when the function returns an error, and this one returns i64; use `defer`",
        ),
        (
            "m270_in_defer",
            "type E = | Bad\nfn f() -> i64 ! E {\n    defer { errdefer f() }\n    return ok(1)\n}\nup fn main() -> i64 { return 0 }\n",
            "`errdefer` cannot be inside a `defer` or `errdefer`",
        ),
    ] {
        let dir = write_project(name, &[("main.str", src)]);
        let err = compile_file(&dir.join("main.str"), Some(std_dir())).err().unwrap_or_else(|| panic!("{name} compiled"));
        let _ = fs::remove_dir_all(&dir);
        assert!(err.to_string().contains(want), "{name}: {err}");
    }
}

// ---------------------------------------------------------------- M271: panic and unreachable

#[test]
fn test_panic_and_unreachable_stop_with_the_file_and_line() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let program = |which: i64| {
        format!(
            "use std.io\ntype E = | Bad\ntype Dir = | N | S\nlet WHICH: i64 = {which}\n\
             fn kind(d: Dir) -> i64 {{\n    match d {{\n        Dir.N => {{ return 1 }}\n        Dir.S => {{ return 2 }}\n    }}\n    unreachable()\n}}\n\
             fn parse(i: i64) -> i64 ! E {{\n    if i < 0 {{ return err(E.Bad) }}\n    return ok(i)\n}}\n\
             fn must(i: i64) -> i64 {{\n    let v = parse(i) catch {{ panic(\"parse failed\") }}\n    return v\n}}\n\
             fn pick(i: i64, what: str) -> i64 {{\n    if i == 3 {{ panic(what) }}\n    return i\n}}\n\
             fn odd(n: i64) -> i64 {{\n    if n % 2 == 1 {{ return 1 }}\n    if n % 2 == 0 {{ return 0 }}\n    unreachable()\n}}\n\
             up fn main() -> i64 {{\n    io.println_i64(kind(Dir.S) + must(4) + pick(5, \"no\") + odd(3))\n\
             \x20   if WHICH == 2 {{ let _ = must(-1) }}\n\
             \x20   if WHICH == 3 {{ let _ = pick(3, \"three is not allowed\") }}\n\
             \x20   if WHICH == 4 {{ let _ = odd(-3) }}\n\
             \x20   return 0\n}}\n"
        )
    };
    let bin = env!("CARGO_BIN_EXE_strata");
    for (which, want_err) in [
        (1, ""),
        (2, "panic at main.str:17: parse failed\n"),
        (3, "panic at main.str:21: three is not allowed\n"),
        // -3 % 2 is -1: neither test holds, and the path marked as never running runs.
        (4, "unreachable code reached at main.str:27\n"),
    ] {
        for debug in [false, true] {
            let dir = write_project(&format!("m271_{which}_{debug}"), &[("main.str", &program(which))]);
            let mut args = vec!["run".to_string(), dir.join("main.str").to_string_lossy().into_owned()];
            if debug {
                args.push("--debug".into());
            }
            let out = Command::new(bin).args(&args).output().unwrap();
            let _ = fs::remove_dir_all(&dir);
            let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
            let stderr = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
            assert!(stdout.ends_with("12\n"), "{which} {debug}: {stdout}{stderr}");
            // A `--debug` stop writes the stack after its message (BUG 241 had left it out here).
            let (message, stack) = match stderr.split_once("the stack, innermost first:\n") {
                Some((message, stack)) => (message, Some(stack)),
                None => (stderr.as_str(), None),
            };
            assert!(message.ends_with(want_err), "{which} {debug}: {stderr}");
            assert_eq!(stack.is_some(), debug && !want_err.is_empty(), "{which} {debug}: {stderr}");
            if let Some(stack) = stack {
                assert!(stack.contains("    main.str:"), "{which}: {stderr}");
            }
            assert_eq!(out.status.code(), Some(if want_err.is_empty() { 0 } else { 1 }), "{which} {debug}: {stderr}");
        }
    }
}

#[test]
fn test_panic_when_compiling_and_misused() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    for (name, src, want) in [
        (
            "m271_const",
            "fn check(n: i64) -> i64 {\n    if n > 3 { panic(\"too big\") }\n    return n\n}\nlet A: i64 = check(2)\nlet B: i64 = check(9)\nup fn main() -> i64 { return A + B }\n",
            "`B` -> check (line 2): too big",
        ),
        (
            "m271_value",
            "up fn main() -> i64 {\n    let x = panic(\"v\")\n    return 0\n}\n",
            "`panic` stops the program and gives no value; write it as a statement of its own",
        ),
        ("m271_not_str", "up fn main() -> i64 {\n    panic(5)\n}\n", "`panic` takes a str message, found i64"),
        ("m271_unreachable_msg", "up fn main() -> i64 {\n    unreachable(5)\n}\n", "`unreachable` takes no message"),
    ] {
        let dir = write_project(name, &[("main.str", src)]);
        let err = compile_file(&dir.join("main.str"), Some(std_dir())).err().unwrap_or_else(|| panic!("{name} compiled"));
        let _ = fs::remove_dir_all(&dir);
        assert!(err.to_string().contains(want), "{name}: {err}");
    }
}

// ---------------------------------------------------------------- M272: static interface tables

const M272_SHAPES: &str = r#"use std.io
type Shape = interface {
    fn area() -> i64
    fn sides() -> i64
}
type Sq = { s: i64 }
fn Sq.area(self: *Sq) -> i64 { return self.s * self.s }
fn Sq.sides(self: *Sq) -> i64 { return 4 }
type Tri = { b: i64, h: i64 }
fn Tri.area(self: *Tri) -> i64 { return self.b * self.h / 2 }
fn Tri.sides(self: *Tri) -> i64 { return 3 }
fn total(shapes: []Shape) -> i64 {
    var t: i64 = 0
    loop s in shapes { t += s.area() * 10 + s.sides() }
    return t
}
fn local_known() -> i64 {
    var q = Sq { s: 5 }
    let sh: Shape = &q
    return sh.area()
}
fn ct() -> i64 {
    var t = Tri { b: 4, h: 6 }
    let sh: Shape = &t
    return sh.area() + sh.sides()
}
let CT: i64 = ct()
up fn main() -> i64 {
    var a = Sq { s: 3 }
    var b = Tri { b: 4, h: 5 }
    var arr: [2]Shape = [&a, &b]
    io.println_i64(total(arr[0..2]))
    io.println_i64(local_known())
    io.println_i64(CT)
    return 0
}
"#;

#[test]
fn test_the_compiler_works_out_which_functions_are_pure() {
    // Kept in Rust: it reads what the optimizer found of each function.
    // Each is called through a `var`, so that none is written into `main` and lost.
    let one = "sqrt exp ln sin cos tan trunc floor ceil round abs atan asin acos sinh cosh tanh asinh acosh atanh exp2 expm1 log2 log10 log1p cbrt \
        fast_sin fast_cos fast_tan fast_atan";
    let two = "pow atan2 hypot fmod min max copysign";
    let (mut src, mut calls) = (String::from("use std.io\nuse std.math\n"), String::new());
    for (names, params, args) in [(one, "f64", "1.0"), (two, "f64, f64", "1.0, 2.0"), ("fma", "f64, f64, f64", "1.0, 2.0, 3.0")] {
        for name in names.split_whitespace() {
            src += &format!("var v_{name}: fn({params}) -> f64 = math.{name}\n");
            calls += &format!("    t += v_{name}({args})\n");
        }
    }
    // A pair is given in memory of the caller's, and a helper may be handed memory of one's own.
    let kept = "fn pair(x: f64) -> (f64, f64) {\n    return (x + 1.0, x * 2.0)\n}\n\
        fn fill(a: []i64) {\n    loop i in 0..a.len { a[i] = i }\n}\n\
        fn with_own(n: i64) -> i64 {\n    var a: [9]i64 = [0; 9]\n    fill(a[0..9])\n    return a[n & 7]\n}\n";
    // Each of these does or asks something besides.
    let not = "var seen = 0\nfn counts(n: i64) -> i64 {\n    seen += 1\n    return n\n}\n\
        fn asks(n: i64) -> i64 {\n    return seen + n\n}\n\
        fn stops(n: i64) -> i64 {\n    return 100 / n\n}\n\
        fn reads(p: *i64) -> i64 {\n    return p.*\n}\n\
        fn calls(n: i64) -> i64 {\n    if n == 0 { return 0 }\n    loop i in 0..n { counts(i) }\n    return n\n}\n";
    src += kept;
    src += not;
    src += "var p0: fn(f64) -> (f64, f64) = pair\nvar p1: fn(i64) -> i64 = with_own\nvar p2: fn(i64) -> i64 = counts\nvar p3: fn(i64) -> i64 = asks\n\
        var p4: fn(i64) -> i64 = stops\nvar p5: fn(*i64) -> i64 = reads\nvar p6: fn(i64) -> i64 = calls\n";
    src += &format!("fn main() {{\n    var t = 0.0\n{calls}    let (a, b) = p0(t)\n    var n = p1(3) + p2(1) + p3(1) + p4(1) + p6(2)\n    io.println_i64(p5(&n) + (a + b) as i64)\n}}\n");
    let dir = write_project("pure", &[("main.str", &src)]);
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let dump = out.ir.dump();
    let pure = |name: &str| {
        // A generic function's instance is named for it, with `_mono` and a number after.
        let named = |n: &str| n == name || n.strip_prefix(name).is_some_and(|rest| rest.starts_with("_mono"));
        let f = out.ir.functions.iter().find(|f| f.name.split_once('_').is_some_and(|(_, n)| named(n))).unwrap_or_else(|| panic!("no {name}"));
        // `strata ir` says so too.
        assert_eq!(dump.lines().any(|l| l.starts_with(&format!("fn {}(", f.name)) && l.ends_with(" pure {")), f.pure_fn, "{name}");
        f.pure_fn
    };
    for name in one.split_whitespace().chain(two.split_whitespace()).chain(["fma", "pair", "with_own"]) {
        assert!(pure(name), "{name} is not found to be pure");
    }
    for name in ["counts", "asks", "stops", "reads", "calls"] {
        assert!(!pure(name), "{name} is taken to be pure");
    }
}

#[test]
fn test_interface_tables_are_read_only_data_and_known_methods_are_called_directly() {
    // Kept in Rust: it reads the machine code or the executable the compiler writes.
    let dir = write_project("m272_tables", &[("main.str", M272_SHAPES)]);
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let exe = dir.join("main.exe");
    fs::write(&exe, &out.link.exe_bytes).unwrap();
    let run = Command::new(&exe).output().expect("run");
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), "197\n25\n15\n");
    // Each table is read-only data the linker fills in, so making an interface value takes
    // the table's address and stores no method's address.
    assert!(out.obj.globals.iter().filter(|g| g.name.starts_with("__vtable")).all(|g| g.read_only && !g.init_fns.is_empty()));
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    let main = function_disassembly(&text, "main");
    assert!(main.contains("__vtable"), "{main}");
    for method in ["Sq__area>", "Sq__sides>", "Tri__area>", "Tri__sides>"] {
        assert!(!main.lines().any(|l| l.contains("lea ") && l.contains(method)), "a method's address is taken:\n{main}");
    }
    // Where the value's implementation is known, its method is too: it is written in where the call
    // was, and nothing is called through the table.
    assert!(!main.contains("Sq__area>") && !main.contains("call r") && !main.contains("call ["), "{main}");
    // The same through an object and `strata link`.
    let bin = env!("CARGO_BIN_EXE_strata");
    let obj = dir.join("main.obj");
    let linked = dir.join("linked.exe");
    let b = Command::new(bin).args(["build", dir.join("main.str").to_str().unwrap(), "--obj", "-o", obj.to_str().unwrap()]).output().unwrap();
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    let l = Command::new(bin).args(["link", obj.to_str().unwrap(), "-o", linked.to_str().unwrap()]).output().unwrap();
    assert!(l.status.success(), "{}", String::from_utf8_lossy(&l.stderr));
    let run = Command::new(&linked).output().expect("run linked");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), "197\n25\n15\n");
}


// ---------------------------------------------------------------- M276/M277: optional values

#[test]
fn test_optional_values_hold_a_value_or_null() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // `?T` for any `T`: a `T` is accepted where a `?T` is expected, `null` is its empty value,
    // `== null` asks which, a check narrows it to `T`, and `match` takes it apart. `?*T` is the
    // pointer itself; any other `?T` is the value and a flag; `??T` keeps its levels apart.
    let (code, out) = compile_and_run_snippet(
        "optional_basics",
        r#"
use std.io

type Pt = { x: i64, y: i64 }
type Node = { v: i64, next: ?*Node }

fn half(n: i64) -> ?i64 {
    if n % 2 != 0 { return null }
    return n / 2
}

fn pt(present: bool) -> ?Pt {
    if !present { return null }
    return Pt { x: 3, y: 4 }
}

fn name(i: i64) -> ?str {
    if i == 0 { return "zero" }
    return null
}

fn sum(head: ?*Node) -> i64 {
    var total: i64 = 0
    var n = head
    loop n != null {
        total += n.v
        n = n.next
    }
    return total
}

fn level(x: ??i64) -> i64 {
    if x == null { return 0 }
    let inner = x
    if inner == null { return 1 }
    return inner
}

up fn main() -> i64 {
    let h = half(10)
    if h == null { return 1 }
    io.print_i64(h)
    io.print(" ")
    let p = pt(true)
    if p != null { io.print_i64(p.x + p.y) }
    if pt(false) == null { io.print(" nopt") }
    let s = name(0)
    io.print(" ")
    io.print(match s {
        null => "none"
        v => v
    })
    var c = Node { v: 3, next: null }
    var b = Node { v: 2, next: &c }
    var a = Node { v: 1, next: &b }
    io.print(" ")
    io.print_i64(sum(&a))
    let none: ??i64 = null
    let inner: ?i64 = null
    let empty: ??i64 = inner
    let full: ??i64 = 7
    io.print(" ")
    io.print_i64(level(none) * 100 + level(empty) * 10 + level(full))
    io.print(" ")
    io.print_i64(sizeof(?*Node) as i64)
    io.print(" ")
    io.println_i64(sizeof(?i64) as i64)
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.replace("\r\n", "\n"), "5 7 nopt zero 6 17 8 16\n");
}

#[test]
fn test_pointers_are_never_null() {
    // Kept in Rust: what the compiler says about a program it refuses.
    // `*T` and function types always point at something; `?*T` and `?fn` may not, and only a
    // check, a `match` or narrowing makes one a `*T`.
    for (name, body, expected) in [
        ("null_to_ptr", "    let p: *i64 = null\n", "`null` is not a `*i64`, which always points at something; one that may be absent is `?*i64`"),
        ("null_alone", "    let p = null\n", "`null` here has no `?T` to be the empty value of"),
        ("ptr_vs_null", "    var x: i64 = 1\n    let p = &x\n    if p == null { return 1 }\n", "a `*i64` is never null; one that may be is a `?*i64`"),
        ("deref_unchecked", "    var x: i64 = 1\n    let p: ?*i64 = &x\n    let v = p.*\n", "`p` is a `?*i64`, which may be null; check it first"),
        ("index_unchecked", "    var xs: [2]i64 = [1, 2]\n    let p: ?*i64 = &xs[0]\n    let v = p[1]\n", "`p` is a `?*i64`, which may be null"),
        ("opt_to_ptr_cast", "    var x: i64 = 1\n    let p: ?*i64 = &x\n    let q = p as *u8\n", "`p` is a `?*i64`, which may be null"),
        ("call_unchecked", "    let f: ?fn() -> i64 = null\n    let v = f()\n", "`f` is a `?fn() -> i64`, which may be null"),
        ("opt_compare", "    let a: ?i64 = 3\n    if a == 3 { return 1 }\n", "cannot compare values of type ?i64; compare it with `null`, then compare the value it holds"),
        ("checked_already", "    let a: ?i64 = 3\n    if a == null { return 1 }\n    if a != null { return 2 }\n", "`a` was checked already: it holds a value here, so it is never null"),
    ] {
        let code = format!("up fn main() -> i64 {{\n{body}    return 0\n}}\n");
        let msg = check_snippet_error(name, &code);
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    // A foreign function takes only pointers that can be null.
    let msg = check_snippet_error(
        "foreign_opt",
        "extern \"kernel32.dll\" fn Sleep(ms: ?u32)\nup fn main() -> i64 { return 0 }\n",
    );
    assert!(msg.contains("?u32"), "{msg}");
}

#[test]
fn test_narrowing_follows_checks_and_ends_with_assignments() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A check narrows a local, a parameter or a module `let` until it is assigned or its address
    // is taken: after an early exit, inside the branch, across `&&` and `||`, in a loop's
    // condition, after `assert`, and where every branch of an `if` leaves it checked.
    let (code, out) = compile_and_run_snippet(
        "narrowing",
        r#"
use std.io

type Box = { v: ?*i64 }

var G: i64 = 40

fn opt(n: i64) -> ?*i64 {
    if n < 0 { return null }
    return &G
}

fn early(p: ?*i64) -> i64 {
    if p == null { return -1 }
    return p.*
}

fn both(p: ?*i64, q: ?*i64) -> i64 {
    if p != null && q != null { return p.* + q.* }
    if p == null || q == null { return 0 }
    return 99
}

fn joined(n: i64) -> i64 {
    var p = opt(n)
    if p == null {
        p = &G
        if p == null { return 0 }
    }
    return p.*
}

fn asserted(n: i64) -> i64 {
    let p = opt(n)
    assert(p != null)
    return p.* + 1
}

fn field(b: Box) -> i64 {
    // A field is copied to a local before it is checked.
    let v = b.v
    if v == null { return 0 }
    return v.*
}

up fn main() -> i64 {
    io.print_i64(early(opt(1)) + early(opt(-1)))
    io.print(" ")
    io.print_i64(both(opt(1), opt(2)) + both(opt(1), null))
    io.print(" ")
    io.print_i64(joined(-5))
    io.print(" ")
    io.print_i64(asserted(1))
    io.print(" ")
    io.println_i64(field(Box { v: &G }) + field(Box { v: null }))
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.replace("\r\n", "\n"), "39 80 40 41 40\n");
    for (name, body, expected) in [
        ("assignment_ends", "    var x: i64 = 1\n    var p: ?*i64 = &x\n    if p == null { return 1 }\n    p = null\n    return p.*\n", "`p` is a `?*i64`, which may be null"),
        ("address_ends", "    var x: i64 = 1\n    var p: ?*i64 = &x\n    let pp = &p\n    if p == null { return 1 }\n    return p.*\n", "`p` is a `?*i64`, which may be null"),
        ("loop_assigns", "    var x: i64 = 1\n    var p: ?*i64 = &x\n    if p == null { return 1 }\n    loop i in 0..3 {\n        let v = p.*\n        p = null\n    }\n", "`p` is a `?*i64`, which may be null"),
    ] {
        let code = format!("up fn main() -> i64 {{\n{body}    return 0\n}}\n");
        let msg = check_snippet_error(name, &code);
        assert!(msg.contains(expected), "{name}: {msg}");
    }
}

#[test]
fn test_optional_pointers_compare_catch_and_change_atomically() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A `*T` compares with a `?*T`; a `catch` where a `?*T` is expected may yield null; an
    // optional result inside an error union (`?T ! E`) keeps "missing" apart from "failed"; and
    // the atomic operations hold a `?*T` like a pointer.
    let (code, out) = compile_and_run_snippet(
        "optional_pointers",
        r#"
use std.io
use std.atomic

type Err = | Bad

var G: i64 = 5

fn get(n: i64) -> *i64 ! Err {
    if n < 0 { return err(Err.Bad) }
    return ok(&G)
}

fn look(n: i64) -> ?i64 ! Err {
    if n < 0 { return err(Err.Bad) }
    if n == 0 { return ok(null) }
    return ok(n * 2)
}

up fn main() -> i64 {
    let p = &G
    let q: ?*i64 = &G
    let r: ?*i64 = null
    io.print(if p == q && p != r { "eq" } else { "ne" })
    let got: ?*i64 = get(-1) catch null
    io.print(if got == null { " caught" } else { " value" })
    let a = look(3) catch { return 1 }
    let b = look(0) catch { return 2 }
    let c = look(-1) catch { return 3 }
    return 9
}
"#,
    );
    assert_eq!(code, 3, "{out}");
    assert_eq!(out.replace("\r\n", "\n"), "eq caught");
    let (code, out) = compile_and_run_snippet(
        "optional_atomics",
        r#"
use std.atomic

up fn main() -> i64 {
    var b: u8 = 1
    var p: ?*u8 = null
    let old = atomic.exchange(&p, &b, atomic.Order.SeqCst)
    if old != null { return 1 }
    if p != &b { return 2 }
    let seen = atomic.load(&p, atomic.Order.Acquire)
    if seen == null { return 3 }
    let swapped = atomic.compare_exchange(&p, &b, null, atomic.Order.SeqCst)
    if swapped == null || p != null { return 4 }
    return 0
}
"#,
    );
    assert_eq!(code, 0, "{out}");
}

#[test]
fn test_constants_keep_null_and_empty_pointers() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A module-level value worked out when compiling may hold a null pointer or an empty
    // collection's aligned one, but never an address into compile-time memory, optional or not
    // (BUGS.md 187).
    let (code, out) = compile_and_run_snippet(
        "constant_empty_pointers",
        "use std.vec\nuse std.mem\ntype Ring = { slots: ^i64, used: i64 }\nfn empty_ring() -> Ring { return Ring { slots: alignof(i64) as ^i64, used: 0 } }\nvar S: []i64 = mem.view[i64](null, 0)\nvar R: Ring = empty_ring()\nup fn main() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(4)\n    v.push(5)\n    if R.slots as u64 != alignof(i64) as u64 { return 1 }\n    R = Ring { slots: v.ptr, used: v.len }\n    return R.slots[0] - 2 + v.ptr[1] + S.len + R.used - 2\n}\n",
    );
    assert_eq!(code, 7, "{out}");
    let msg = check_snippet_error(
        "constant_optional_address",
        "fn first() -> ?^u8 { return \"abc\".ptr }\nlet P: ?^u8 = first()\nup fn main() -> i64 { return 0 }\n",
    );
    assert!(msg.contains("an address into compile-time memory"), "{msg}");
}

#[test]
fn test_empty_views_free_and_grow_safely() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // `mem.view` of nothing is an empty slice whose pointer is only aligned (never an
    // allocation): freeing it does nothing, and growing it allocates.
    let (code, out) = compile_and_run_snippet(
        "empty_views",
        "use std.mem\nup fn main() -> i64 {\n    let none: ?^i64 = null\n    let empty = mem.view(none, 0)\n    if empty.len != 0 { return 1 }\n    mem.heap_free(empty.ptr as ^u8)\n    let grown = mem.heap_realloc(empty.ptr as ^u8, 64) as ^i64\n    grown[7] = 7\n    let v = grown[7]\n    mem.heap_free(grown as ^u8)\n    return v\n}\n",
    );
    assert_eq!(code, 7, "{out}");
}

// ---------------------------------------------------------------- M278: escape check through values

#[test]
fn test_escape_check_follows_values() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A pointer, view or collection may not leave the function that owns what it points into,
    // however it is carried: through a `let`, a record, an interface value or a call, or into
    // a global or a caller's memory. Memory a local owns counts too: a local arena's, or a
    // local collection's buffer, seen through a view.
    let local = "referencing local variable 'x' (would dangle after function returns)";
    for (name, src, expected) in [
        ("through_let", "fn f() -> *i64 {\n    var x: i64 = 1\n    let p = &x\n    let q = p\n    return q\n}\nup fn main() -> i64 { return f().* }\n", local),
        ("in_record", "type S = { n: i64, p: *i64 }\nfn f() -> S {\n    var x: i64 = 1\n    return S { n: 2, p: &x }\n}\nup fn main() -> i64 { return f().p.* }\n", local),
        ("through_call", "fn same(p: *i64) -> *i64 { return p }\nfn f() -> *i64 {\n    var x: i64 = 1\n    return same(&x)\n}\nup fn main() -> i64 { return f().* }\n", local),
        ("in_interface", "type Get = interface {\n    fn get(self) -> i64\n}\ntype Box = { v: i64 }\nfn Box.get(self: *Box) -> i64 { return self.v }\nfn f() -> Get {\n    var x = Box { v: 3 }\n    let g: Get = &x\n    return g\n}\nup fn main() -> i64 { return f().get() }\n", "local variable 'x'"),
        ("array_view", "fn f() -> []i64 {\n    var x: [3]i64 = [1, 2, 3]\n    let s = x[0..2]\n    return s\n}\nup fn main() -> i64 { return f().len }\n", local),
        ("to_global", "var G: ?*i64 = null\nfn f() {\n    var x: i64 = 1\n    G = &x\n}\nup fn main() -> i64 {\n    f()\n    return 0\n}\n", "cannot store a pointer to local variable 'x' in a global"),
        ("to_caller", "fn f(out: *(*i64)) {\n    var x: i64 = 1\n    out.* = &x\n}\nup fn main() -> i64 {\n    var y: i64 = 0\n    var q = &y\n    f(&q)\n    return q.*\n}\n", "where the caller can reach it through a parameter"),
        ("local_arena", "use std.mem\nfn f() -> ^u8 {\n    var x = mem.Arena.pages(64)\n    return mem.alloc_bytes(&x, 8)\n}\nup fn main() -> i64 { return f()[0] as i64 }\n", "memory owned by local 'x'"),
        // An arena takes its blocks inside later calls: the local comes to own them there.
        ("local_arena_filled", "use std.mem\nfn f() -> ?^u8 {\n    var x = mem.Arena.pages(64)\n    return x.alloc(8, 8)\n}\nup fn main() -> i64 { return 0 }\n", "memory owned by local 'x'"),
        ("collection_view", "use std.vec\nuse std.mem\nfn f() -> []i64 {\n    var x = vec.Vec.new[i64](&mem.heap)\n    x.push(1)\n    return x.slice()\n}\nup fn main() -> i64 { return f().len }\n", "memory owned by local 'x'"),
    ] {
        let msg = check_snippet_error(name, src);
        assert!(msg.contains(expected), "{name}: {msg}");
    }
    // What does not escape: views of a parameter, fresh memory, a collection itself, a
    // pointer kept as a number, and a record whose other field holds a view.
    let (code, out) = compile_and_run_snippet(
        "escape_allowed",
        r#"
use std.mem
use std.vec

type Holder = { view: []i64, total: i64 }

fn first(s: []i64) -> *i64 { return &s[0] }
fn tail(s: str) -> str { return s[1..s.len] }
fn fresh() -> *i64 {
    let p = mem.heap_alloc(8) as *i64
    p.* = 5
    return p
}
fn build() -> vec.Vec[i64] {
    var v = vec.Vec.new[i64](&mem.heap)
    v.push(7)
    return v
}
fn sum_kept() -> i64 {
    var xs: [2]i64 = [1, 2]
    let h = Holder { view: xs[0..2], total: 3 }
    return h.total
}

up fn main() -> i64 {
    var xs: [2]i64 = [4, 5]
    let v = build()
    let n = first(xs[0..2]).* + tail("ab").len + fresh().* + v.ptr[0] + sum_kept()
    return n
}
"#,
    );
    assert_eq!(code, 4 + 1 + 5 + 7 + 3, "{out}");
}

// ---------------------------------------------------------------- M280: iteration protocol

#[test]
fn test_loop_over_an_iterator_is_its_expansion() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // `loop x in E` takes an iterator, a value whose `next` gives a `?T`: a
    // temporary is held by the loop, a variable is advanced in place so a second loop goes on
    // where the first stopped, `loop i, x` counts the steps, `continue`, `break` and labels work
    // as for any loop, and a `std.iter.Iterator[T]` value works through its interface.
    let (code, out) = compile_and_run_snippet("iterator_loops", r#"use std.io
use std.iter

type Count = { n: i64, limit: i64 }
fn Count.next(self: *Count) -> ?i64 {
    if self.n >= self.limit { return null }
    self.n += 1
    return self.n
}
fn upto(limit: i64) -> Count { return Count { n: 0, limit: limit } }

fn total(it: iter.Iterator[i64]) -> i64 {
    var s: i64 = 0
    loop v in it { s += v }
    return s
}

up fn main() -> i64 {
    var sum: i64 = 0
    loop x in upto(4) { sum += x }                  // a temporary: 1+2+3+4
    io.print_i64(sum)
    var c = upto(10)
    loop x in c {                                   // in place: stops at 3
        if x == 3 { break }
    }
    var rest: i64 = 0
    loop x in c { rest += x }                       // goes on: 4..10
    io.print(" ")
    io.print_i64(rest)
    var odd: i64 = 0
    loop i, x in upto(6) {
        if x % 2 == 0 { continue }
        odd += i * 100 + x
    }
    io.print(" ")
    io.print_i64(odd)
    var d = upto(5)
    io.print(" ")
    io.print_i64(total(&d))
    var hits: i64 = 0
    'outer: loop a in upto(3) {
        loop b in upto(3) {
            if a * b == 4 { break 'outer }
            hits += 1
        }
    }
    io.print(" ")
    io.println_i64(hits)
    return 0
}
"#);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.replace("\r\n", "\n"), "10 49 609 15 4\n");
    // Anything else after `in` is refused, saying what it needs.
    let msg = check_snippet_error(
        "not_an_iterator",
        "use std.vec\nuse std.mem\nup fn main() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    loop x in v { }\n    return 0\n}\n",
    );
    assert!(msg.contains("cannot loop over `Vec[i64]`: it is not a slice, a range or an `Iterator` (it needs `fn next(self) -> ?T`)"), "{msg}");
    let msg = check_snippet_error(
        "next_not_optional",
        "type C = { n: i64 }\nfn C.next(self: *C) -> i64 { return 0 }\nup fn main() -> i64 {\n    var c = C { n: 0 }\n    loop x in c { }\n    return 0\n}\n",
    );
    assert!(msg.contains("it needs `fn next(self) -> ?T`"), "{msg}");
}

// ---------------------------------------------------------------- M281: allocators

#[test]
fn test_allocators_meet_the_contract() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // The `Allocator` contract on every std allocator: alignment honoured (above 16 bytes on the
    // heap too), bad alignments and impossible sizes refused rather than wrapped round, the
    // arena growing in blocks without moving what it gave, the last allocation resized in place
    // and given back by `free`, `reset` keeping a block, a fixed arena never passing its
    // buffer, and `alloc_zeroed` zeroing.
    let src = r#"use std.io
use std.mem

fn aligned(p: ?^u8, align: u64) -> bool {
    return p != null && (p as u64) % align == 0
}

// Fill, check and free a block through any allocator.
fn round_trip(a: mem.Allocator, size: u64, align: u64) -> bool {
    let p = a.alloc(size, align)
    if p == null || !aligned(p, align) { return false }
    loop i in 0..size as i64 { p[i] = (i & 0xff) as u8 }
    var same = true
    loop i in 0..size as i64 { same = same && p[i] == (i & 0xff) as u8 }
    a.free(p, size, align)
    return same
}

up fn main() -> i64 {
    var heap = mem.HeapAllocator.new()
    var pages = mem.PageAllocator.new()
    var local = mem.LocalAllocator.new()
    var cotask = mem.CoTaskAllocator.new()
    var arena = mem.Arena.new(&heap)
    defer arena.destroy()
    var buf: [256]u8 = [0; 256]
    var fixed = mem.FixedArena.new(buf[0..256])

    // Every allocator meets the contract, alignment included.
    var all = round_trip(&heap, 100, 8) && round_trip(&heap, 100, 64) && round_trip(&heap, 5000, 4096)
    all = all && round_trip(&pages, 10000, 4096) && round_trip(&local, 40, 8) && round_trip(&cotask, 40, 16)
    all = all && round_trip(&arena, 100, 32) && round_trip(&fixed, 30, 16)
    io.print(if all { "contract" } else { "BROKEN" })

    // A bad alignment or an impossible size is refused, never wrapped round.
    let bad = heap.alloc(8, 3) == null && heap.alloc(0xfffffffffffffff0, 64) == null &&
        arena.alloc(8, 0) == null && arena.alloc(8, 1 << 63) == null && fixed.alloc(8, 6) == null &&
        pages.alloc(8, 1 << 20) == null
    io.print(if bad { " refused" } else { " ACCEPTED" })

    // The arena grows block by block; earlier allocations stay put.
    let first = arena.alloc(16, 8)
    if first == null { return 1 }
    first[0] = 7
    var grew = true
    loop i in 0..100 {
        grew = grew && aligned(arena.alloc(1000, 16), 16)
    }
    io.print(if grew && first[0] == 7 { " grows" } else { " STUCK" })

    // The last allocation resizes in place and is given back by `free`; others only shrink.
    let x = arena.alloc(64, 8)
    let y = arena.alloc(64, 8)
    if x == null || y == null { return 2 }
    let r = arena.resize(y, 64, 200, 8) && !arena.resize(x, 64, 128, 8) && arena.resize(x, 64, 32, 8)
    arena.free(y, 200, 8)
    let z = arena.alloc(8, 8)
    io.print(if r && z == y { " resizes" } else { " NO-RESIZE" })

    // `reset` keeps the newest block: the next allocation reuses it.
    arena.reset()
    let again = arena.alloc(8, 8)
    io.print(if again != null { " resets" } else { " LOST" })

    // A fixed arena never grows past its buffer.
    fixed.reset()
    let f1 = fixed.alloc(200, 8)
    let f2 = fixed.alloc(100, 8)
    if f1 == null { return 3 }
    fixed.free(f1, 200, 8)
    let f3 = fixed.alloc(250, 8)
    io.print(if f2 == null && f3 == f1 { " fixed" } else { " OVERFLOW" })

    // `alloc_zeroed` zeroes; a growing arena of pages comes from `arena_new`.
    let zp = mem.alloc_zeroed(&heap, 64, 16)
    if zp == null { return 4 }
    var zero = true
    loop i in 0..64 { zero = zero && zp[i] == 0 }
    heap.free(zp, 64, 16)
    var big = mem.Arena.pages(4096)
    let lots = mem.alloc_bytes(&big, 1 << 20)
    lots[(1 << 20) - 1] = 1
    big.destroy()
    io.println(if zero { " zeroed" } else { " DIRTY" })
    return 0
}
"#;
    assert_eq!(std_regress_both("allocators", src), "contract refused grows resizes resets fixed zeroed\n");
}

// ---------------------------------------------------------------- M282: collections on stored allocators

// ---------------------------------------------------------------- M263: thread-local variables

#[test]
fn test_threadlocal_vars_give_each_thread_its_own_copy() {
    // Kept in Rust: it checks the formatter on source text.
    // Each thread starts from the initializer, a string's address included, whatever the
    // others did; the main thread's copy is untouched; `&` takes this thread's copy.
    let src = r#"use std.io
use std.sync

threadlocal var COUNT: i64 = 100
threadlocal var NAME: str = "main"
var SHARED: i64 = 0

type Job = { add: i64, out: i64, name_len: i64 }

fn work(arg: *u8) -> u32 {
    let job = arg as *Job
    // Each thread starts from the initializer, whatever the others did.
    loop i in 0..1000 {
        COUNT += job.add
    }
    NAME = "worker"
    let p = &COUNT
    p.* += 1
    job.out = COUNT
    job.name_len = NAME.len
    return 0
}

up fn main() -> i64 {
    COUNT = 7
    var a = Job { add: 1, out: 0, name_len: 0 }
    var b = Job { add: 2, out: 0, name_len: 0 }
    let ta = sync.spawn(work, (&a) as *u8)
    let tb = sync.spawn(work, (&b) as *u8)
    ta.join()
    tb.join()
    io.print_i64(a.out)
    io.print(" ")
    io.print_i64(b.out)
    io.print(" ")
    io.print_i64(COUNT)
    io.print(" ")
    io.print(NAME)
    io.print(" ")
    io.println_i64(a.name_len + b.name_len)
    return 0
}
"#;
    assert_eq!(std_regress_both("threadlocal_threads", src), "1101 2101 7 main 12\n");

    // Only a `var` can be thread-local, and the formatter keeps the word.
    let msg = check_snippet_error("threadlocal_let", "threadlocal let X: i64 = 1\nup fn main() -> i64 { return X }\n");
    assert!(msg.contains("`threadlocal` goes before a module-level `var`"), "{msg}");
    let formatted = strata::fmt::format_source("up threadlocal var   X : i64=1\nup fn main() -> i64 { return X }\n", "f.str").expect("format");
    assert!(formatted.contains("up threadlocal var X: i64 = 1"), "{formatted}");
}

#[test]
fn test_threadlocal_vars_work_in_dlls_and_linked_objects() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    // A DLL's thread-locals get their own TLS slot. Windows sets one up while it processes a
    // module's imports, so a DLL with none would never get it: this library imports nothing.
    let lib = r#"threadlocal var N: i64 = 5
threadlocal var TAG: str = "lib"
up fn bump() -> i64 {
    N += 1
    return N
}
up fn tag_len() -> i64 { return TAG.len }
"#;
    let dir = write_project("tls_dll", &[("tlslib.str", lib), ("app.str", r#"use std.sync
extern "tlslib.dll" fn bump() -> i64
extern "tlslib.dll" fn tag_len() -> i64
threadlocal var MINE: i64 = 40

fn worker(arg: *u8) -> u32 {
    let out = arg as *i64
    MINE += 2
    out.* = bump() * 100 + MINE
    return 0
}

up fn main() -> i64 {
    let _ = bump()
    let _ = bump()
    var from_thread: i64 = 0
    let t = sync.spawn(worker, (&from_thread) as *u8)
    t.join()
    // main: N = 7, MINE = 40; worker: N = 6, MINE = 42 -> 642
    if from_thread != 642 { return 1 }
    return bump() * 10 + tag_len() - 77
}
"#)]);
    let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &["build", "tlslib.str", "--dll", "-o", "tlslib.dll"]);
    assert_eq!(code, 0, "{stderr}");
    for debug in [false, true] {
        let mut args = vec!["build", "app.str", "-o", "app.exe"];
        if debug {
            args.push("--debug");
        }
        let (code, _, stderr) = strata_in(&dir, Some(&repo_root()), &args);
        assert_eq!(code, 0, "{stderr}");
        let out = Command::new(dir.join("app.exe")).current_dir(&dir).output().expect("run app.exe");
        // main: N = 8 after three calls; the worker's own copies: N = 6, MINE = 42.
        assert_eq!(out.status.code(), Some(6), "debug {debug}");
    }
    let _ = fs::remove_dir_all(&dir);

    // Objects made by `--obj` carry their thread-locals in `.tls$`, and `strata link` gathers
    // them into one template, with its own `_tls_index` and TLS directory.
    let dir = write_project("tls_obj", &[("lib.str", lib), ("app.str", r#"use std.sync
extern "obj" fn bump() -> i64
extern "obj" fn tag_len() -> i64
threadlocal var MINE: i64 = 40

fn worker(arg: *u8) -> u32 {
    let out = arg as *i64
    MINE += 2
    out.* = bump() * 100 + MINE
    return 0
}

up fn main() -> i64 {
    let _ = bump()
    let _ = bump()
    var from_thread: i64 = 0
    let t = sync.spawn(worker, (&from_thread) as *u8)
    t.join()
    // main: N = 7, MINE = 40; worker: N = 6, MINE = 42 -> 642
    if from_thread != 642 { return 1 }
    return bump() * 10 + tag_len() - 77
}
"#)]);
    let lib_obj = compile_coff_obj(&dir.join("lib.str"), Some(std_dir())).expect("compile lib.obj");
    let app_obj = compile_coff_obj(&dir.join("app.str"), Some(std_dir())).expect("compile app.obj");
    let exe = strata::linker::link_coff_objects(&[&app_obj, &lib_obj]).expect("link");
    let exe_path = dir.join("app.exe");
    fs::write(&exe_path, &exe).unwrap();
    let out = Command::new(&exe_path).output().expect("run app.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(6));
}

// ---------------------------------------------------------------- M268: distinct types

#[test]
fn test_distinct_types_keep_their_base_but_do_not_mix() {
    // Kept in Rust: it checks the formatter on source text.
    // A distinct type keeps its base type's representation and operators (`Meters + Meters` is
    // `Meters`), takes literals, methods, fields, optionals, `match` patterns, generics and
    // atomics, converts with `as` to and from anything with the same base, and indexes when
    // its base is an integer.
    let cases = [
        ("distinct_basics", r#"use std.io

type Meters = distinct f64
type EntityId = distinct u32
type Flags = distinct u8
type Handle = distinct *u8

type Body = { id: EntityId, height: Meters }

fn Meters.double(self: Meters) -> Meters { return self * 2.0 }
fn total(a: Meters, b: Meters) -> Meters { return a + b }
fn next_id(id: EntityId) -> EntityId { return id + 1 }

let READ: Flags = 1
let WRITE: Flags = 2

up fn main() -> i64 {
    let a: Meters = 1.5
    let b = total(a, 2.0)
    let c = b.double()
    let raw = c as f64
    var id: EntityId = 41
    id = next_id(id)
    let body = Body { id: id, height: c }
    let both = READ | WRITE
    let has_write = (both & WRITE) != 0
    let bigger = c > a
    let maybe: ?EntityId = id
    let n = if maybe != null { maybe as u32 } else { 0 as u32 }
    var x: u8 = 7
    let h = (&x) as Handle
    io.print_i64((raw * 10.0) as i64)
    io.print(" ")
    io.print_i64(body.id as i64)
    io.print(" ")
    io.print_i64(both as i64)
    io.print(" ")
    io.print(if has_write && bigger { "ok" } else { "no" })
    io.print(" ")
    io.print_i64(n as i64)
    io.print(" ")
    io.println_i64((h as *u8).* as i64)
    return 0
}
"#, "70 42 3 ok 42 7\n"),
        ("distinct_consts_generics", r#"use std.io
use std.mem
use std.vec

type Meters = distinct f64
type Code = distinct i64
type Point = { x: i64, y: i64 }
type Pos = distinct Point

fn make(n: i64) -> Meters { return (n as f64) as Meters }
let FAR: Meters = make(12)
let CODES: [3]Code = [10, 20, 30]

fn name_of(c: Code) -> str {
    return match c {
        10 => "ten",
        20 => "twenty",
        _ => "other",
    }
}

fn sum[T](xs: []T, zero: T) -> T {
    var s = zero
    loop x in xs { s = s + x }
    return s
}

up fn main() -> i64 {
    var v = vec.Vec.new[Meters](&mem.heap)
    defer v.free()
    v.push(1.5)
    v.push(FAR)
    let total = sum[Meters](v.slice(), 0.0)
    let p = Point { x: 3, y: 4 } as Pos
    let back = p as Point
    var neg: Code = -5
    neg = -neg
    io.print_i64(total as i64)
    io.print(" ")
    io.print(name_of(CODES[1]))
    io.print(" ")
    io.print_i64(back.x + back.y)
    io.print(" ")
    io.println_i64(neg as i64)
    return 0
}
"#, "13 twenty 7 5\n"),
        ("distinct_ops", r#"use std.atomic
use std.io

type Idx = distinct i64
type Mask = distinct u32

up fn main() -> i64 {
    var arr: [5]i64 = [1, 2, 3, 4, 5]
    var i: Idx = 0
    var s: i64 = 0
    loop i < 5 {
        s += arr[i as i64]
        i += 1
    }
    let n: Idx = 3
    loop k in 0..(n as i64) { s += k }
    var m: Mask = 1
    m <<= 4
    m |= 3
    let shifted = m >> 1
    var counter: Mask = 0
    let _ = atomic.fetch_add(&counter, 5 as Mask, atomic.Order.SeqCst)
    let opt: ?Idx = null
    let got = if opt == null { 9 as Idx } else { 0 as Idx }
    io.print_i64(s)
    io.print(" ")
    io.print_i64(shifted as i64)
    io.print(" ")
    io.print_i64(atomic.load(&counter, atomic.Order.SeqCst) as i64)
    io.print(" ")
    io.println_i64(got as i64)
    return 0
}
"#, "18 9 5 9\n"),
    ];
    for (name, src, want) in cases {
        assert_eq!(std_regress_both(name, src), want, "{name}");
    }
    // It is not interchangeable with its base or with another distinct type.
    let head = "type Meters = distinct f64\ntype Feet = distinct f64\ntype EntityId = distinct u32\nfn takes_u32(x: u32) -> u32 { return x }\nup fn main() -> i64 {\n";
    for (name, body, want) in [
        ("to_base", "let m: Meters = 1.0\n    let f: f64 = m", "expected f64, found Meters"),
        ("mixed_op", "let m: Meters = 1.0\n    let f: f64 = 2.0\n    let s = m + f", "type mismatch: Meters vs f64"),
        ("argument", "let id: EntityId = 3\n    let n = takes_u32(id)", "expected u32, found EntityId"),
        ("two_distinct", "let m: Meters = 1.0\n    let ft: Feet = 2.0\n    let s = m + ft", "type mismatch: Meters vs Feet"),
        ("from_base", "let f: f64 = 2.0\n    var m: Meters = 1.0\n    m = f", "expected Meters, found f64"),
        ("compare", "let m: Meters = 1.0\n    let f: f64 = 2.0\n    let same = m == f", "type mismatch: Meters vs f64"),
    ] {
        let msg = check_snippet_error(&format!("distinct_{name}"), &format!("{head}    {body}\n    return 0\n}}\n"));
        assert!(msg.contains(want), "{name}: {msg}");
    }
    let msg = check_snippet_error("distinct_void", "type Nothing = distinct void\nup fn main() -> i64 { return 0 }\n");
    assert!(msg.contains("a distinct type needs a type that holds a value"), "{msg}");
    let formatted = strata::fmt::format_source("type   Meters =   distinct f64\nup fn main() -> i64 { return 0 }\n", "d.str").expect("format");
    assert!(formatted.contains("type Meters = distinct f64"), "{formatted}");
}

// ---------------------------------------------------------------- M269: bit fields

#[test]
fn test_bit_fields_are_laid_out_and_used_as_c_does() {
    // Kept in Rust: it checks the formatter on source text.
    // `flags: u32:3` is a bit field in a unit of its type, placed as Microsoft's C compiler
    // places it: Windows' 28-byte DCB, its fourteen flags in one DWORD; a change of unit size
    // starting a new unit; signed fields sign-extended; `bool` fields; writes through a pointer,
    // compound assignment and literals changing only their own bits.
    let src = r#"use std.io

// Windows' DCB: 28 bytes, its flags fourteen bit fields in one DWORD.
type Dcb = {
    DCBlength: u32,
    BaudRate: u32,
    fBinary: u32:1,
    fParity: u32:1,
    fOutxCtsFlow: u32:1,
    fOutxDsrFlow: u32:1,
    fDtrControl: u32:2,
    fDsrSensitivity: u32:1,
    fTXContinueOnXoff: u32:1,
    fOutX: u32:1,
    fInX: u32:1,
    fErrorChar: u32:1,
    fNull: u32:1,
    fRtsControl: u32:2,
    fAbortOnError: u32:1,
    fDummy2: u32:17,
    wReserved: u16,
    XonLim: u16,
    XoffLim: u16,
    ByteSize: u8,
    Parity: u8,
    StopBits: u8,
    XonChar: i8,
    XoffChar: i8,
    ErrorChar: i8,
    EofChar: i8,
    EvtChar: i8,
    wReserved1: u16,
}

type Mixed = {
    a: u8:3,
    b: u16:4,
    s: i32:5,
    on: bool:1,
    t: i32:3,
}

fn set_rts(d: *Dcb, v: u32) { d.fRtsControl = v }

up fn main() -> i64 {
    var d = Dcb { DCBlength: 28, BaudRate: 9600, fBinary: 1, fParity: 0, fOutxCtsFlow: 0, fOutxDsrFlow: 0, fDtrControl: 2,
        fDsrSensitivity: 0, fTXContinueOnXoff: 0, fOutX: 0, fInX: 0, fErrorChar: 0, fNull: 0, fRtsControl: 0,
        fAbortOnError: 1, fDummy2: 0, wReserved: 0, XonLim: 0, XoffLim: 0, ByteSize: 8, Parity: 0, StopBits: 0,
        XonChar: 0, XoffChar: 0, ErrorChar: 0, EofChar: 0, EvtChar: 0, wReserved1: 0 }
    set_rts(&d, 3)
    d.fOutX = 1
    let flags = ((&d) as *u8 as u64 + 8) as *u32
    io.print_i64(sizeof(Dcb))
    io.print(" ")
    io.print_i64(offsetof(Dcb, wReserved))
    io.print(" ")
    io.print_i64(flags.* as i64)
    io.print(" ")
    io.print_i64((d.fDtrControl + d.fRtsControl) as i64)
    var m = Mixed { a: 5, b: 9, s: -3, on: true, t: 2 }
    m.s -= 10
    m.t += 1
    m.a = 7
    io.print(" ")
    io.print_i64(sizeof(Mixed))
    io.print(" ")
    io.print_i64(offsetof(Mixed, b))
    io.print(" ")
    io.print_i64(m.a as i64 + m.b as i64)
    io.print(" ")
    io.print_i64(m.s as i64)
    io.print(" ")
    io.print(if m.on { "on" } else { "off" })
    io.print(" ")
    io.println_i64(m.t as i64)
    return 0
}
"#;
    assert_eq!(std_regress_both("bit_fields", src), "28 12 28961 5 16 2 16 -13 on 3\n");

    // A value too wide wraps as in C, leaving the other fields alone; `--debug` stops instead.
    let src = r#"use std.io
type R = { t: i32:3, u: u8:2 }
up fn main() -> i64 {
    var r = R { t: 3, u: 1 }
    r.t += 1
    io.print_i64(r.t as i64)
    io.print(" ")
    io.println_i64(r.u as i64)
    return 0
}
"#;
    let (code, out, _) = std_regress_run("bit_field_wraps", src, false, &|_| {});
    assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, "-4 1\n"));
    let (code, out, err) = std_regress_run("bit_field_stops", src, true, &|_| {});
    assert_ne!(code, 0, "{out}");
    assert!(format!("{out}{err}").contains("does not fit in bit field 't', which holds -4 to 3 (3 bits)"), "{out}{err}");

    for (name, src, want) in [
        ("address", "type R = { f: u32:3 }\nup fn main() -> i64 {\n    var r = R { f: 1 }\n    let p = &r.f\n    return 0\n}\n", "a bit field has no address of its own"),
        ("too_wide", "type R = { f: u32:33 }\nup fn main() -> i64 { return 0 }\n", "bit field 'f' of `u32` is 1 to 32 bits wide, not 33"),
        ("float", "type R = { f: f64:3 }\nup fn main() -> i64 { return 0 }\n", "bit field 'f' needs an integer or `bool` type"),
        ("literal", "type R = { f: u32:3 }\nup fn main() -> i64 {\n    var r = R { f: 9 }\n    return 0\n}\n", "9 does not fit in bit field 'f', which holds 0 to 7"),
        ("assign", "type R = { f: u32:3 }\nup fn main() -> i64 {\n    var r = R { f: 1 }\n    r.f = 8\n    return 0\n}\n", "8 does not fit in bit field 'f'"),
        ("immutable", "type R = { f: u32:3 }\nup fn main() -> i64 {\n    let r = R { f: 1 }\n    r.f = 2\n    return 0\n}\n", "cannot assign to part of immutable binding 'r'"),
    ] {
        let msg = check_snippet_error(&format!("bits_{name}"), src);
        assert!(msg.contains(want), "{name}: {msg}");
    }
    let formatted = strata::fmt::format_source("type R = {\n    f:u32 :3,\n}\nup fn main() -> i64 { return 0 }\n", "b.str").expect("format");
    assert!(formatted.contains("f: u32:3,"), "{formatted}");
}

#[test]
fn test_bit_fields_reach_the_debugger() {
    // Kept in Rust: it reads the PDB the compiler writes.
    // A `--debug` build describes each bit field to a debugger (CodeView `LF_BITFIELD`), as
    // Windows' own `dbghelp` reads it: the unit's offset, the bit position and the width.
    let dir = std::env::temp_dir().join(format!("strata_bitpdb_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("m.str");
    fs::write(
        &src,
        "type Mixed = { a: u8:3, c: u8:4, b: u16:4, s: i32:5, whole: i64 }\nup fn main() -> i64 {\n    var m = Mixed { a: 5, c: 2, b: 9, s: -3, whole: 7 }\n    m.b = 3\n    return m.whole + m.b as i64\n}\n",
    )
    .unwrap();
    let exe = dir.join("m.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_strata")).args(["build", src.to_str().unwrap(), "--debug", "-o", exe.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let fields = dbghelp::fields_of(&exe, "main", "m");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(
        fields,
        vec![
            ("a".to_string(), 0, Some((0, 3))),
            ("c".to_string(), 0, Some((3, 4))),
            ("b".to_string(), 2, Some((0, 4))),
            ("s".to_string(), 4, Some((0, 5))),
            ("whole".to_string(), 8, None),
        ]
    );
}

// ---------------------------------------------------------------- M281: the scratch arena

#[test]
fn test_temporaries_come_from_a_scratch_arena_per_thread() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // `std`'s own temporary memory: each thread's scratch arena, reused at
    // once when given back in reverse order, separate for each thread, and given back whole
    // when the last temporary is, so 20,000 calls converting a path leave nothing behind.
    let src = r#"use std.fs
use std.io
use std.mem
use std.sync
use std.time

fn worker(arg: *u8) -> u32 {
    let out = arg as *i64
    let a = mem.alloc_temp(64)
    a[0] = 7
    out.* = a as i64
    mem.free_temp(a)
    return 0
}

up fn main() -> i64 {
    // Given back in reverse order, temporaries are reused at once.
    let a = mem.alloc_temp(100)
    let b = mem.alloc_temp(5000)
    b[4999] = 1
    mem.free_temp(b)
    let c = mem.alloc_temp(5000)
    let reused = c == b
    mem.free_temp(c)
    mem.free_temp(a)
    // Another thread has temporaries of its own.
    let mine = mem.alloc_temp(64)
    var theirs: i64 = 0
    let t = sync.spawn(worker, (&theirs) as *u8)
    t.join()
    let separate = theirs != 0 && theirs != (mine as i64)
    mem.free_temp(mine)
    // Many calls that convert a path leave nothing behind and stay quick.
    let t0 = time.now_ns()
    var found: i64 = 0
    loop i in 0..20000 {
        if fs.exists("C:\\Windows") { found += 1 }
    }
    let us = (time.now_ns() - t0) / 1000
    io.println(if reused && separate && found == 20000 && us >= 0 { "ok" } else { "BAD" })
    return 0
}
"#;
    assert_eq!(std_regress_both("scratch_arena", src), "ok\n");
    // A constant may hold a `?T` that is null even when a `T` could hold an address.
    let (code, out) = compile_and_run_snippet(
        "null_optional_interface_constant",
        "use std.mem\nvar NONE: ?mem.Allocator = null\nup fn main() -> i64 {\n    return if NONE == null { 3 } else { 4 }\n}\n",
    );
    assert_eq!(code, 3, "{out}");
}

#[test]
fn test_bug190_methods_come_from_the_receivers_own_module() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A module with a type of the same name as another module's (`Writer` beside `bin.Writer`)
    // calls the other type's methods on its values, not its own.
    let (code, out) = compile_and_run_snippet(
        "bug190_same_named_types",
        "use std.bin\nuse std.mem\ntype Writer = { out: bin.Writer, extra: i64 }\nfn Writer.free(self: *Writer) { self.out.free() }\nfn Writer.len(self: *Writer) -> i64 { return self.out.len() + self.extra }\nup fn main() -> i64 {\n    var w = Writer { out: bin.Writer.new(&mem.heap, 8), extra: 40 }\n    w.out.write_u8(7)\n    w.out.write_u8(8)\n    let n = w.len()\n    w.free()\n    return n\n}\n",
    );
    assert_eq!(code, 42, "{out}");
}

#[test]
fn test_free_functions_carry_no_module_prefix() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let (code, stdout) = compile_and_run_snippet(
        "no_prefix",
        r#"use std.io
use std.str
use std.u128
use std.fmt
use std.mem

type Counter = { n: i64 }
fn Counter.write_str(self: *Counter, s: str) -> i64 {
    self.n += s.len
    return s.len
}

up fn main() -> i64 {
    assert(str.eq(str.trim("  hi  "), "hi"))
    assert(str.starts_with("strata", "str") && str.ends_with("strata", "ta"))
    assert(str.contains("strata", "rat") && !str.contains("strata", "x"))
    let at = str.index_of("strata", "ata")
    if at == null || at != 3 { return 1 }
    let strict = str.parse_i64("+5") catch { -1 }
    let loose = str.parse_literal_i64("+1_000") catch { -1 }
    assert(strict == -1 && loose == 1000)
    let h = str.parse_hex("0xff") catch { 0 }
    assert(h == 255)

    let big = u128.U128.mul_u64(0xffff_ffff_ffff_ffff, 2)
    assert(big.hi == 1 && big.lo == 0xffff_ffff_ffff_fffe)
    assert(u128.U128.from_u64(7).lo == 7 && u128.U128.zero().lo == 0)

    // Any type with `write_str` is an `io.Writer`.
    var c = Counter { n: 0 }
    io.write_i64(&c, -12345)
    var sb = fmt.StringBuilder.new(&mem.heap)
    defer sb.free()
    io.write_i64(&sb, -9223372036854775807 - 1)
    io.println(sb.as_str())
    return c.n
}
"#,
    );
    assert_eq!((code, stdout.as_str()), (6, "-9223372036854775808\n"));
    let msg = check_snippet_error(
        "no_prefix_old",
        "use std.str\nup fn main() -> i64 {\n    return str.str_trim(\" x \").len\n}\n",
    );
    assert!(msg.contains("str_trim"), "{msg}");
}

#[test]
fn test_spec_lists_every_std_module_as_strata_doc_writes_it() {
    // Kept in Rust: it checks `strata doc` as a user runs it.
    // SPEC.md's module list is `strata doc std`'s output: a module added, moved or described
    // anew without rerunning `strata doc std --into SPEC.md` fails here.
    let root = repo_root();
    let (code, list, stderr) = strata_in(&root, None, &["doc", "std"]);
    assert_eq!(code, 0, "{stderr}");
    let spec = fs::read_to_string(root.join("SPEC.md")).unwrap().replace("\r\n", "\n");
    let begin = "<!-- begin: strata doc std -->\n";
    let b = spec.find(begin).expect("SPEC.md has the begin marker") + begin.len();
    let e = spec[b..].find("<!-- end: strata doc std -->").expect("SPEC.md has the end marker") + b;
    assert_eq!(&spec[b..e], list, "SPEC.md's std list is stale: run `strata doc std --into SPEC.md`");
    let count = fs::read_dir(root.join("std"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "str"))
        .count();
    assert_eq!(list.lines().count(), count);
    for gone in ["crypto", "codec"] {
        assert!(!list.contains(&format!("- `{gone}`")), "{gone} moved to the kit");
    }
}

#[test]
fn test_doc_writes_a_folders_module_list_into_a_file() {
    // Kept in Rust: it checks `strata doc` as a user runs it.
    let dir = locate_test_dir("doc_index");
    let lib = dir.join("lib");
    fs::create_dir_all(lib.join("nested")).unwrap();
    fs::write(lib.join("b.str"), "//! Second module. More words here.\nup fn f() -> i64 { return 1 }\n").unwrap();
    fs::write(lib.join("a.str"), "//! First module, about `x.y` values\n//! over two lines.\n\n//! Not this.\n").unwrap();
    fs::write(lib.join("c.str"), "// no module documentation\n").unwrap();
    fs::write(lib.join("nested").join("d.str"), "//! Left out.\n").unwrap();
    fs::write(lib.join("notes.txt"), "not a module").unwrap();
    let expected = "- `a`: First module, about `x.y` values over two lines.\n- `b`: Second module.\n- `c`\n";

    let (code, out, stderr) = strata_in(&dir, None, &["doc", "lib"]);
    assert_eq!((code, out.as_str()), (0, expected), "{stderr}");

    fs::write(dir.join("doc.md"), "# Doc\r\n\r\n<!-- begin: strata doc lib -->\r\nold list\r\n<!-- end: strata doc lib -->\r\ntail\r\n").unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["doc", "lib", "--into", "doc.md"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("Updated"), "{stderr}");
    let written = fs::read_to_string(dir.join("doc.md")).unwrap();
    assert_eq!(
        written,
        format!("# Doc\r\n\r\n<!-- begin: strata doc lib -->\r\n{}<!-- end: strata doc lib -->\r\ntail\r\n", expected.replace('\n', "\r\n"))
    );
    let (code, _, stderr) = strata_in(&dir, None, &["doc", "lib", "--into", "doc.md"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("Unchanged"), "{stderr}");

    fs::write(dir.join("bare.md"), "no markers\n").unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["doc", "lib", "--into", "bare.md"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("<!-- begin: strata doc lib -->"), "{stderr}");
    assert_eq!(fs::read_to_string(dir.join("bare.md")).unwrap(), "no markers\n");

    let (code, _, stderr) = strata_in(&dir, None, &["doc", "lib/b.str", "--into", "doc.md"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("--into takes a folder"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_cryptography_and_codecs_live_in_the_kit() {
    // Kept in Rust: what the compiler says about a module that moved. The kit's modules themselves
    // are tested in `tests/crypto_kit.str`.
    for (old, module) in [("use std.crypto", "std.crypto"), ("use std.codec", "std.codec")] {
        let msg = check_snippet_error(
            "moved_to_kit",
            &format!("{old}\nup fn main() -> i64 {{\n    return 0\n}}\n"),
        );
        assert!(msg.contains(module), "{msg}");
    }
}

#[test]
fn test_bug191_an_iterator_behind_a_pointer_is_advanced_in_place() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let (code, stdout) = compile_and_run_snippet(
        "bug191_iterator_deref",
        r#"use std.io
type Count = { n: i64, limit: i64 }
fn Count.next(self: *Count) -> ?i64 {
    if self.n >= self.limit { return null }
    self.n += 1
    return self.n
}
fn first_over(c: *Count, k: i64) -> i64 {
    loop x in c.* {
        if x > k { return x }
    }
    return -1
}
up fn main() -> i64 {
    var c = Count { n: 0, limit: 9 }
    io.print_i64(first_over(&c, 4)) io.print(" ") io.print_i64(c.n) io.print(" ")
    var rest: i64 = 0
    loop x in c { rest += x }
    io.print_i64(rest) io.println("")
    return 0
}
"#,
    );
    assert_eq!((code, stdout.as_str()), (0, "5 5 30\n"));
}

#[test]
fn test_bug192_an_iterator_loop_compiles_to_the_loop_written_by_hand() {
    // Kept in Rust: it checks `strata disasm` as a user runs it.
    let dir = std::env::temp_dir().join(format!("strata_bug192_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("loops.str");
    let code = "type Count = { n: i64, limit: i64 }\n\
        fn Count.next(self: *Count) -> ?i64 {\n\
        \x20   if self.n >= self.limit { return null }\n\
        \x20   self.n += 1\n\
        \x20   return self.n\n\
        }\n\
        fn by_iterator(limit: i64) -> i64 {\n\
        \x20   var s: i64 = 0\n\
        \x20   var c = Count { n: 0, limit: limit }\n\
        \x20   loop x in c { s +%= x ^ (s >> 3) }\n\
        \x20   return s\n\
        }\n\
        fn by_hand(limit: i64) -> i64 {\n\
        \x20   var s: i64 = 0\n\
        \x20   var n: i64 = 0\n\
        \x20   loop n < limit {\n\
        \x20       n += 1\n\
        \x20       s +%= n ^ (s >> 3)\n\
        \x20   }\n\
        \x20   return s\n\
        }\n\
        var MANY: i64 = 1000\n\
        up fn main() -> i64 {\n\
        \x20   if by_iterator(MANY) != by_hand(MANY) { return 1 }\n\
        \x20   return by_iterator(MANY - 993) - by_hand(MANY - 993)\n\
        }\n";
    fs::write(&src, code).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_strata")).args(["disasm", src.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let body = |name: &str| -> String {
        let at = text.find(&format!("<m0_{name}>:")).unwrap_or_else(|| panic!("no {name} in:\n{text}"));
        let f = &text[at..];
        f[..f.find("\n\n").unwrap_or(f.len())].to_string()
    };
    let (iterated, by_hand) = (body("by_iterator"), body("by_hand"));
    assert!(!iterated.contains("sete"), "the optional's flag is still tested:\n{iterated}");
    // Instructions that can run: a `ret` straight after a `jmp` never does, nor what is put before a
    // loop to place it.
    let live = |f: &str| {
        let lines: Vec<&str> = f.lines().filter(|l| !l.contains(" nop")).collect();
        lines.iter().enumerate().filter(|(i, l)| !(l.ends_with(" ret") && *i > 0 && lines[i - 1].contains(" jmp "))).count()
    };
    assert!(
        live(&iterated) <= live(&by_hand),
        "iterator loop:\n{iterated}\nloop by hand:\n{by_hand}"
    );
    let (code, stdout) = compile_and_run_snippet("bug192_run", code);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!((code, stdout.as_str()), (0, ""));
}

#[test]
fn test_running_out_of_a_stack_run_stack_ends_the_program() {
    // Kept in Rust: the program ends with a system status, so the harness watches it from outside.
    // Calls on a stack of their own are tested in `tests/std_stack.str`.
    const STATUS_STACK_OVERFLOW: i32 = 0xC000_00FD_u32 as i32;
    let common = r#"use std.io
use std.stack
use std.sync

type Deep = { depth: i64, result: i64 }

// About 100 bytes of stack a level: a million levels need far more than the thread's 2 MiB.
fn down(n: i64) -> i64 {
    if n == 0 { return 0 }
    var pad: [8]i64 = [0; 8]
    pad[n % 8] = n
    return down(n - 1) + 1 + pad[n % 8] - n
}

fn go(d: *Deep) {
    d.result = down(d.depth)
}

threadlocal var MARK: i64 = 7

fn nested(d: *Deep) {
    MARK += 1
    var inner = Deep { depth: d.depth, result: 0 }
    stack.run(64 * 1024 * 1024, go, &inner) catch { d.result = -1  return }
    d.result = inner.result + MARK
}

fn worker(p: *u8) -> u32 {
    stack.run(256 * 1024 * 1024, go, p as *Deep) catch { return 1 }
    return 0
}
"#;
    // Running out of a run's stack ends the program as running out of any stack does.
    let too_deep = "\nup fn main() -> i64 {\n    var d = Deep { depth: 10000000, result: 0 }\n    stack.run(1024 * 1024, go, &d) catch { return 1 }\n    return 5\n}\n";
    let (code, _, err) = build_and_run("stack_run_overflow", &format!("{common}{too_deep}"), false);
    assert_eq!(code, STATUS_STACK_OVERFLOW, "{err}");
    assert!(err.contains("ran out of stack") && err.contains("inside `stack.run`, a larger size to it"), "{err}");
}

#[test]
fn test_a_chain_of_calls_deeper_than_the_stack_is_warned_about() {
    // Kept in Rust: what the compiler warns about while building.
    // Six frames of about 400 KiB each, none a quarter of the stack alone, called in a chain.
    let chain = "use std.env\nuse std.mem\n\
        fn f6(n: i64) -> i64 { var a: [50000]i64 = [0; 50000] a[n] = n return a[n % 7] }\n\
        fn f5(n: i64) -> i64 { var a: [50000]i64 = [0; 50000] a[n] = f6(n) return a[n % 7] }\n\
        fn f4(n: i64) -> i64 { var a: [50000]i64 = [0; 50000] a[n] = f5(n) return a[n % 7] }\n\
        fn f3(n: i64) -> i64 { var a: [50000]i64 = [0; 50000] a[n] = f4(n) return a[n % 7] }\n\
        fn f2(n: i64) -> i64 { var a: [50000]i64 = [0; 50000] a[n] = f3(n) return a[n % 7] }\n\
        fn f1(n: i64) -> i64 { var a: [50000]i64 = [0; 50000] a[n] = f2(n) return a[n % 7] }\n";
    let main = "up fn main() -> i64 {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    let n = env.args(&arena).len\n    if n > 5 { return f1(n) }\n    return 0\n}\n";
    let dir = locate_test_dir("depth");
    fs::write(dir.join("main.str"), format!("{chain}{main}")).unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["build", "main.str", "-o", "a.exe"]);
    assert_eq!(code, 0, "{stderr}");
    let warning = stderr.lines().find(|l| l.contains("of stack at once")).unwrap_or_else(|| panic!("no warning:\n{stderr}"));
    assert!(warning.contains("the calls `main` -> "), "{warning}");
    assert!(warning.contains("`f6` need ") && warning.contains("but a program's threads have 2 MiB"), "{warning}");
    // A larger stack is room enough.
    let (code, _, stderr) = strata_in(&dir, None, &["build", "main.str", "-o", "b.exe", "--stack", "4MiB"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("of stack at once"), "{stderr}");

    // How deep recursion or an `snode` goes is decided while the program runs: not counted.
    let unknown = "use std.env\nuse std.mem\n\
        fn big(n: i64) -> i64 { var a: [50000]i64 = [0; 50000] a[n] = n return a[n % 7] }\n\
        fn rec(n: i64) -> i64 {\n    var a: [50000]i64 = [0; 50000]\n    a[n % 100] = n\n    if n == 0 { return big(1) }\n    return rec(n - 1) + a[n % 7]\n}\n\
        snode pair {\n    fn ping(n: i64) -> i64 {\n        var a: [50000]i64 = [0; 50000]\n        a[n % 100] = n\n        if n == 0 { return 0 }\n        return a[n % 7] + pong(n - 1)\n    }\n    fn pong(n: i64) -> i64 {\n        var a: [50000]i64 = [0; 50000]\n        a[n % 100] = n\n        return a[n % 7] + big(n)\n    }\n}\n\
        up fn main() -> i64 {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    let n = env.args(&arena).len\n    if n > 5 { return rec(n) + ping(n) }\n    return 0\n}\n";
    fs::write(dir.join("main.str"), unknown).unwrap();
    let (code, _, stderr) = strata_in(&dir, None, &["build", "main.str", "-o", "c.exe"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("of stack at once"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_type_info_lets_one_procedure_walk_any_value() {
    // Kept in Rust: it checks the linker on objects made outside the compiler.
    let src = r#"use std.io
use std.mem
use std.fmt
use std.vec
use std.reflect

type Point = { x: i32, y: i32 }
type Shape =
    | Circle(f64)
    | Rect(Point, Point)
    | Empty
type Flags = { a: u32:3, b: i32:4, c: bool }
type Node = { v: i64, next: ?*Node }
type Thing = {
    name: str,
    at: Point,
    tags: [3]u8,
    big: u64,
    small: i8,
    shapes: []Shape,
    maybe: ?i64,
    nothing: ?i64,
    flags: Flags,
    ratio: f32,
}

fn show(sb: *fmt.StringBuilder, a: reflect.Any) {
    fmt.write_any(sb, a)
    io.println(sb.as_str())
    sb.clear()
}

fn parse(good: bool) -> i64 ! Shape {
    if good { return ok(7) }
    return err(Shape.Empty)
}

// The sum of every integer field, however deep, of any value: one procedure for all types.
fn sum_ints(a: reflect.Any) -> i64 {
    let v = a.int()
    if v != null { return v }
    var total: i64 = 0
    loop f in a.info.fields {
        if f.bit_width == 0 { total += sum_ints(a.field(&f)) }
    }
    loop i in 0..a.len() {
        let e = a.element(i)
        if e != null { total += sum_ints(e) }
    }
    return total
}

up fn main() -> i64 {
    var sb = fmt.StringBuilder.new(&mem.heap)
    defer sb.free()
    var shapes = [Shape.Circle(1.5), Shape.Rect(Point { x: 1, y: 2 }, Point { x: 3, y: 4 }), Shape.Empty]
    var t = Thing {
        name: "box \"one\"",
        at: Point { x: -3, y: 4 },
        tags: [1, 2, 3],
        big: 18446744073709551615,
        small: -5,
        shapes: shapes[0..3],
        maybe: 42,
        nothing: null,
        flags: Flags { a: 5, b: -3, c: true },
        ratio: 0.25,
    }
    show(&sb, reflect.of(&t))
    var n2 = Node { v: 2, next: null }
    var n1 = Node { v: 1, next: &n2 }
    n2.next = &n1
    show(&sb, reflect.of(&n1))
    var r1 = parse(true)
    var r2 = parse(false)
    show(&sb, reflect.of(&r1))
    show(&sb, reflect.of(&r2))
    var p = Point { x: 10, y: 20 }
    io.print_i64(sum_ints(reflect.of(&p))) io.print(" ")
    var v = vec.Vec.new[i64](&mem.heap)
    defer v.free()
    let info = type_info(vec.Vec[i64])
    io.print(info.name) io.print(" ") io.print_i64(info.fields.len) io.println("")
    let thing = type_info(Thing)
    io.print_i64(thing.size) io.print(":")
    loop f in thing.fields {
        io.print(" ") io.print(f.name) io.print("@") io.print_i64(f.offset)
    }
    io.println("")
    return 0
}
"#;
    let expected = "Thing { name: \"box \\\"one\\\"\", at: Point { x: -3, y: 4 }, tags: [1, 2, 3], big: 18446744073709551615, small: -5, shapes: [Shape.Circle(1.5), Shape.Rect(Point { x: 1, y: 2 }, Point { x: 3, y: 4 }), Shape.Empty], maybe: 42, nothing: null, flags: Flags { a: 5, b: -3, c: true }, ratio: 0.25 }\n";
    for debug in [false, true] {
        let (code, out, err) = build_and_run("type_info", src, debug);
        assert_eq!(code, 0, "debug {debug}: {err}");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(format!("{}\n", lines[0]), expected, "debug {debug}");
        // A value that points back at itself is followed 8 levels deep.
        assert!(lines[1].starts_with("Node { v: 1, next: &Node { v: 2, next: &Node { v: 1,") && lines[1].contains("next: &... }"), "{}", lines[1]);
        assert_eq!(&lines[2..5], ["ok(7)", "err(Shape.Empty)", "30 Vec[i64] 6"], "debug {debug}");
        assert_eq!(lines[5], "112: name@0 at@16 tags@24 big@32 small@40 shapes@48 maybe@64 nothing@80 flags@96 ratio@104", "debug {debug}");
    }
    // An object file carries the descriptions too, their pointers relocated by `strata link`.
    let dir = write_project("type_info_obj", &[("app.str", src)]);
    let obj = compile_coff_obj(&dir.join("app.str"), Some(std_dir())).expect("compile app.obj");
    let exe = strata::linker::link_coff_objects(&[&obj]).expect("link");
    let exe_path = dir.join("app.exe");
    fs::write(&exe_path, &exe).unwrap();
    let out = Command::new(&exe_path).output().expect("run app.exe");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n").starts_with(expected));

    // The compiler loads `std.reflect` for `type_info` (M344): no import is needed.
    assert_eq!(compile_and_run_snippet("type_info_no_reflect", "up fn main() -> i64 {\n    let t = type_info(i64)\n    return t.size\n}\n").0, 8);
    // Descriptions are read when compiling too (M344).
    assert_eq!(
        compile_and_run_snippet(
            "type_info_constant",
            "fn size_of_i64() -> i64 { return type_info(i64).size }\nlet N: i64 = size_of_i64()\nup fn main() -> i64 { return N }\n",
        )
        .0,
        8
    );
}

#[test]
fn test_m344_descriptions_are_read_when_compiling() {
    let src = "use std.io\nuse std.str\ntype Meters = distinct f64\ntype Packet = { kind: u8, seq: i64, crc: u32, len: Meters }\n\
        fn field_index(name: str) -> i64 {\n    let t = type_info(Packet)\n    loop i in 0..t.fields.len {\n        if str.eq(t.fields[i].name, name) { return i }\n    }\n    return -1\n}\n\
        fn padding() -> i64 {\n    let t = type_info(Packet)\n    var used: i64 = 0\n    loop i in 0..t.fields.len { used += t.fields[i].info.size }\n    return t.size - used\n}\n\
        let FIELDS: i64 = type_info(Packet).fields.len\nlet SEQ_AT: i64 = type_info(Packet).fields[field_index(\"seq\")].offset\nlet PAD: i64 = padding()\n\
        assert(type_info(Packet).size == 32)\nassert(type_info(Meters).base != null)\n\
        up fn main() {\n    io.println_i64(FIELDS)\n    io.println_i64(SEQ_AT)\n    io.println_i64(PAD)\n}\n";
    let (code, out) = compile_and_run_snippet("m344_comptime_descriptions", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "4\n8\n11\n");
    // A description's address is compile-time memory's: a constant cannot keep it.
    let msg = check_snippet_error("m344_comptime_address", "let INFO: *u8 = type_info(i64) as *u8\nup fn main() {}\n");
    assert!(msg.contains("an address into compile-time memory"), "{msg}");
    let msg = check_snippet_error("m344_comptime_assert", "type P = { a: i64 }\nassert(type_info(P).size == 16)\nup fn main() {}\n");
    assert!(msg.contains("assert"), "{msg}");
}

#[test]
fn test_format_calls_are_checked_when_compiling() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let src = r#"use std.io
use std.fmt as f
use std.mem

type P = { x: i64, name: str }
type Shape =
    | Circle(f64)
    | Empty

fn twice(n: i64) -> i64 { return n * 2 }

up fn main() -> i64 {
    let n: i64 = -42
    let p = P { x: 1, name: "a" }
    f.println("n={} hex={:x} HEX={:X} bin={:b} oct={:o}", n, 255, 255, 5, 8)
    f.println("x={:.3} y={} s={} p={} shape={}", 2.5, 0.1 + 0.2, "hi", p, Shape.Circle(1.5))
    f.println("[{:06}] [{:*^8}] [{:>7}] [{:<5}] {{ok}} {}", n, "hi", 2.5, true, twice(21))
    f.print("no values\n")
    var sb = f.StringBuilder.new(&mem.heap)
    defer sb.free()
    f.write(&sb, "{}+{}={}", 1, 2, 1 + 2)
    io.println(sb.as_str())
    var arena = mem.Arena.pages(4096)
    defer arena.destroy()
    io.println(f.format(&arena, "{}x{} {}", 640, 480, [1.5, 0.000001]))
    return 0
}
"#;
    let want = "n=-42 hex=ff HEX=FF bin=101 oct=10\n\
                x=2.500 y=0.30000000000000004 s=hi p=P { x: 1, name: \"a\" } shape=Shape.Circle(1.5)\n\
                [-00042] [***hi***] [    2.5] [true ] {ok} 42\n\
                no values\n\
                1+2=3\n\
                640x480 [1.5, 1e-6]\n";
    for debug in [false, true] {
        let (code, out, err) = build_and_run("format_calls", src, debug);
        assert_eq!((code, out.as_str()), (0, want), "debug {debug}: {err}");
    }
    for (body, expected) in [
        ("fmt.println(\"{} {}\", 1)", "this format has 2 places for values, but 1 value follows it"),
        ("let s = \"x {}\"\n    fmt.println(s, 1)", "is checked when compiling, so it is written in the call"),
        ("fmt.println(\"oops {\", 1)", "a `{` with no `}` after it"),
        ("fmt.println(\"a } b\")", "a `}` with no `{` before it"),
        ("fmt.println(\"{:q}\", 1)", "`q` is not a format"),
        ("fmt.println(\"{:x}\", 1.5)", "`{:x}` writes an integer in another base, but value 1 is a `f64`"),
        ("fmt.println(\"{:.2}\", 3)", "`{:.2}` gives a float's decimals, but value 1 is a `i64`"),
        ("fmt.println(\"{:08}\", \"s\")", "`{:08}` pads a number with zeros"),
    ] {
        let msg = check_snippet_error("format_refused", &format!("use std.fmt\nup fn main() -> i64 {{\n    {body}\n    return 0\n}}\n"));
        assert!(msg.contains(expected), "{body}: {msg}");
    }
}

#[test]
fn test_bug194_a_value_that_is_nothing_is_not_written() {
    // Kept in Rust: what the compiler says. Bug 193's values written as Strata writes them are
    // tested in `tests/std_fmt.str`.
    let msg = check_snippet_error("bug194_void_value", "use std.fmt\nfn noop() {}\nup fn main() -> i64 {\n    fmt.println(\"[{}]\", noop())\n    return 0\n}\n");
    assert!(msg.contains("value 1 gives nothing to write"), "{msg}");
}

#[test]
fn test_nested_patterns_and_testing_one_variant() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let src = r#"use std.io

type Inner =
    | X(i64)
    | Y
    | Z(bool)
type Outer =
    | Wrap(Inner)
    | Pair(i64, Inner)
    | Maybe(?i64)
    | Nothing

// Exhaustive with no `_`: the arms for each variant cover all of its values together.
fn describe(o: Outer) -> i64 {
    match o {
        Wrap(X(v)) => { return v }
        Wrap(Y) => { return 100 }
        Wrap(Z(true)) => { return 200 }
        Wrap(Z(false)) => { return 300 }
        Pair(0, _) => { return 400 }
        Pair(n, X(v)) => { return n * 1000 + v }
        Pair(_, Y | Z(_)) => { return 500 }
        Maybe(null) => { return 600 }
        Maybe(v) => { return 700 }
        Nothing => { return 800 }
    }
    return -1
}

fn inner_v(o: Outer) -> i64 {
    return match o {
        Wrap(X(v)) => v,
        _ => -1,
    }
}

fn next(n: i64) -> Outer {
    io.print("*")
    return if n == 0 { Outer.Nothing } else { Outer.Wrap(Inner.Y) }
}

up fn main() -> i64 {
    let cases = [Outer.Wrap(Inner.X(7)), Outer.Wrap(Inner.Y), Outer.Wrap(Inner.Z(true)), Outer.Wrap(Inner.Z(false)),
                 Outer.Pair(0, Inner.Y), Outer.Pair(3, Inner.X(9)), Outer.Pair(2, Inner.Z(true)),
                 Outer.Maybe(null), Outer.Maybe(5), Outer.Nothing]
    loop c in cases[0..10] { io.print_i64(describe(c)) io.print(" ") }
    io.print_i64(inner_v(Outer.Wrap(Inner.X(42)))) io.print(" ") io.print_i64(inner_v(Outer.Nothing))
    io.println("")
    // One variant with no values, tested without a match; each side evaluated once.
    let o = Outer.Nothing
    if o == Outer.Nothing && Outer.Nothing == o && cases[0] != Outer.Nothing { io.print("eq ") }
    if next(0) == Outer.Nothing && next(1) != Outer.Nothing { io.println(" ok") }
    return 0
}
"#;
    for debug in [false, true] {
        let (code, out, err) = build_and_run("nested_patterns", src, debug);
        assert_eq!((code, out.as_str()), (0, "7 100 200 300 400 3009 500 600 700 800 42 -1\neq ** ok\n"), "debug {debug}: {err}");
    }
    let head = "type Inner =\n    | X(i64)\n    | Y\ntype Outer =\n    | Wrap(Inner)\n    | Pair(i64, Inner)\n";
    for (arms, expected) in [
        ("Wrap(X(v)) => {}\n        Pair(_, _) => {}", "missing variant(s): Wrap (not all its values)"),
        ("Wrap(w) => {}\n        Wrap(Y) => {}\n        Pair(_, _) => {}", "duplicate match arm for variant 'Wrap'"),
        ("Wrap(_) => {}\n        Pair(1, _) => {}", "missing variant(s): Pair (not all its values)"),
        ("Wrap(X(v) | Y) => {}\n        Pair(_, _) => {}", "or-patterns cannot bind payload variables"),
    ] {
        let msg = check_snippet_error("nested_refused", &format!("{head}fn f(o: Outer) {{\n    match o {{\n        {arms}\n    }}\n}}\nup fn main() -> i64 {{ return 0 }}\n"));
        assert!(msg.contains(expected), "{arms}: {msg}");
    }
    // A choice with values compares by its tag, then its values (M345).
    assert_eq!(
        compile_and_run_snippet("variant_compare", "type S =\n    | C(f64)\n    | E\nup fn main() -> i64 {\n    let a = S.C(1.0)\n    if a == S.C(1.0) && a != S.C(2.0) && a != S.E { return 1 }\n    return 0\n}\n").0,
        1
    );
}

#[test]
fn test_variant_values_and_sizes() {
    // Kept in Rust: it checks the formatter on source text.
    let src = r#"use std.io
use std.fmt

type Kind: u32 =
    | A = 1
    | B = 7
    | C
type Small =
    | P = -2
    | Q
    | R = 300
type Big: u64 =
    | H = 0xFFFFFFFFFFFFFFFE
    | L = 1
type Byte: u8 =
    | One = 1
    | Seven = 7
type Rec = { k: Kind, s: Small, tail: u8 }

fn show(k: ?Byte) {
    match k {
        null => io.print("null ")
        v => {
            io.print_i64(v as i64)
            io.print(" ")
        }
    }
}

up fn main() -> i64 {
    io.print_i64(sizeof(Kind)) io.print(" ") io.print_i64(sizeof(Small)) io.print(" ")
    io.print_i64(Kind.B as i64) io.print(" ") io.print_i64(Kind.C as i64) io.print(" ")
    io.print_i64(Small.P as i64) io.print(" ") io.print_i64(Small.Q as i64) io.print(" ")
    let s = Small.P
    io.print_i64(match s { P => 1, Q => 2, R => 3 }) io.print(" ")
    io.print_i64(offsetof(Rec, s)) io.print(" ") io.print_i64(sizeof(Rec)) io.println("")
    show(Byte.from(7)) show(Byte.from(2)) show(Byte.from(263))
    let n: u8 = 1
    show(Byte.from(n))
    let m = Small.from(-2)
    if m != null && m == Small.P { io.print("P ") }
    let big: u64 = 18446744073709551614
    let h = Big.from(big)
    if h != null && h == Big.H { io.print("H ") }
    if Big.from(-2) == null { io.print("none ") }
    io.println("")
    var r = Rec { k: Kind.B, s: Small.Q, tail: 9 }
    fmt.println("{}", r)
    return 0
}
"#;
    for debug in [false, true] {
        let (code, out, err) = build_and_run("variant_values", src, debug);
        assert_eq!(
            (code, out.as_str()),
            (0, "4 2 7 8 -2 -1 1 4 8\n7 null null 1 P H none \nRec { k: Kind.B, s: Small.Q, tail: 9 }\n"),
            "debug {debug}: {err}"
        );
    }
    // The formatter keeps a written type and values as they are spelled.
    let formatted = strata::fmt::format_source("type Flags: u16 =\n    | Read = 0x1\n    | Write   = 0x2\n    | Both\n", "f.str").expect("format");
    assert_eq!(formatted, "type Flags: u16 =\n    | Read = 0x1\n    | Write = 0x2\n    | Both\n");
    for (src, expected) in [
        ("type K =\n    | A(i64) = 1\n    | B\n", "gives its variants values, so none may carry a value of its own"),
        ("type K =\n    | A = 1\n    | B = 1\n", "`B` has the value 1, as `A` already does"),
        ("type K: u8 =\n    | A = 256\n", "the value 256 of `A` does not fit `u8`"),
        ("type K: f64 =\n    | A\n", "are held in an integer type"),
        ("type K =\n    | A\n    | B\nfn f() -> K { return 1 as K }\n", "a number becomes a `K` through `K.from(n)`"),
        ("type K =\n    | A\n    | B\nextern \"user32.dll\" fn Take(k: K) -> i32\n", "`K` crosses into foreign code here, so the integer type of its values must be written"),
        ("type K =\n    | A\n    | B\ntype R = { k: K }\nextern \"user32.dll\" fn Take(r: *R) -> i32\n", "`K` crosses into foreign code here"),
    ] {
        let msg = check_snippet_error("variant_values_refused", &format!("{src}up fn main() -> i64 {{ return 0 }}\n"));
        assert!(msg.contains(expected), "{src}: {msg}");
    }
    let (code, _) = compile_and_run_snippet(
        "variant_values_foreign",
        "type K: i32 =\n    | A = 3\n    | B\nextern \"kernel32.dll\" fn GetLastError() -> u32\nextern \"user32.dll\" fn GetSystemMetrics(index: K) -> i32\nup fn main() -> i64 {\n    return if GetSystemMetrics(K.A) >= 0 { 0 } else { 1 }\n}\n",
    );
    assert_eq!(code, 0);
}

#[test]
fn test_choices_are_lists_of_their_variants() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let src = r#"use std.io
use std.iter
use std.reflect

type Kind: u32 =
    | A = 1
    | B = 7
    | Bee
type Own =
    | P
    | Q
fn Own.name(self: Own) -> str { return "mine" }

let SLOTS: i64 = Kind.count * 2

fn show(k: ?Kind) {
    match k {
        null => io.print("null ")
        v => {
            io.print(v.name())
            io.print(" ")
        }
    }
}

up fn main() -> i64 {
    io.print_i64(Kind.count) io.print(" ") io.print_i64(reflect.Kind.count) io.print(" ") io.print_i64(SLOTS) io.println("")
    loop i, k in Kind.variants() { io.print_i64(i) io.print(":") io.print(k.name()) io.print("=") io.print_i64(k as i64) io.print(" ") }
    io.println("")
    show(Kind.parse("B")) show(Kind.parse("Bee")) show(Kind.parse("Be")) show(Kind.parse("")) show(Kind.parse("bee"))
    let r = reflect.Kind.parse("Record")
    if r != null && r == reflect.Kind.Record { io.print("record ") }
    var k = Kind.B
    let p = &k
    io.print(p.name()) io.print(" ") io.print(Own.Q.name())
    io.println("")
    return 0
}
"#;
    for debug in [false, true] {
        let (code, out, err) = build_and_run("choices_as_lists", src, debug);
        assert_eq!(
            (code, out.as_str()),
            (0, "3 17 6\n0:A=1 1:B=7 2:Bee=8 \nB Bee null null null record B mine\n"),
            "debug {debug}: {err}"
        );
    }
    let msg = check_snippet_error("choices_variants_needs_iter", "type K =\n    | A\n    | B\nup fn main() -> i64 {\n    loop k in K.variants() { }\n    return 0\n}\n");
    assert!(msg.contains("add `use std.iter`"), "{msg}");
}

#[test]
fn test_windows_flags_and_enums_have_types_of_their_own() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let (code, stdout) = compile_and_run_snippet(
        "windows_enums",
        r#"
use std.windows.Win32.System.Memory as mem
use std.windows.Win32.System.SystemInformation as info
use std.iter
use std.io

up fn main() -> i64 {
    // Flags combine with `|` and keep their type.
    let page = mem.VirtualAlloc(null, 4096, mem.MEM_COMMIT | mem.MEM_RESERVE, mem.PAGE_READWRITE)
    assert(page != null)
    var old = mem.PAGE_NOACCESS
    assert(mem.VirtualProtect(page, 4096, mem.PAGE_READONLY, &old) != 0)
    assert(old == mem.PAGE_READWRITE && (old as u32) == 4)
    assert(mem.VirtualFree(page, 0, mem.MEM_RELEASE) != 0)
    // An enum only ever handed to Windows is a choice of its values.
    var size: u32 = 0
    info.GetComputerNameExW(info.ComputerNameNetBIOS, null, &size)
    assert(size > 1)
    assert(info.ComputerNameNetBIOS as i32 == 0)
    var seen = 0
    loop kind in info.COMPUTER_NAME_FORMAT.variants() {
        if kind as i64 != seen { return 1 }
        seen += 1
    }
    io.print_i64(info.COMPUTER_NAME_FORMAT.count) io.print(" ") io.println(info.ComputerNameDnsHostname.name())
    return seen
}
"#,
    );
    assert_eq!((code, stdout.as_str()), (9, "9 ComputerNameDnsHostname\n"));

    let cases = [
        ("flags_kinds", "use std.windows.Win32.System.Memory as mem\nup fn main() -> i64 {\n    let p = mem.HeapAlloc(mem.GetProcessHeap(), mem.PAGE_READWRITE, 16)\n    return 0\n}\n",
         "expected HEAP_FLAGS, found PAGE_PROTECTION_FLAGS"),
        ("choice_number", "use std.windows.Win32.System.SystemInformation as info\nup fn main() -> i64 {\n    var size: u32 = 0\n    info.GetComputerNameExW(2, null, &size)\n    return 0\n}\n",
         "COMPUTER_NAME_FORMAT"),
        ("choice_or", "use std.windows.Win32.System.SystemInformation as info\nup fn main() -> i64 {\n    let k = info.ComputerNameNetBIOS | info.ComputerNameDnsHostname\n    return 0\n}\n",
         "not supported on union type COMPUTER_NAME_FORMAT"),
    ];
    for (name, code, want) in cases {
        let message = check_snippet_error(name, code);
        assert!(message.contains(want), "{name}: {message}");
    }
}

#[test]
fn test_cpu_features_cycles_and_prefetch_are_instructions() {
    // Kept in Rust: it checks `strata ir` as a user runs it.
    let src = r#"use std.cpu
use std.io

fn sum(data: []u64) -> u64 {
    var total: u64 = 0
    var i = 0
    loop i < data.len {
        if i + 8 < data.len { cpu.prefetch(&data[i + 8]) }
        total += data[i]
        i += 1
    }
    return total
}

up fn main() -> i64 {
    let f = cpu.features()
    // Every x86-64 processor has SSE2, and an AVX extension needs AVX itself.
    if !f.sse2 || f.vendor[0] == 0 { return 1 }
    if (f.avx2 || f.fma || f.f16c) && !f.avx { return 2 }
    if f.avx512bw && !f.avx512f { return 3 }
    let g = cpu.features()
    if g.avx2 != f.avx2 || g.sse42 != f.sse42 || g.vendor[11] != f.vendor[11] { return 4 }
    let top = cpu.cpuid(0, 0)
    if top.eax == 0 || top.ebx == 0 { return 5 }
    var regs = cpu.Registers {}
    cpu.cpuid_into(1, 0, &regs)
    if ((regs.edx >> 26) & 1) == 0 { return 6 }
    if f.avx && (cpu.xcr0() & 6) != 6 { return 7 }
    // The counter moves, and a prefetch changes nothing.
    let a = cpu.cycles()
    var data: [64]u64 = [3; 64]
    let total = sum(data[0..64])
    let b = cpu.cycles()
    if b <= a || total != 192 { return 8 }
    io.println(if f.sse2 { "ok" } else { "no" })
    return 0
}
"#;
    let dir = std::env::temp_dir().join(format!("strata_cpu_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.str"), src).unwrap();
    for args in [&["run", "main.str"][..], &["run", "main.str", "--debug"][..]] {
        let (code, out, err) = strata_in(&dir, Some(&repo_root()), args);
        assert_eq!((code, out.as_str()), (0, "ok\n"), "{args:?}: {err}");
    }

    // Each is one instruction: no call to a function of std.cpu remains.
    let (code, ir, err) = strata_in(&dir, Some(&repo_root()), &["ir", "main.str"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{err}");
    for name in ["cpuid_into", "xcr0", "cycles", "prefetch"] {
        // A function is printed `fn m<module>_<name>(`.
        assert!(!ir.contains(&format!("_{name}(")), "{name} is a function:\n{ir}");
    }
    assert!(ir.contains("op: Cycles") && ir.contains("op: Prefetch") && ir.contains("op: Cpuid"));

    let message = check_snippet_error("cpu_prefetch_value", "use std.cpu\nup fn main() -> i64 {\n    cpu.prefetch(3)\n    return 0\n}\n");
    assert!(message.contains("`cpu.prefetch` takes a pointer"), "{message}");
    let interp = check_snippet_error("cpu_comptime", "use std.cpu\nlet AT: u64 = cpu.cycles()\nup fn main() -> i64 {\n    return AT as i64\n}\n");
    assert!(interp.contains("std.cpu"), "{interp}");
}

#[test]
fn test_identifiers_convert_between_cases() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let dir = locate_test_dir("case");
    fs::write(
        dir.join("main.str"),
        r#"use std.io
use std.mem
use std.iter
use kit.text.case

type Easing =
    | Linear
    | EaseInOut
    | CubicBezier2D

type Out = { written: i64 }

fn Out.write_str(self: *Out, s: str) -> i64 {
    io.print(s)
    self.written += s.len
    return s.len
}

up fn main() -> i64 {
    var arena = mem.Arena.new(&mem.heap)
    defer arena.destroy()
    // A choice's variants as command-line options, and an option back to its variant.
    loop e in Easing.variants() {
        let option = case.convert(e.name(), case.Case.Kebab, &arena)
        io.print("--") io.print(option) io.print(" ")
        let back = Easing.parse(case.convert(option, case.Case.Pascal, &arena))
        if back == null || back != e { return 1 }
    }
    io.println("")
    var out = Out { written: 0 }
    loop c in case.Case.variants() {
        case.write(&out, "parseHTTPResponse2Fast_x86_64", c)
        io.print("|")
    }
    io.println("")
    var n = 0
    loop w in case.words("XMLHttpRequest utf8Decode render3D") {
        io.print(w) io.print(" ")
        n += 1
    }
    io.println("")
    if !case.is_case("user-id", case.Case.Kebab) || case.is_case("userId", case.Case.Kebab) { return 2 }
    return n
}
"#,
    )
    .unwrap();
    for args in [&["run", "main.str"][..], &["run", "--debug", "main.str"][..]] {
        let (code, stdout, stderr) = strata_in(&dir, None, args);
        assert_eq!(
            (code, stdout.as_str()),
            (
                7,
                "--linear --ease-in-out --cubic-bezier2-d \n\
                 parse_http_response2_fast_x86_64|PARSE_HTTP_RESPONSE2_FAST_X86_64|parse-http-response2-fast-x86-64|\
                 parseHttpResponse2FastX86_64|ParseHttpResponse2FastX86_64|Parse Http Response2 Fast X86 64|\n\
                 XML Http Request utf8 Decode render3 D \n"
            ),
            "{args:?}: {stderr}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug196_exhaustiveness_takes_no_time_on_many_values() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // A variant of twelve values of a six-variant choice, matched by one arm for each variant
    // of its first value: splitting every value into its variants took minutes.
    let program = |last: &str| {
        let fields = ["D"; 12].join(", ");
        let unders = ["_"; 11].join(", ");
        let mut arms = String::new();
        for v in ["N", "E", "S", "W", "U"] {
            arms += &format!("        P.A(D.{v}, {unders}) => 1,\n");
        }
        arms += last;
        format!(
            "type D =\n    | N\n    | E\n    | S\n    | W\n    | U\n    | V\ntype P =\n    | A({fields})\n    | B(D, bool, ?i64)\n\
             fn f(p: P) -> i64 {{\n    return match p {{\n{arms}        P.B(_, true, _) => 2,\n        P.B(D.N, false, null) => 3,\n        P.B(_, false, _) => 4,\n    }}\n}}\n\
             up fn main() -> i64 {{\n    return f(P.B(D.E, false, 7))\n}}\n"
        )
    };
    let (code, _) = compile_and_run_snippet("bug196", &program(&format!("        P.A(D.V, {}) => 5,\n", ["_"; 11].join(", "))));
    assert_eq!(code, 4);
    // A case no arm matches is still found: `A(V, ...)` with anything but `N` last.
    let gap = program(&format!("        P.A(D.V, {}, D.N) => 5,\n", ["_"; 10].join(", ")));
    let message = check_snippet_error("bug196_gap", &gap);
    assert!(message.contains("missing variant(s): A (not all its values)"), "{message}");
}

#[test]
fn test_bug197_a_value_counted_past_the_largest_is_refused() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    for (name, ty) in [("bug197_i64", ": i64"), ("bug197_unwritten", "")] {
        let code = format!("type K{ty} =\n    | A = 9223372036854775807\n    | B\nup fn main() -> i64 {{\n    return K.B as i64\n}}\n");
        let message = check_snippet_error(name, &code);
        assert!(message.contains("`B` would have the value after `A`'s, which does not fit"), "{name}: {message}");
    }
    // A `u64` choice holds the values past the signed range, and stops at its own end.
    let (code, _) = compile_and_run_snippet(
        "bug197_u64",
        "type U: u64 =\n    | A = 9223372036854775807\n    | B\n    | C\nup fn main() -> i64 {\n    return (U.C as u64 - U.A as u64) as i64\n}\n",
    );
    assert_eq!(code, 2);
    let message = check_snippet_error("bug197_u64_end", "type U: u64 =\n    | A = 18446744073709551615\n    | B\nup fn main() -> i64 {\n    return 0\n}\n");
    assert!(message.contains("does not fit `u64`"), "{message}");
}

#[test]
fn test_bug198_a_choice_in_a_foreign_callback_needs_its_size_written() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    for (name, sig) in [
        ("bug198_param", "fn EnumThings(cb: extern fn(Kind) -> i32) -> i32"),
        ("bug198_result", "fn EnumThings(cb: ?extern fn(i32) -> Kind) -> i32"),
    ] {
        let code = format!("type Kind =\n    | A\n    | B\nextern \"user32.dll\" {sig}\nup fn main() -> i64 {{\n    return 0\n}}\n");
        let message = check_snippet_error(name, &code);
        assert!(message.contains("`Kind` crosses into foreign code here"), "{name}: {message}");
    }
    // With its integer type written it crosses, and a Strata function value is no foreign one.
    let ok = "type Kind: u32 =\n    | A\n    | B\ntype Plain =\n    | C\n    | D\nextern \"user32.dll\" fn EnumThings(cb: extern fn(Kind) -> i32) -> i32\n\
              type Table = { pick: fn(Plain) -> i64 }\nfn first(p: Plain) -> i64 {\n    return 1\n}\nup fn main() -> i64 {\n    let t = Table { pick: first }\n    return t.pick(Plain.D)\n}\n";
    let (code, _) = compile_and_run_snippet("bug198_ok", ok);
    assert_eq!(code, 1);
}

#[test]
fn test_bug202_bug203_https_sends_utf8_text_and_writers_copy_in_bulk() {
    // Kept in Rust: a TCP peer in the harness reads what the program sends.
    use std::io::{Read as _, Write as _};
    // A loopback server that says which request line reached it.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut req = [0u8; 4096];
            let n = s.read(&mut req).unwrap_or(0);
            let text = String::from_utf8_lossy(&req[..n]).to_string();
            let _ = seen_tx.send(text.lines().next().unwrap_or("").to_string());
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    let code = format!(
        r#"use std.io
use std.mem
use std.bin
use kit.net.https

up fn main() -> i64 {{
    var arena = mem.Arena.new(&mem.heap)
    defer arena.destroy()
    let r = https.HttpsResponse.get("http://127.0.0.1:{port}/café?q=ü", &arena) catch {{ return 1 }}
    if r.status != 200 || r.body.len != 2 {{ return 2 }}
    // A Writer's bulk writes keep every byte in order.
    var w = bin.Writer.new(&mem.heap, 0)
    defer w.free()
    w.write_str("ab")
    w.write_zeros(3)
    let tail: [2]u8 = [9, 8]
    w.write_bytes(tail[0..2])
    w.write_u8(7)
    let b = w.bytes()
    if b.len != 8 || b[0] != 'a' || b[1] != 'b' || b[2] != 0 || b[4] != 0 || b[5] != 9 || b[6] != 8 || b[7] != 7 {{ return 3 }}
    io.println("ok")
    return 0
}}
"#
    );
    let (exit, stdout) = compile_and_run_snippet("bug202", &code);
    assert_eq!((exit, stdout.as_str()), (0, "ok\n"));
    // `é` and `ü` reach the server as their UTF-8 bytes, escaped or not; one byte per unit
    // made `é` the two characters `Ã©` (`%C3%83%C2%A9`).
    let line = seen_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    let lower = line.to_ascii_lowercase();
    assert!(lower.contains("/caf%c3%a9") || line.contains("/café"), "{line}");
    assert!(lower.contains("q=%c3%bc") || line.contains("q=ü"), "{line}");
}

#[test]
fn test_bug204_a_new_variable_of_the_same_name_is_not_checked_already() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    let head = "fn give(n: i64) -> ?i64 {\n    if n > 0 { return n }\n    return null\n}\n";
    // Checking the new variable is allowed, and needed.
    let ok = format!("{head}up fn main() -> i64 {{\n    let port = give(8443)\n    assert(port != null && port == 8443)\n    let port = give(443)\n    assert(port != null && port == 443)\n    var v = give(1)\n    if v == null {{ return 1 }}\n    var v = give(2)\n    if v == null {{ return 2 }}\n    return port + v - 443\n}}\n");
    let (code, _) = compile_and_run_snippet("bug204_ok", &ok);
    assert_eq!(code, 2);
    for (name, body) in [
        ("bug204_let", "    let port = give(8443)\n    if port == null { return 1 }\n    let port = give(0)\n    return port + 1\n"),
        ("bug204_var", "    var port = give(8443)\n    if port == null { return 1 }\n    var port = give(0)\n    return port + 1\n"),
        ("bug204_inner", "    let port = give(8443)\n    if port == null { return 1 }\n    if true {\n        let port = give(0)\n        return port + 1\n    }\n    return port\n"),
    ] {
        let code = format!("{head}up fn main() -> i64 {{\n{body}}}\n");
        let message = check_snippet_error(name, &code);
        assert!(message.contains("found ?i64"), "{name}: {message}");
    }
}

#[test]
fn test_bug206_an_optional_kept_from_an_earlier_turn_of_a_loop_keeps_its_value() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    let src = r#"use std.io

up fn main() -> i64 {
    let words = ["first", "second", "third"]
    var keep: ?str = null
    var part: ?str = null
    loop i in 0..3 {
        let s = words[i]
        if i == 0 {
            keep = s
            part = s[0..3]
            continue
        }
        let k = keep
        let p = part
        if k != null && p != null {
            io.print(k)
            io.print(" ")
            io.print(p)
            io.print(" ")
        }
    }
    io.println("")
    return 0
}
"#;
    for debug in [false, true] {
        let dir = std::env::temp_dir().join(format!("strata_bug206_{}_{}", debug, std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.str"), src).unwrap();
        let args: &[&str] = if debug { &["run", "--debug", "main.str"] } else { &["run", "main.str"] };
        let (code, out, err) = strata_in(&dir, Some(&repo_root()), args);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!((code, out.as_str()), (0, "first fir first fir \n"), "debug {debug}: {err}");
    }
}

#[test]
fn test_bug207_an_optional_of_a_later_record_is_laid_out_or_refused() {
    // Kept in Rust: what the compiler refuses, and what the programs it accepts do when run.
    // Held in place like a record field, a `?Later` before `Later` is refused as embedding it.
    let message = check_snippet_error(
        "bug207_refused",
        "type W = { a: i64, p: ?Later, w: i64 }\ntype Later = { x: i64, y: i64 }\nup fn main() -> i64 {\n    return sizeof(W)\n}\n",
    );
    assert!(message.contains("cannot embed forward-declared type 'Later' by value"), "{message}");
    // Pointing to it is fine, and declared first it is laid out whole.
    let (code, _) = compile_and_run_snippet(
        "bug207_ok",
        "type P = { a: i64, p: ?*Later, w: i64 }\ntype Later = { x: i64, y: i64 }\ntype W = { a: i64, p: ?Later, w: i64 }\nup fn main() -> i64 {\n    var w = W { a: 1, p: null, w: 0 }\n    w.w = 7\n    if w.p != null { return 1 }\n    return sizeof(W) + sizeof(P)\n}\n",
    );
    assert_eq!(code, 40 + 24);
}

#[test]
fn test_bug210_long_records_copy_and_zero_whole_and_no_further() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // Records past the inline limit, with every remainder a 32-byte step can leave, sit
    // between two neighbours that must come through untouched.
    let src = r#"use std.io

type A = { x: [129]u8 }
type B = { x: [151]u8 }
type C = { x: [208]u8 }
type D = { x: [223]u8 }
type E = { x: [1017]u8 }

fn check(p: ^u8, n: i64, want: u8) -> bool {
    loop i in 0..n { if p[i] != want { return false } }
    return true
}

up fn main() -> i64 {
    var a: [3]A = [A { x: [1; 129] }, A { x: [2; 129] }, A { x: [3; 129] }]
    a[1] = a[0]
    if !check(^a[0].x[0], 129, 1) || !check(^a[1].x[0], 129, 1) || !check(^a[2].x[0], 129, 3) { return 1 }
    a[1] = A { x: [0; 129] }
    if !check(^a[0].x[0], 129, 1) || !check(^a[1].x[0], 129, 0) || !check(^a[2].x[0], 129, 3) { return 2 }
    var b: [3]B = [B { x: [1; 151] }, B { x: [2; 151] }, B { x: [3; 151] }]
    b[1] = b[2]
    if !check(^b[0].x[0], 151, 1) || !check(^b[1].x[0], 151, 3) || !check(^b[2].x[0], 151, 3) { return 3 }
    b[1] = B { x: [0; 151] }
    if !check(^b[0].x[0], 151, 1) || !check(^b[1].x[0], 151, 0) || !check(^b[2].x[0], 151, 3) { return 4 }
    var c: [3]C = [C { x: [1; 208] }, C { x: [2; 208] }, C { x: [3; 208] }]
    c[1] = c[0]
    if !check(^c[1].x[0], 208, 1) || !check(^c[2].x[0], 208, 3) { return 5 }
    c[1] = C { x: [0; 208] }
    if !check(^c[0].x[0], 208, 1) || !check(^c[1].x[0], 208, 0) || !check(^c[2].x[0], 208, 3) { return 6 }
    var d: [3]D = [D { x: [1; 223] }, D { x: [2; 223] }, D { x: [3; 223] }]
    d[1] = d[2]
    if !check(^d[0].x[0], 223, 1) || !check(^d[1].x[0], 223, 3) { return 7 }
    d[1] = D { x: [0; 223] }
    if !check(^d[0].x[0], 223, 1) || !check(^d[1].x[0], 223, 0) || !check(^d[2].x[0], 223, 3) { return 8 }
    var e: [3]E = [E { x: [1; 1017] }, E { x: [2; 1017] }, E { x: [3; 1017] }]
    e[1] = e[0]
    if !check(^e[1].x[0], 1017, 1) || !check(^e[2].x[0], 1017, 3) { return 9 }
    e[1] = E { x: [0; 1017] }
    if !check(^e[0].x[0], 1017, 1) || !check(^e[1].x[0], 1017, 0) || !check(^e[2].x[0], 1017, 3) { return 10 }
    io.println("ok")
    return 0
}
"#;
    for debug in [false, true] {
        let dir = std::env::temp_dir().join(format!("strata_bug210_{}_{}", debug, std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.str"), src).unwrap();
        let args: &[&str] = if debug { &["run", "--debug", "main.str"] } else { &["run", "main.str"] };
        let (code, out, err) = strata_in(&dir, Some(&repo_root()), args);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!((code, out.as_str()), (0, "ok\n"), "debug {debug}: {err}");
    }
}

#[test]
fn test_bug211_a_record_literal_stores_none_of_its_zero_defaults() {
    // Kept in Rust: it checks `strata ir` as a user runs it.
    let src = r#"use std.mem
type R = { a: i64 = 0, b: i64 = 0, c: ?*u8 = null, d: bool = false, e: f64 = 0.0, f: i64 = 5, alloc: mem.Allocator }
up fn main() -> i64 {
    let p = mem.create[R](&mem.heap)
    p.* = R { b: 0, alloc: &mem.heap }
    return p.f
}
"#;
    let dir = std::env::temp_dir().join(format!("strata_bug211_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.str"), src).unwrap();
    let (code, out, err) = strata_in(&dir, Some(&repo_root()), &["ir", "main.str"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{err}");
    let main: String = out.split("fn main(").nth(1).expect("main in the IR").split("\n}").next().unwrap().to_string();
    // The block is zeroed once; then only the allocator's two words and `f` are stored.
    assert_eq!(main.matches("MemZero").count(), 1, "{main}");
    assert_eq!(main.matches("Store {").count(), 3, "{main}");
}

/// `text` without the stack a `--debug` program writes when it stops (`std.trace`): the line
/// that starts it and each `    file.str:line` after it.
fn without_stacks(text: &str) -> String {
    let is_frame = |l: &str| {
        l.strip_prefix("    ")
            .and_then(|f| f.rsplit_once(':'))
            .is_some_and(|(file, line)| file.ends_with(".str") && !file.contains(' ') && !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut out = String::new();
    let mut in_stack = false;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare == "the stack, innermost first:" {
            in_stack = true;
            continue;
        }
        if in_stack && is_frame(bare) {
            continue;
        }
        in_stack = false;
        out.push_str(line);
    }
    out
}

#[test]
fn test_m303_a_failed_assert_says_what_it_compared() {
    // Kept in Rust: it checks `strata check`, `strata test` as a user runs them.
    // Each test fails one assert; what it prints is the assert as written and the values it
    // compared (not literals), lined up, then the message; operands are worked out once and
    // `&&` stops where it did.
    let dir = locate_test_dir("m303_asserts");
    let src = "use std.fmt\n\n\
        var calls: i64 = 0\n\
        fn next() -> i64 {\n    calls += 1\n    return calls\n}\n\
        fn maybe(x: i64) -> ?i64 {\n    if x > 0 { return x }\n    return null\n}\n\
        type Box = { n: i64 }\n\n\
        test \"values\" {\n    let a: i64 = 12\n    let b: u32 = 13\n    assert(a == b as i64)\n}\n\
        test \"and\" {\n    let n: i64 = 5\n    let f: f64 = 1.5\n    assert(n == 5 && f > 2.0)\n}\n\
        test \"or\" {\n    let x: i64 = 3\n    assert(x < 0 || x > 10)\n}\n\
        test \"message\" {\n    let n: i64 = 7\n    assert(n % 2 == 0, \"n should be even, got {}\", n)\n}\n\
        test \"once\" {\n    assert(next() == 5)\n}\n\
        test \"short\" {\n    let p: ?*Box = null\n    assert(p != null && p.n == 1)\n}\n\
        test \"optional\" {\n    assert(maybe(5) == null)\n}\n\
        test \"passes\" {\n    assert(2 + 2 == 4)\n}\n";
    fs::write(dir.join("asserts.str"), src).unwrap();
    let expected = [
        "asserts.str:17: assert(a == b as i64) failed\n    a:        12\n    b as i64: 13\ntest values ... FAILED\n",
        "asserts.str:22: assert(n == 5 && f > 2.0) failed\n    f: 1.5\ntest and ... FAILED\n",
        "asserts.str:26: assert(x < 0 || x > 10) failed\n    x: 3\ntest or ... FAILED\n",
        "asserts.str:30: assert(n % 2 == 0) failed\n    n % 2: 1\nn should be even, got 7\ntest message ... FAILED\n",
        "asserts.str:33: assert(next() == 5) failed\n    next(): 1\ntest once ... FAILED\n",
        "asserts.str:37: assert(p != null && p.n == 1) failed\n    p: null\ntest short ... FAILED\n",
        "asserts.str:40: assert(maybe(5) == null) failed\n    maybe(5): 5\ntest optional ... FAILED\n",
        "test passes ... ok\n",
    ];
    for debug in [false, true] {
        let args: &[&str] = if debug { &["test", "asserts.str", "--debug"] } else { &["test", "asserts.str"] };
        let (code, out, err) = strata_in(&dir, None, args);
        assert_eq!(code, 1, "{err}");
        let out = without_stacks(&out);
        let run = out.split("\nfailures:\n").next().unwrap_or("");
        assert_eq!(run, expected.concat(), "debug {debug}");
    }

    // An assert run while compiling still stops the build, saying what failed.
    fs::write(dir.join("early.str"), "fn half(n: i64) -> i64 {\n    assert(n % 2 == 0)\n    return n / 2\n}\nlet H: i64 = half(7)\n\nup fn main() -> i64 {\n    return H\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["check", "early.str"]);
    assert_eq!(code, 1);
    assert!(err.contains("early.str:2: assert(n % 2 == 0) failed"), "{err}");

    // A message is formatted by std.fmt, which must be imported.
    fs::write(dir.join("nofmt.str"), "test \"t\" {\n    assert(1 == 1, \"x {}\", 1)\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["test", "nofmt.str"]);
    assert_eq!(code, 1);
    assert!(err.contains("an assert's message is formatted by `std.fmt`: add `use std.fmt`"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug230_a_failed_assert_quotes_its_parentheses_and_shows_a_nested_group() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    // The condition is quoted whole, parentheses at either end included; an `&&` group inside
    // `||` shows its first false part, each operand still worked out once and `&&` still keeping
    // a null pointer from being read; a choice is shown by its variant's name.
    let dir = locate_test_dir("bug230_asserts");
    let src = "type Box = { n: i64 }\ntype Color = | Red | Green | Blue\n\n\
        var calls: i64 = 0\n\
        fn next() -> i64 {\n    calls += 1\n    return calls\n}\n\
        fn pick() -> Color {\n    return Color.Green\n}\n\n\
        test \"not\" {\n    let n: i64 = 1\n    assert(!(n == 1))\n}\n\
        test \"first false\" {\n    let x: i64 = 1\n    let y: i64 = 2\n    let z: i64 = 4\n    assert((x > 1 && y > 2) || z == 3)\n}\n\
        test \"second false\" {\n    let x: i64 = 5\n    let y: i64 = 2\n    let z: i64 = 4\n    assert((x > 1 && y > 2) || z == 3)\n}\n\
        test \"null kept\" {\n    let p: ?*Box = null\n    let k: i64 = 7\n    assert((p != null && p.n == 1) || k == 0)\n}\n\
        test \"once\" {\n    assert((next() == 5 && true) || next() == 9)\n}\n\
        test \"passes\" {\n    let x: i64 = 5\n    assert((x > 10 && x < 20) || (x == 4 || x == 5))\n}\n\
        test \"choice\" {\n    assert(pick() == Color.Red)\n}\n";
    fs::write(dir.join("nested.str"), src).unwrap();
    let expected = [
        "nested.str:15: assert(!(n == 1)) failed\ntest not ... FAILED\n",
        "nested.str:21: assert((x > 1 && y > 2) || z == 3) failed\n    x: 1\n    z: 4\ntest first false ... FAILED\n",
        "nested.str:27: assert((x > 1 && y > 2) || z == 3) failed\n    y: 2\n    z: 4\ntest second false ... FAILED\n",
        "nested.str:32: assert((p != null && p.n == 1) || k == 0) failed\n    p: null\n    k: 7\ntest null kept ... FAILED\n",
        "nested.str:35: assert((next() == 5 && true) || next() == 9) failed\n    next(): 1\n    next(): 2\ntest once ... FAILED\n",
        "test passes ... ok\n",
        "nested.str:42: assert(pick() == Color.Red) failed\n    pick():    Green\n    Color.Red: Red\ntest choice ... FAILED\n",
    ];
    for debug in [false, true] {
        let args: &[&str] = if debug { &["test", "nested.str", "--debug"] } else { &["test", "nested.str"] };
        let (code, out, err) = strata_in(&dir, None, args);
        assert_eq!(code, 1, "{err}");
        let out = without_stacks(&out);
        let run = out.split("\nfailures:\n").next().unwrap_or("");
        assert_eq!(run, expected.concat(), "debug {debug}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug231_an_assert_spreads_over_lines_as_a_call_does() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    // Line ends after `assert(`, around a message's commas and before `)` are allowed, inside a
    // function and at module level, and the condition is quoted on one line.
    let dir = locate_test_dir("bug231_asserts");
    let src = "use std.fmt\n\nlet LIMIT: i64 = 3\nassert(\n    LIMIT > 2\n)\n\n\
        test \"spread\" {\n    let a: i64 = 1\n    assert(\n        a == 2 ||\n        a == 3,\n        \"a was {}\",\n        a,\n    )\n}\n";
    fs::write(dir.join("lines.str"), src).unwrap();
    let (code, out, err) = strata_in(&dir, None, &["test", "lines.str"]);
    assert_eq!(code, 1, "{err}");
    let run = out.split("\nfailures:\n").next().unwrap_or("");
    assert_eq!(run, "lines.str:10: assert(a == 2 || a == 3) failed\n    a: 1\na was 1\ntest spread ... FAILED\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m305_a_test_can_expect_the_program_to_stop() {
    // Kept in Rust: it checks the test programs the compiler builds and how `strata test` runs them.
    // `expects panic("text")` passes only if the program stops while the test runs, saying the
    // text: an assert, a `panic` or (in `--debug`) a bounds check. Running to the end, or stopping
    // with other words, fails it. Each such test runs alone, so the tests after it still run, and
    // the stop it was declared to make is not printed when it passes.
    let dir = locate_test_dir("m305_stops");
    let src = "test \"first\" {\n    assert(1 + 1 == 2)\n}\n\n\
        test \"an assert\" expects panic(\"assert(n == 2) failed\") {\n    let n: i64 = 3\n    assert(n == 2)\n}\n\n\
        test \"a panic\" expects panic(\"café closed\") {\n    panic(\"the café closed\")\n}\n\n\
        test \"runs to its end\" expects panic(\"never\") {\n    assert(true)\n}\n\n\
        test \"other words\" expects panic(\"something else\") {\n    assert(1 == 2)\n}\n\n\
        test \"last\" {\n    assert(true)\n}\n";
    fs::write(dir.join("stops.str"), src).unwrap();
    for debug in [false, true] {
        let args: &[&str] = if debug { &["test", "stops.str", "--debug"] } else { &["test", "stops.str"] };
        let (code, out, err) = strata_in(&dir, None, args);
        assert_eq!(code, 1, "{err}");
        let run = out.split("\nfailures:\n").next().unwrap_or("");
        // A `--debug` stop writes the stack after its message: set aside here, and checked below.
        let shown: String = run
            .lines()
            .filter(|l| !(debug && (l.starts_with("the stack, innermost first:") || l.starts_with("    "))))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            shown,
            "test first ... ok\ntest an assert ... ok\ntest a panic ... ok\ntest runs to its end ... FAILED\n\
             stops.str:19: assert(1 == 2) failed\ntest other words ... FAILED\ntest last ... ok\n",
            "debug {debug}"
        );
        if debug {
            assert!(run.contains("stops.str:19: assert(1 == 2) failed\nthe stack, innermost first:\n    assertion.str:"), "{run}");
            assert!(run.contains("\n    stops.str:19\n"), "{run}");
        }
        assert!(out.contains("it ran to its end, but it expects the program to stop saying \"never\""), "{out}");
        assert!(out.contains("it stopped the program, as expected, but without the text \"something else\""), "{out}");
        assert!(out.contains("4 passed, 2 failed."), "{out}");
    }
    // A bounds check stops a `--debug` build.
    fs::write(dir.join("bounds.str"), "test \"past the end\" expects panic(\"bounds check failed\") {\n    var a: [3]i64 = [1, 2, 3]\n    var k: i64 = 3\n    a[k] = 4\n}\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["test", "bounds.str", "--debug"]);
    assert_eq!(code, 0, "{out}{err}");

    // The compiler marks such a test to run alone; run on its own, the program skips it.
    let request = strata::driver::BuildRequest {
        source: Some(src.to_string()),
        libraries: Some(strata::locate::Libraries::beside(&std_dir())),
        ..strata::driver::BuildRequest::new(dir.join("direct.str"), strata::driver::Product::Tests)
    };
    let result = strata::driver::build(&request).unwrap_or_else(|e| panic!("{e}"));
    let flags: Vec<(bool, Option<&str>)> = result.tests.iter().map(|t| (t.isolated, t.expects.as_deref())).collect();
    assert_eq!(flags[1], (true, Some("assert(n == 2) failed")));
    assert_eq!(flags[2], (true, Some("café closed")));
    assert_eq!(flags[0], (false, None));
    let exe = dir.join("direct.exe");
    fs::write(&exe, result.bytes().unwrap()).unwrap();
    let out = Command::new(&exe).env_remove("STRATA_TEST_RUNNER").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(text.contains("test an assert ... skipped: it expects the program to stop; `strata test` runs it alone\n"), "{text}");
    assert!(text.ends_with("test last ... ok\n2 test(s) passed, 4 skipped.\n"), "{text}");

    // The header is formatted as written, and a wrong one is explained.
    let (code, out, _) = strata_in(&dir, None, &["fmt", "stops.str"]);
    assert_eq!(code, 0);
    assert!(out.contains("test \"an assert\" expects panic(\"assert(n == 2) failed\") {"), "{out}");
    fs::write(dir.join("wrong.str"), "test \"t\" expects stop(\"x\") {\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["test", "wrong.str"]);
    assert_eq!(code, 1);
    assert!(err.contains("after `expects`, write `panic(\"text\")`"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug232_a_test_name_outside_ascii_prints_as_written() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    let dir = locate_test_dir("bug232_names");
    fs::write(dir.join("names.str"), "test \"café ☕\" {\n    assert(true)\n}\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["test", "names.str"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "test café ☕ ... ok\n1 test(s) passed.\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m306_strata_test_chooses_what_runs() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    // `strata test [file] [name]` runs the tests whose name holds `name`; `--list` lists them;
    // `--both` runs release and then `--debug`, naming each; `--json` writes a line a test;
    // `--timeout` sets the limit.
    let dir = locate_test_dir("m306_choose");
    let src = "use std.io\n\n\
        test \"parse a number\" {\n    io.println(\"parsing\")\n    assert(1 + 1 == 2)\n}\n\n\
        test \"parse a word\" {\n    assert(2 + 2 == 5)\n}\n\n\
        test \"print\" {\n    assert(true)\n}\n\n\
        test \"stops\" expects panic(\"stopped\") {\n    panic(\"stopped here\")\n}\n";
    fs::write(dir.join("choose.str"), src).unwrap();
    let (code, out, _) = strata_in(&dir, None, &["test", "choose.str", "number"]);
    assert_eq!((code, out.as_str()), (0, "parsing\ntest parse a number ... ok\n1 test(s) passed, 3 filtered out.\n"));
    let (code, out, _) = strata_in(&dir, None, &["test", "choose.str", "--list"]);
    assert_eq!((code, out.as_str()), (0, "parse a number\nparse a word\nprint\nstops\n"));
    let (_, out, _) = strata_in(&dir, None, &["test", "choose.str", "parse", "--list"]);
    assert_eq!(out, "parse a number\nparse a word\n");
    let (_, out, _) = strata_in(&dir, None, &["test", "choose.str", "stops", "--list", "--json"]);
    assert_eq!(out, "{\"name\":\"stops\",\"file\":\"choose.str\",\"expects\":\"stopped\"}\n");

    let (code, out, _) = strata_in(&dir, None, &["test", "choose.str", "--both"]);
    assert_eq!(code, 1);
    for build in ["release", "debug"] {
        assert!(out.contains(&format!("test parse a number [{build}] ... ok\n")), "{out}");
        assert!(out.contains(&format!("---- parse a word [{build}] (choose.str) ----\n")), "{out}");
    }
    assert!(out.ends_with("6 passed, 2 failed.\n"), "{out}");

    let (code, out, _) = strata_in(&dir, None, &["test", "choose.str", "--json"]);
    assert_eq!(code, 1);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert!(lines[0].starts_with("{\"name\":\"parse a number\",\"file\":\"choose.str\",\"mode\":\"release\",\"result\":\"passed\",\"cached\":false,\"time_ms\":"), "{out}");
    assert!(lines[0].ends_with(",\"output\":\"parsing\\n\",\"failure\":null,\"fixtures\":[]}"), "{out}");
    assert!(lines[1].contains("\"result\":\"failed\"") && lines[1].contains("\"failure\":\"the program ended with exit code 1\""), "{out}");
    assert!(lines[3].contains("\"name\":\"stops\"") && lines[3].contains("\"result\":\"passed\""), "{out}");

    for (args, said) in [
        (&["test", "choose.str", "--both", "--debug"][..], "'--both' runs the release build and then the '--debug' one"),
        (&["test", "choose.str", "--timeout", "0"][..], "--timeout takes a whole number of seconds above 0, not '0'"),
    ] {
        let (code, _, err) = strata_in(&dir, None, args);
        assert_ne!(code, 0);
        assert!(err.contains(said), "{err}");
    }

    fs::write(dir.join("forever.str"), "test \"forever\" {\n    var n: i64 = 0\n    loop { n +%= 1 }\n}\n\ntest \"after\" {\n    assert(true)\n}\n").unwrap();
    let (code, out, _) = strata_in(&dir, None, &["test", "forever.str", "--timeout", "1"]);
    assert_eq!(code, 1);
    assert!(out.contains("test forever ... FAILED\ntest after ... ok\n") && out.contains("it did not finish within 1 s"), "{out}");

    // In a project, the name is the only argument, and a file it leaves empty says nothing.
    let app = dir.join("app");
    regress_package(
        &app,
        "[package]\nname = \"app\"\n",
        &[
            ("src/main.str", "up fn main() -> i64 {\n    return 0\n}\n"),
            ("src/a.str", "test \"alpha one\" {\n    assert(true)\n}\n\ntest \"beta\" {\n    assert(true)\n}\n"),
            ("src/b.str", "test \"gamma\" {\n    assert(true)\n}\n"),
        ],
    );
    let (code, out, err) = strata_in(&app, None, &["test", "alpha"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(out, "test alpha one ... ok\n1 test(s) passed, 1 filtered out.\n");
    let (_, out, _) = strata_in(&app, None, &["test", "--list"]);
    assert!(out.contains("a.str: alpha one\n") && out.contains("a.str: beta\n") && out.contains("b.str: gamma\n"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug233_a_result_is_printed_when_its_test_ends() {
    // Kept in Rust: it watches when `strata test` prints each result, which only the harness can time.
    // A quick test's result comes out at once, not when the slow test after it ends.
    use std::io::BufRead;
    let dir = locate_test_dir("bug233_results");
    fs::write(dir.join("slow.str"), "test \"quick\" {\n    assert(true)\n}\n\ntest \"forever\" {\n    var n: i64 = 0\n    loop { n +%= 1 }\n}\n").unwrap();
    let started = std::time::Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_strata"))
        .args(["test", "slow.str", "--timeout", "4"])
        .current_dir(&dir)
        .env_remove("STRATA_HOME")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let at = started.elapsed();
    // The rest is read, so that the run can finish printing.
    let mut rest = String::new();
    let _ = std::io::Read::read_to_string(&mut reader, &mut rest);
    let _ = child.wait();
    assert_eq!(first, "test quick ... ok\n");
    assert!(at < std::time::Duration::from_secs(3), "the first result came after {at:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m307_std_testing_checks_blocks_folders_output_and_fixtures() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    // `testing.alloc` stops a free at the wrong size and fails a test that leaves blocks; a
    // test's folder goes when it passes and is kept, and named, when it fails; expected output is
    // written by `--update` and compared after; a fixture is read from the project's root and
    // reported.
    let dir = locate_test_dir("m307_testing");
    let app = dir.join("app");
    let tests = "use std.testing\nuse std.mem\nuse std.vec\nuse std.fs\n\n\
        test \"balanced\" {\n    let p = mem.alloc_bytes(&testing.alloc, 8)\n    mem.free_array[u8](&testing.alloc, p, 8)\n}\n\n\
        test \"wrong size\" {\n    let p = mem.alloc_bytes(&testing.alloc, 16)\n    mem.free_array[u8](&testing.alloc, p, 8)\n}\n\n\
        test \"leaks\" {\n    let _ = mem.alloc_bytes(&testing.alloc, 24)\n    let _ = mem.alloc_bytes(&testing.alloc, 8)\n}\n\n\
        test \"a vec\" {\n    var v = vec.Vec.new[i64](&testing.alloc)\n    loop i in 0..100 { v.push(i) }\n    v.free()\n}\n\n\
        test \"folder goes\" {\n    let d = testing.temp_dir()\n    assert(fs.is_dir(d))\n}\n\n\
        test \"folder stays\" {\n    let d = testing.temp_dir()\n    assert(!fs.is_dir(d))\n}\n\n\
        test \"output\" {\n    testing.expect_output(\"greeting\", \"hello\\nworld\\n\")\n}\n\n\
        test \"fixture\" {\n    let text = testing.fixture(\"data/in.txt\")\n    assert(text.len == 9)\n}\n";
    regress_package(
        &app,
        "[package]\nname = \"app\"\n",
        &[("src/main.str", "up fn main() -> i64 {\n    return 0\n}\n"), ("src/t.str", tests), ("data/in.txt", "line one\n")],
    );
    let (code, out, _) = strata_in(&app, None, &["test"]);
    assert_eq!(code, 1);
    let run = out.split("\nfailures:\n").next().unwrap_or("");
    assert_eq!(
        run,
        "test balanced ... ok\n\
         testing.alloc: a block of 16 bytes was freed as one of 8 bytes\ntest wrong size ... FAILED\n\
         testing.alloc: 2 block(s), 32 bytes, not given back by the end of the test\ntest leaks ... FAILED\n\
         test a vec ... ok\ntest folder goes ... ok\n\
         t.str:34: assert(!fs.is_dir(d)) failed\ntest folder stays ... FAILED\n\
         testing: there is no expected output at tests\\expected\\t\\greeting.txt; run `strata test --update` to write it\ntest output ... FAILED\n\
         test fixture ... ok\n4 passed, 4 failed.\n"
    );
    let kept = out.lines().find_map(|l| l.strip_prefix("its folder is kept: ")).expect("the kept folder is named");
    assert!(Path::new(kept).is_dir() && kept.ends_with("\\5"), "{kept}");
    let _ = fs::remove_dir_all(Path::new(kept).parent().unwrap());

    let (code, _, _) = strata_in(&app, None, &["test", "output", "--update"]);
    assert_eq!(code, 0);
    assert_eq!(fs::read_to_string(app.join("tests/expected/t/greeting.txt")).unwrap(), "hello\nworld\n");
    let (code, _, _) = strata_in(&app, None, &["test", "output", "--debug"]);
    assert_eq!(code, 0);
    fs::write(app.join("tests/expected/t/greeting.txt"), "hello\r\nthere\r\n").unwrap();
    let (code, out, _) = strata_in(&app, None, &["test", "output"]);
    assert_eq!(code, 1);
    assert!(out.contains("testing: the output differs from tests\\expected\\t\\greeting.txt at line 2\n    expected: there\n    got:      world\n"), "{out}");

    let (_, out, _) = strata_in(&app, None, &["test", "fixture", "--json"]);
    assert!(out.contains("\"result\":\"passed\"") && out.ends_with("\"fixtures\":[\"data/in.txt\"]}\n"), "{out}");
    let (_, out, _) = strata_in(&app, None, &["test", "nothing such"]);
    assert_eq!(out, "0 test(s) passed, 8 filtered out.\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m308_debug_builds_check_the_heap_casts_and_tags_and_show_the_stack() {
    // Kept in Rust: it runs programs that stop, and reads what the stop prints and how the process ends.
    // A `--debug` build: the heap stops a double free, a free at another size and a write after
    // a free, and fills fresh blocks with 0xCD; an integer made a misaligned `*u64` and a `match`
    // on a corrupt tag stop the program; each stop writes the stack, the program's own lines
    // included where the call between was inlined. A release build does none of it.
    let dir = locate_test_dir("m308_checks");
    let src = "use std.env\nuse std.mem\nuse std.str\n\n\
        type K = | A | B | C\n\n\
        fn release(p: ^u8, n: i64) {\n    mem.free_array[u8](&mem.heap, p, n)\n}\n\n\
        fn name(k: *K) -> i64 {\n    match k.* {\n        K.A => { return 1 }\n        K.B => { return 2 }\n        K.C => { return 3 }\n    }\n}\n\n\
        up fn main() -> i64 {\n    var args = env.args(&mem.heap)\n    let what = args.slice()[1]\n\
            let p = mem.alloc_bytes(&mem.heap, 16)\n\
            var words: [4]u64 = [0; 4]\n    let base = (&words[0]) as u64\n\
            if str.eq(what, \"fresh\") { return p[3] as i64 }\n\
            if str.eq(what, \"double\") {\n        release(p, 16)\n        release(p, 16)\n    }\n\
            if str.eq(what, \"size\") { release(p, 8) }\n\
            if str.eq(what, \"after\") {\n        release(p, 16)\n        p[5] = 7\n        loop i in 0..70 {\n            let q = mem.alloc_bytes(&mem.heap, 8)\n            release(q, 8)\n        }\n    }\n\
            if str.eq(what, \"fine\") {\n        release(p, 16)\n        loop i in 0..200 {\n            let q = mem.alloc_bytes(&mem.heap, 24)\n            release(q, 24)\n        }\n        let aligned = (base + 8) as *u64\n        aligned.* = 4\n        return aligned.* as i64\n    }\n\
            if str.eq(what, \"cast\") {\n        let bad = (base + 3) as *u64\n        return bad.* as i64\n    }\n\
            if str.eq(what, \"tag\") {\n        words[0] = 7\n        return name(base as *K)\n    }\n\
            return 0\n}\n";
    fs::write(dir.join("checks.str"), src).unwrap();
    // The line a piece of the source is on, its `nth` time.
    let line_of = |piece: &str, nth: usize| src.lines().enumerate().filter(|(_, l)| l.contains(piece)).nth(nth).map(|(i, _)| i + 1).unwrap();
    let free_line = line_of("mem.free_array", 0);
    let second_release = line_of("release(p, 16)", 1);
    let cast_line = line_of("let bad =", 0);
    let match_line = line_of("match k.*", 0);
    let call_line = line_of("return name(", 0);
    let build = |debug: bool, out: &str| {
        let mut args = vec!["build", "checks.str", "-o", out];
        if debug {
            args.push("--debug");
        }
        let (code, _, err) = strata_in(&dir, None, &args);
        assert_eq!(code, 0, "{err}");
    };
    build(true, "debug.exe");
    build(false, "release.exe");
    let run = |exe: &str, what: &str| {
        let out = Command::new(dir.join(exe)).arg(what).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"))
    };
    assert_eq!(run("debug.exe", "fresh").0, 0xCD);
    assert_eq!(run("debug.exe", "fine"), (4, String::new()));
    let (code, err) = run("debug.exe", "double");
    assert_eq!(code, 1);
    assert!(err.starts_with("heap: a block of 16 bytes was freed, and then freed again\nthe stack, innermost first:\n"), "{err}");
    // `release` is inlined into `main`: its own line, then the line that called it.
    assert!(err.ends_with(&format!("    checks.str:{free_line}\n    checks.str:{second_release}\n")), "{err}");
    let (code, err) = run("debug.exe", "size");
    assert_eq!(code, 1);
    assert!(err.starts_with("heap: a block of 16 bytes was freed as one of 8 bytes\n"), "{err}");
    let (code, err) = run("debug.exe", "after");
    assert_eq!(code, 1);
    assert!(err.starts_with("heap: a block of 16 bytes was written after it was freed, at byte 5; found when it was given back\n"), "{err}");
    let (code, err) = run("debug.exe", "cast");
    assert_eq!(code, 1);
    assert!(
        err.starts_with(&format!("misaligned pointer in main (checks.str:{cast_line}: an integer made a `*u64` with `as` must be a multiple of 8, its alignment)\n")),
        "{err}"
    );
    assert!(err.ends_with(&format!("the stack, innermost first:\n    checks.str:{cast_line}\n")), "{err}");
    let (code, err) = run("debug.exe", "tag");
    assert_eq!(code, 1);
    assert!(err.contains(&format!("checks.str:{match_line}: a `match` on K met a tag that is none of its variants)\n")), "{err}");
    assert!(err.ends_with(&format!("    checks.str:{match_line}\n    checks.str:{call_line}\n")), "{err}");
    // None of it in a release build.
    for what in ["double", "size", "after", "cast", "tag"] {
        let (_, err) = run("release.exe", what);
        assert!(!err.contains("heap:") && !err.contains("the stack"), "{what}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m309_strata_test_keeps_its_programs_and_passes() {
    // Kept in Rust: it checks `strata new` as a user runs it.
    // A file's test program is built again only when a source it is made from changes, and a
    // test that passed is not run again while its program and the fixtures it read are as they
    // were; a failure always runs. `--no-cache` uses neither.
    let dir = locate_test_dir("m309_cache");
    let app = dir.join("app");
    let tmp = dir.join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    regress_package(
        &app,
        "[package]\nname = \"app\"\n",
        &[
            ("src/main.str", "up fn main() -> i64 {\n    return 0\n}\n"),
            (
                "src/t.str",
                "use std.testing\n\ntest \"plain\" {\n    assert(1 + 1 == 2)\n}\n\n\
                 test \"fixture\" {\n    let text = testing.fixture(\"data/in.txt\")\n    assert(text.len == 9)\n}\n\n\
                 test \"fails\" {\n    assert(1 == 2)\n}\n",
            ),
            ("data/in.txt", "line one\n"),
        ],
    );
    let test = |args: &[&str]| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_strata"))
            .arg("test")
            .args(args)
            .current_dir(&app)
            .env_remove("STRATA_HOME")
            .env("TMP", &tmp)
            .env("TEMP", &tmp)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        text.split("\nfailures:\n").next().unwrap_or("").to_string()
    };
    let programs = || -> Vec<(PathBuf, std::time::SystemTime)> {
        let mut found: Vec<_> = fs::read_dir(tmp.join("strata-test-cache"))
            .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "exe")).collect())
            .unwrap_or_default();
        found.sort();
        found.into_iter().map(|p| { let t = fs::metadata(&p).unwrap().modified().unwrap(); (p, t) }).collect()
    };
    let first = test(&[]);
    assert_eq!(first, "test plain ... ok\ntest fixture ... ok\nt.str:13: assert(1 == 2) failed\ntest fails ... FAILED\n2 passed, 1 failed.\n");
    let built = programs();
    assert_eq!(built.len(), 1, "one program kept: {built:?}");
    // Nothing changed: the program as it was, both passes, the failure run again.
    assert_eq!(test(&[]), "test plain ... ok (cached)\ntest fixture ... ok (cached)\nt.str:13: assert(1 == 2) failed\ntest fails ... FAILED\n2 passed (2 cached), 1 failed.\n");
    assert_eq!(programs(), built, "the program was not written again");
    // A fixture changed: the test that read it runs.
    fs::write(app.join("data/in.txt"), "line two\n").unwrap();
    assert_eq!(test(&[]), "test plain ... ok (cached)\ntest fixture ... ok\nt.str:13: assert(1 == 2) failed\ntest fails ... FAILED\n2 passed (1 cached), 1 failed.\n");
    // `--no-cache` runs all of them.
    assert_eq!(test(&["--no-cache"]), first);
    // A source changed: the program is built again and everything runs.
    let mut source = fs::read_to_string(app.join("src/t.str")).unwrap();
    source.push_str("\ntest \"new\" {\n    assert(true)\n}\n");
    fs::write(app.join("src/t.str"), source).unwrap();
    assert_eq!(test(&[]), "test plain ... ok\ntest fixture ... ok\nt.str:13: assert(1 == 2) failed\ntest fails ... FAILED\ntest new ... ok\n3 passed, 1 failed.\n");
    let rebuilt = programs();
    assert_eq!(rebuilt.len(), 1);
    assert_ne!(rebuilt, built, "the program was built again");
    // A name and the other build keep to themselves.
    assert_eq!(test(&["new"]), "test new ... ok (cached)\n1 test(s) passed (1 cached), 3 filtered out.\n");
    assert_eq!(test(&["new", "--debug"]), "test new ... ok\n1 test(s) passed, 3 filtered out.\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug236_a_release_program_keeps_only_the_strings_its_code_uses() {
    // Kept in Rust: it runs the compiler as a user does and checks what it does.
    // The `--debug` heap's messages are in a `--debug` program, and not in a release one, whose
    // code that would print them is gone.
    let dir = locate_test_dir("bug236_strings");
    fs::write(
        dir.join("uses_heap.str"),
        "use std.mem\nuse std.vec\n\nup fn main() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    v.push(4)\n    let n = v.len\n    v.free()\n    return n\n}\n",
    )
    .unwrap();
    let mut sizes = Vec::new();
    for debug in [false, true] {
        let out = if debug { "debug.exe" } else { "release.exe" };
        let mut args = vec!["build", "uses_heap.str", "-o", out];
        if debug {
            args.push("--debug");
        }
        let (code, _, err) = strata_in(&dir, None, &args);
        assert_eq!(code, 0, "{err}");
        let bytes = fs::read(dir.join(out)).unwrap();
        let has = |text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
        assert_eq!(has("heap: a block of "), debug, "debug {debug}");
        assert_eq!(has("the stack, innermost first:"), debug, "debug {debug}");
        let run = Command::new(dir.join(out)).output().unwrap();
        assert_eq!(run.status.code(), Some(1));
        sizes.push(bytes.len());
    }
    assert!(sizes[0] < sizes[1], "{sizes:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m335_a_megakits_members_are_named_under_it_and_released_only_with_it() {
    // SPEC.md, megakits: a workspace of kits released as one. Its members' modules are
    // `kit.<megakit>.<member>.<module>` everywhere, members use one another by that name, a
    // program of the workspace too, and a member gives no version or dependencies of its own.
    let dir = locate_test_dir("m335_megakit");
    let (code, out, err) = strata_in(&dir, None, &["new", "demo", "--megakit"]);
    assert_eq!(code, 0, "{out}{err}");
    let mega = dir.join("demo");
    fs::write(mega.join("strata.toml"), "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nkind = \"megakit\"\n\n[workspace]\nmembers = [\"core\", \"render\", \"app\"]\n").unwrap();
    fs::create_dir_all(mega.join("render").join("src")).unwrap();
    fs::write(mega.join("render").join("strata.toml"), "[package]\nname = \"render\"\nkind = \"kit\"\n").unwrap();
    fs::write(
        mega.join("render").join("src").join("mesh.str"),
        "use kit.demo.core.core\n\nup fn doubled(a: i64, b: i64) -> i64 {\n    return core.add(a, b) * 2\n}\n\ntest \"doubled\" {\n    assert(doubled(1, 2) == 6)\n}\n",
    )
    .unwrap();
    fs::create_dir_all(mega.join("app").join("src")).unwrap();
    fs::write(mega.join("app").join("strata.toml"), "[package]\nname = \"app\"\nkind = \"exe\"\n").unwrap();
    fs::write(mega.join("app").join("src").join("main.str"), "use kit.demo.render.mesh\n\nup fn main() -> i64 {\n    return mesh.doubled(2, 3)\n}\n").unwrap();

    let (code, out, err) = strata_in(&mega, None, &["build"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(err.contains("Checking  kit demo.core") && err.contains("Checking  kit demo.render"), "{err}");
    let (code, out, err) = strata_in(&mega, None, &["test"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("test add ... ok") && out.contains("test doubled ... ok"), "{out}");
    let (code, out, err) = strata_in(&mega, None, &["run", "-p", "app"]);
    assert_eq!(code, 10, "{out}{err}");

    // One name for a module: not `kit.render.mesh`.
    fs::write(mega.join("app").join("src").join("short.str"), "use kit.render.mesh\n\nup fn main() -> i64 {\n    return mesh.doubled(1, 1)\n}\n").unwrap();
    let (code, out, err) = strata_in(&mega, None, &["check", "app/src/short.str"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("cannot resolve module 'kit.render.mesh'"), "{out}{err}");
    fs::remove_file(mega.join("app").join("src").join("short.str")).unwrap();

    // A member's version and dependencies are the megakit's.
    let member = mega.join("render").join("strata.toml");
    fs::write(&member, "[package]\nname = \"render\"\nkind = \"kit\"\nversion = \"2.0\"\n").unwrap();
    let (code, out, err) = strata_in(&mega, None, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("kit render is a member of megakit demo and has no version of its own: it is released as demo.render at the megakit's version"), "{err}");
    fs::write(&member, "[package]\nname = \"render\"\nkind = \"kit\"\n\n[dependencies]\njson = \"1.0\"\n").unwrap();
    let (code, out, err) = strata_in(&mega, None, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("are named once, in the megakit's own [dependencies]"), "{err}");
    fs::write(&member, "[package]\nname = \"render\"\nkind = \"kit\"\n").unwrap();

    // Released only with its megakit; a megakit is a workspace.
    let (code, out, err) = strata_in(&mega, None, &["kit", "pack", "render", "-o", "packed"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("render is a member of megakit demo and is released with it, as demo.render, not alone"), "{out}{err}");
    let lone = dir.join("lone");
    fs::create_dir_all(&lone).unwrap();
    fs::write(lone.join("strata.toml"), "[package]\nname = \"lone\"\nkind = \"megakit\"\n").unwrap();
    let (code, out, err) = strata_in(&lone, None, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("a megakit is a workspace of kits: list them in [workspace] members"), "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m336_a_megakit_is_packed_installed_and_taken_whole_or_in_part() {
    // SPEC.md, megakits: packed once, installed once, and taken whole (`demo = "1.0"`) or one member
    // (`"demo.core" = "1.0"`), which brings the members it imports and only the kits they use.
    let dir = locate_test_dir("m336_megakit");
    let store = dir.join("store");
    let put = |path: PathBuf, text: &str| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    put(dir.join("twice").join("strata.toml"), "[package]\nname = \"twice\"\nversion = \"1.0\"\nkind = \"kit\"\n");
    put(dir.join("twice").join("src").join("double.str"), "up fn twice(x: i64) -> i64 {\n    return x * 2\n}\n");
    let (code, out, err) = strata_with_store(&dir, &store, &["kit", "install", "twice"]);
    assert_eq!(code, 0, "{out}{err}");
    let mega = dir.join("demo");
    put(mega.join("strata.toml"), "[package]\nname = \"demo\"\nversion = \"1.0\"\nkind = \"megakit\"\n\n[workspace]\nmembers = [\"core\", \"render\", \"app\"]\n\n[dependencies]\ntwice = \"1.0\"\n");
    put(mega.join("core").join("strata.toml"), "[package]\nname = \"core\"\nkind = \"kit\"\n");
    put(mega.join("core").join("src").join("core.str"), "up fn add(a: i64, b: i64) -> i64 {\n    return a + b\n}\n");
    put(mega.join("render").join("strata.toml"), "[package]\nname = \"render\"\nkind = \"kit\"\n");
    put(mega.join("render").join("src").join("mesh.str"), "use kit.demo.core.core\nuse kit.twice.double\n\nup fn doubled(a: i64, b: i64) -> i64 {\n    return double.twice(core.add(a, b))\n}\n");
    put(mega.join("app").join("strata.toml"), "[package]\nname = \"app\"\nkind = \"exe\"\n");
    put(mega.join("app").join("src").join("main.str"), "use kit.demo.render.mesh\n\nup fn main() -> i64 {\n    return mesh.doubled(1, 1)\n}\n");

    let (code, out, err) = strata_with_store(&mega, &store, &["kit", "pack", ".", "-o", "../packed"]);
    assert_eq!(code, 0, "{out}{err}");
    let packed = fs::read_to_string(dir.join("packed").join("strata.toml")).unwrap();
    assert!(packed.contains("members = [\"core\", \"render\"]") && packed.contains("render = [\"core\"]") && packed.contains("render = [\"twice\"]"), "{packed}");
    assert!(!dir.join("packed").join("app").exists(), "a program member is not released");
    assert!(dir.join("packed").join("deps").join("twice").join("1.0").join("strata.toml").is_file());
    // BUG 266: its own folder is no release: its programs would go with it, and nothing would say
    // what each member needs.
    let (code, out, err) = strata_with_store(&dir, &store, &["kit", "install", "demo"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("is its workspace, not a pack: run `strata kit pack` in its folder"), "{out}{err}");
    assert!(!store.join("demo").exists());
    let (code, out, err) = strata_with_store(&dir, &store, &["kit", "install", "packed"]);
    assert_eq!(code, 0, "{out}{err}");
    let (_, listed, _) = strata_with_store(&dir, &store, &["kit", "list"]);
    assert!(listed.contains("demo 1.0\n  demo.core\n  demo.render (with core; kits twice)\n"), "{listed}");

    // Whole: every member. One member: it and what it imports, and no more.
    let program = |name: &str, deps: &str, body: &str| {
        let p = dir.join(name);
        put(p.join("strata.toml"), &format!("[package]\nname = \"{name}\"\nkind = \"exe\"\n\n[dependencies]\n{deps}\n"));
        put(p.join("src").join("main.str"), body);
        p
    };
    let whole = program("whole", "demo = \"1.0\"", "use kit.demo.render.mesh\n\nup fn main() -> i64 {\n    return mesh.doubled(2, 3)\n}\n");
    let (code, out, err) = strata_with_store(&whole, &store, &["run"]);
    assert_eq!(code, 10, "{out}{err}");
    let part = program("part", "\"demo.render\" = \"1.0\"", "use kit.demo.render.mesh\nuse kit.demo.core.core\n\nup fn main() -> i64 {\n    return mesh.doubled(1, 1) + core.add(0, 1)\n}\n");
    let (code, out, err) = strata_with_store(&part, &store, &["run"]);
    assert_eq!(code, 5, "{out}{err}");
    let small = program("small", "\"demo.core\" = \"1.0\"", "use kit.demo.render.mesh\n\nup fn main() -> i64 {\n    return mesh.doubled(1, 1)\n}\n");
    let (code, out, err) = strata_with_store(&small, &store, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("cannot resolve module 'kit.demo.render.mesh'"), "{out}{err}");
    put(small.join("src").join("main.str"), "use kit.twice.double\n\nup fn main() -> i64 {\n    return double.twice(1)\n}\n");
    let (code, out, err) = strata_with_store(&small, &store, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("cannot resolve module 'kit.twice.double'"), "{out}{err}");
    // One version of a megakit, whichever members are taken.
    let two = program("two", "\"demo.core\" = \"1.0\"\n\"demo.render\" = \"0.9\"", "up fn main() -> i64 {\n    return 0\n}\n");
    let (code, out, err) = strata_with_store(&two, &store, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("a program has one version of a kit"), "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}

/// Copy the folder `from` into `to`, leaving out any `build` folder.
fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            if entry.file_name() != "build" {
                copy_folder(&path, &to.join(entry.file_name()));
            }
        } else {
            fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

#[test]
fn test_m337_the_plane_megakit_is_released_and_used_whole_or_by_a_member() {
    // `examples/megakit`: `plane`, three kits each using the one before, and a program beside
    // them. Built and tested where it is written, packed, installed, and used from the store by a
    // program taking it whole and one taking one member.
    let dir = locate_test_dir("m337_plane");
    let store = dir.join("store");
    let plane = dir.join("plane");
    copy_folder(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples").join("megakit"), &plane);
    let (code, out, err) = strata_with_store(&plane, &store, &["test", "--both"]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, out, err) = strata_with_store(&plane, &store, &["run", "-p", "demo"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("..##########...#######.."), "{out}");

    let (code, out, err) = strata_with_store(&plane, &store, &["kit", "pack", ".", "-o", "../packed"]);
    assert_eq!(code, 0, "{out}{err}");
    let packed = fs::read_to_string(dir.join("packed").join("strata.toml")).unwrap();
    assert!(packed.contains("point = []\nshape = [\"point\"]\ndraw = [\"point\", \"shape\"]"), "{packed}");
    let (code, out, err) = strata_with_store(&dir, &store, &["kit", "install", "packed"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(err.contains("Installed  plane 1.0"), "{err}");

    let program = |name: &str, deps: &str, body: &str| {
        let p = dir.join(name);
        fs::create_dir_all(p.join("src")).unwrap();
        fs::write(p.join("strata.toml"), format!("[package]\nname = \"{name}\"\nkind = \"exe\"\n\n[dependencies]\n{deps}\n")).unwrap();
        fs::write(p.join("src").join("main.str"), body).unwrap();
        p
    };
    // The whole: every member.
    let whole = program(
        "whole",
        "plane = \"1.0\"",
        "use std.mem\nuse std.vec\nuse kit.plane.draw.draw\nuse kit.plane.point.point\nuse kit.plane.shape.shape\n\nup fn main() -> i64 {\n    var out = vec.Vec.new[u8](&mem.heap)\n    defer out.free()\n    let r = shape.Rect { at: point.Point { x: 0, y: 0 }, w: 1, h: 1 }\n    let c = shape.Circle { centre: point.Point { x: 9, y: 9 }, r: 0 }\n    draw.picture(r, c, 3, 3, &out)\n    var marks: i64 = 0\n    loop i in 0..out.len {\n        if out.ptr[i] == '#' { marks += 1 }\n    }\n    return marks\n}\n",
    );
    let (code, out, err) = strata_with_store(&whole, &store, &["run"]);
    assert_eq!(code, 4, "{out}{err}");
    // One member: `point`, which uses no other.
    let part = program("part", "\"plane.point\" = \"1.0\"", "use kit.plane.point.point\n\nup fn main() -> i64 {\n    return point.dist2(point.Point { x: 0, y: 0 }, point.Point { x: 3, y: 4 })\n}\n");
    let (code, out, err) = strata_with_store(&part, &store, &["run"]);
    assert_eq!(code, 25, "{out}{err}");
    // A member it did not take is not there for it.
    fs::write(part.join("src").join("main.str"), "use kit.plane.shape.shape\n\nup fn main() -> i64 {\n    return 0\n}\n").unwrap();
    let (code, out, err) = strata_with_store(&part, &store, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("cannot resolve module 'kit.plane.shape.shape'"), "{out}{err}");
    // Two versions of the megakit, by two members.
    fs::write(part.join("strata.toml"), "[package]\nname = \"part\"\nkind = \"exe\"\n\n[dependencies]\n\"plane.point\" = \"1.0\"\n\"plane.draw\" = \"2.0\"\n").unwrap();
    let (code, out, err) = strata_with_store(&part, &store, &["build"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("uses kit plane.draw 2.0, but part uses plane 1.0; a program has one version of a kit"), "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m338_an_archive_kit_zip_writes_is_read_by_windows_own_tar() {
    // `kit.compress.zip`'s archives as another reader sees them: Windows' own `tar.exe` (bsdtar,
    // which reads ZIP) lists and extracts one made plainly and one with ZIP64's records. Its local
    // headers, versions and extra fields are what that reader trusts, as Strata's reader does not.
    let tar = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string())).join("System32").join("tar.exe");
    if !tar.is_file() {
        eprintln!("skipped: this Windows has no tar.exe");
        return;
    }
    let dir = locate_test_dir("m338_zip");
    for zip64 in [false, true] {
        let src = format!(
            "use std.fs\nuse std.mem\nuse kit.compress.zip\n\nup fn main() -> i64 {{\n    var w = zip.Writer.new(&mem.heap)\n    defer w.free()\n    w.zip64 = {zip64}\n    w.add(\"hello.txt\", \"hello from strata, hello from strata, hello from strata\", true)\n    w.add_dir(\"sub/\")\n    w.add(\"sub/raw.txt\", \"stored as it is\", false)\n    let bytes = w.finish()\n    let n = fs.write_file(\"out.zip\", bytes.ptr[0..bytes.len]) catch -1\n    return if n == bytes.len {{ 0 }} else {{ 1 }}\n}}\n"
        );
        fs::write(dir.join("make.str"), src).unwrap();
        let (code, out, err) = strata_in(&dir, None, &["run", "make.str"]);
        assert_eq!(code, 0, "{out}{err}");
        let listed = Command::new(&tar).args(["-tf", "out.zip"]).current_dir(&dir).output().unwrap();
        let names = String::from_utf8_lossy(&listed.stdout).replace("\r\n", "\n");
        assert!(listed.status.success(), "zip64 {zip64}: {}", String::from_utf8_lossy(&listed.stderr));
        assert_eq!(names, "hello.txt\nsub/\nsub/raw.txt\n", "zip64 {zip64}");
        let into = dir.join(if zip64 { "x64" } else { "x" });
        fs::create_dir_all(&into).unwrap();
        let extracted = Command::new(&tar).args(["-xf", "../out.zip"]).current_dir(&into).output().unwrap();
        assert!(extracted.status.success(), "zip64 {zip64}: {}", String::from_utf8_lossy(&extracted.stderr));
        assert_eq!(fs::read_to_string(into.join("hello.txt")).unwrap(), "hello from strata, hello from strata, hello from strata");
        assert_eq!(fs::read_to_string(into.join("sub").join("raw.txt")).unwrap(), "stored as it is");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug262_one_file_of_a_project_reports_the_projects_manifest_error() {
    // A file of a project sees what the project sees: a manifest it cannot read is its error too,
    // not an import that seems to be missing.
    let dir = locate_test_dir("bug262_manifest");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("strata.toml"), "[package]\nname = \"game\"\nkindd = \"x\"\n").unwrap();
    fs::write(dir.join("src").join("main.str"), "up fn main() -> i64 {\n    return 0\n}\n").unwrap();
    for command in ["build", "check", "test"] {
        let (code, out, err) = strata_in(&dir, None, &[command, "src/main.str"]);
        assert_eq!(code, 1, "{command}: {out}{err}");
        assert!(format!("{out}{err}").contains("unknown setting `kindd` in [package]"), "{command}: {out}{err}");
    }
    // A workspace's own manifest makes no project of a file beside it.
    fs::write(dir.join("strata.toml"), "[workspace]\nmembers = []\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["check", "src/main.str"]);
    assert_eq!(code, 0, "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug237_testing_alloc_says_a_block_was_freed_twice() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    let dir = locate_test_dir("bug237_twice");
    fs::write(
        dir.join("twice.str"),
        "use std.testing\nuse std.mem\n\ntest \"twice\" {\n    let p = mem.alloc_bytes(&testing.alloc, 8)\n    mem.free_array[u8](&testing.alloc, p, 8)\n    mem.free_array[u8](&testing.alloc, p, 8)\n}\n",
    )
    .unwrap();
    let (code, out, _) = strata_in(&dir, None, &["test", "twice.str"]);
    assert_eq!(code, 1);
    assert!(out.starts_with("testing.alloc: a block was freed twice\ntest twice ... FAILED\n"), "{out}");
    // BUG 259: the freed block is held back from the heap, so `--debug`, whose heap fills a freed
    // block, says the same; and so does a block freed twice after others were freed between.
    let (code, out, _) = strata_in(&dir, None, &["test", "twice.str", "--debug"]);
    assert_eq!(code, 1);
    // `--debug` shows the stack between the message and the test's result.
    assert!(out.starts_with("testing.alloc: a block was freed twice\n") && out.contains("test twice ... FAILED\n"), "{out}");
    fs::write(
        dir.join("between.str"),
        "use std.testing\nuse std.mem\n\ntest \"between\" {\n    let p = mem.alloc_bytes(&testing.alloc, 8)\n    mem.free_array[u8](&testing.alloc, p, 8)\n    loop i in 0..40 {\n        let q = mem.alloc_bytes(&testing.alloc, 8)\n        mem.free_array[u8](&testing.alloc, q, 8)\n    }\n    mem.free_array[u8](&testing.alloc, p, 8)\n}\n\ntest \"many freed, none kept\" {\n    loop i in 0..200 {\n        let q = mem.alloc_bytes(&testing.alloc, 24)\n        mem.free_array[u8](&testing.alloc, q, 24)\n    }\n}\n",
    )
    .unwrap();
    for debug in [false, true] {
        let args: &[&str] = if debug { &["test", "between.str", "--debug"] } else { &["test", "between.str"] };
        let (code, out, _) = strata_in(&dir, None, args);
        assert_eq!(code, 1, "{out}");
        assert!(out.starts_with("testing.alloc: a block was freed twice\n") && out.contains("test between ... FAILED\n"), "{out}");
        assert!(out.contains("test many freed, none kept ... ok"), "{out}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m300_a_test_that_stops_fails_alone_and_the_rest_run() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    // A failed assert and a crash each fail their own test; the program starts again at the next
    // one; what a test prints stays with it; the failures are listed again at the end.
    let dir = locate_test_dir("m300_stops");
    let src = "use std.io\n\
        test \"prints\" { io.println(\"from prints\") }\n\
        test \"fails\" {\n    io.println(\"before the assert\")\n    assert(1 == 2)\n}\n\
        test \"after the assert\" { }\n\
        test \"crashes\" {\n    let p = (16 as i64) as *i64\n    p.* = 1\n}\n\
        test \"after the crash\" { io.println(\"still here\") }\n";
    fs::write(dir.join("stops.str"), src).unwrap();
    for debug in [false, true] {
        let args: &[&str] = if debug { &["test", "stops.str", "--debug"] } else { &["test", "stops.str"] };
        let (code, out, err) = strata_in(&dir, None, args);
        assert_eq!(code, 1, "{out}{err}");
        let out = without_stacks(&out);
        let expected_start = "from prints\ntest prints ... ok\nbefore the assert\nstops.str:5: assert(1 == 2) failed\ntest fails ... FAILED\ntest after the assert ... ok\ntest crashes ... FAILED\nstill here\ntest after the crash ... ok\n\nfailures:\n\n";
        assert!(out.starts_with(expected_start), "debug {debug}:\n{out}");
        assert!(out.contains("---- fails (stops.str) ----\nbefore the assert\nstops.str:5: assert(1 == 2) failed\nthe program ended with exit code 1\n"), "{out}");
        assert!(out.contains("---- crashes (stops.str) ----\nthe program crashed with STATUS_ACCESS_VIOLATION (0xC0000005)\n"), "{out}");
        assert!(out.ends_with("3 passed, 2 failed.\n"), "{out}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m300_a_test_that_reaches_a_module_var_runs_alone() {
    // Kept in Rust: it checks the test programs the compiler builds and how `strata test` runs them.
    // The compiler says which tests need a process of their own: those reaching a module-level
    // `var` of the program, directly or through a call. A `let`, and the state `std` keeps for
    // itself (the heap, through a `Vec`), do not count.
    let src = "use std.mem\nuse std.vec\n\n\
        var count: i64 = 0\nlet LIMIT: i64 = 3\n\n\
        fn bump() {\n    count += 1\n}\n\n\
        test \"writes the var\" {\n    count = 5\n}\n\
        test \"reads the var\" {\n    assert(count >= 0)\n}\n\
        test \"through a call\" {\n    bump()\n}\n\
        test \"a constant\" {\n    assert(LIMIT == 3)\n}\n\
        test \"std's state\" {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    v.push(LIMIT)\n}\n";
    let request = strata::driver::BuildRequest {
        source: Some(src.to_string()),
        libraries: Some(strata::locate::Libraries::beside(&std_dir())),
        ..strata::driver::BuildRequest::new(std::env::temp_dir().join("strata_m300_vars").join("main.str"), strata::driver::Product::Tests)
    };
    let result = strata::driver::build(&request).unwrap_or_else(|e| panic!("{e}"));
    let flags: Vec<(&str, bool)> = result.tests.iter().map(|t| (t.name.as_str(), t.isolated)).collect();
    assert_eq!(
        flags,
        vec![("writes the var", true), ("reads the var", true), ("through a call", true), ("a constant", false), ("std's state", false)]
    );
}

#[test]
fn test_bug229_a_test_reaching_a_var_through_a_function_value_runs_alone() {
    // Kept in Rust: it checks the test programs the compiler builds and how `strata test` runs them.
    // A module `var` reached through a function value or an interface method counts as much as
    // one reached by a direct call: such a test runs in a process of its own, so two tests that
    // each expect to bump the count from zero both pass.
    let src = "use std.io\n\n\
        var count: i64 = 0\n\n\
        fn bump() -> i64 {\n    count += 1\n    return count\n}\n\n\
        fn call_it(f: fn() -> i64) -> i64 {\n    return f()\n}\n\n\
        type Tally = { unused: i64 = 0 }\n\n\
        fn Tally.write_str(self: *Tally, s: str) -> i64 {\n    count += s.len\n    return s.len\n}\n\n\
        fn send(w: io.Writer, s: str) -> i64 {\n    return w.write_str(s)\n}\n\n\
        test \"through a value\" {\n    assert(call_it(bump) == 1)\n}\n\
        test \"through a value again\" {\n    assert(call_it(bump) == 1)\n}\n\
        test \"through an interface\" {\n    var t = Tally {}\n    assert(send(&t, \"abc\") == 3 && count == 3)\n}\n\
        test \"neither\" {\n    assert(2 + 2 == 4)\n}\n";
    let request = strata::driver::BuildRequest {
        source: Some(src.to_string()),
        libraries: Some(strata::locate::Libraries::beside(&std_dir())),
        ..strata::driver::BuildRequest::new(std::env::temp_dir().join("strata_bug229").join("main.str"), strata::driver::Product::Tests)
    };
    let result = strata::driver::build(&request).unwrap_or_else(|e| panic!("{e}"));
    let flags: Vec<(&str, bool)> = result.tests.iter().map(|t| (t.name.as_str(), t.isolated)).collect();
    assert_eq!(
        flags,
        vec![("through a value", true), ("through a value again", true), ("through an interface", true), ("neither", false)]
    );
    let dir = locate_test_dir("bug229");
    fs::write(dir.join("leak.str"), src).unwrap();
    for args in [&["test", "leak.str"][..], &["test", "leak.str", "--debug"][..]] {
        let (code, out, err) = strata_in(&dir, None, args);
        assert_eq!(code, 0, "{out}{err}");
        assert!(out.contains("4 test(s) passed."), "{out}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m300_a_project_runs_its_files_in_parallel_and_reports_in_order() {
    // Kept in Rust: it checks `strata test` as a user runs it.
    // Several files with tests: their results come in the files' order whatever order they
    // finish in, a failure is counted, and a file that does not build stops only its own tests.
    let dir = locate_test_dir("m300_project");
    let app = dir.join("app");
    let mut files = vec![("src/main.str".to_string(), "up fn main() -> i64 {\n    return 0\n}\n".to_string())];
    for k in 0..6 {
        let body = if k == 2 { "    assert(1 == 2)" } else { "    assert(true)" };
        files.push((format!("src/f{k}.str"), format!("test \"t{k}\" {{\n{body}\n}}\n")));
    }
    files.push(("src/zz_broken.str".to_string(), "test \"never\" {\n    assert(missing)\n}\n".to_string()));
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    regress_package(&app, "[package]\nname = \"app\"\n", &refs);
    let (code, out, err) = strata_in(&app, None, &["test"]);
    assert_eq!(code, 1, "{out}{err}");
    let lines: Vec<&str> = out.lines().filter(|l| l.starts_with("test ")).collect();
    assert_eq!(lines, vec!["test t0 ... ok", "test t1 ... ok", "test t2 ... FAILED", "test t3 ... ok", "test t4 ... ok", "test t5 ... ok"], "{out}");
    assert!(out.ends_with("5 passed, 1 failed, 1 file(s) did not build.\n"), "{out}");
    assert!(err.contains("undefined symbol 'missing'"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m299_source_in_memory_builds_as_its_file_would() {
    // Kept in Rust: the language and its code generation, checked by running what the compiler builds.
    // A program held in memory, named `main.str` in a folder where that file does not exist but
    // a module it imports does. It builds, its tests build and run, a mistake in it is reported
    // under its name, and the program is byte for byte the one its file would make.
    let dir = std::env::temp_dir().join(format!("strata_m299_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("helper.str"), "up fn seven() -> i64 {\n    return 7\n}\n").unwrap();
    let entry = dir.join("main.str");
    let src = "use std.io\nuse helper\n\nup fn main() -> i64 {\n    io.println_i64(helper.seven())\n    return 0\n}\n\ntest \"seven\" {\n    assert(helper.seven() == 7)\n}\n";

    let from_memory = strata::compile_source(&entry, src, Some(std_dir()), false).unwrap_or_else(|e| panic!("{e}"));
    assert!(!entry.exists(), "building from memory wrote the entry file");
    fs::write(&entry, src).unwrap();
    let from_file = compile_file(&entry, Some(std_dir())).unwrap_or_else(|e| panic!("{e}"));
    assert!(from_memory.link.exe_bytes == from_file.link.exe_bytes, "the program from memory differs from its file's");
    fs::remove_file(&entry).unwrap();

    let tests = strata::compile_tests_source(&entry, src, Some(std_dir()), true).unwrap_or_else(|e| panic!("{e}"));
    let exe = dir.join("tests.exe");
    fs::write(&exe, &tests.link.exe_bytes).unwrap();
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"), "test seven ... ok\n1 test(s) passed.\n");

    let wrong = "up fn main() -> i64 {\n    return missing\n}\n";
    let e = strata::check_source(&entry, wrong, Some(std_dir())).expect_err("an undefined symbol");
    assert!(e.to_string().contains("main.str") && e.to_string().contains("undefined symbol 'missing'"), "{e}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m299_commands_read_source_from_standard_input() {
    // Kept in Rust: it checks `strata check`, `strata test` as a user runs them.
    // `-` for the file: `run`, `test` and `check` take the source from standard input, as
    // `stdin.str` in the current folder, and write no file for it; `build` needs `-o`.
    let dir = std::env::temp_dir().join(format!("strata_m299_stdin_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let piped = |args: &[&str], input: &str| -> (i32, String, String) {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_strata"))
            .args(args)
            .current_dir(&dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
            String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
        )
    };
    let program = "use std.io\n\nup fn main() -> i64 {\n    io.println(\"piped\")\n    return 3\n}\n\ntest \"adds\" {\n    assert(1 + 1 == 2)\n}\n";
    assert_eq!(piped(&["run", "-"], program).0, 3);
    assert_eq!(piped(&["run", "-"], program).1, "piped\n");
    let (code, out, _) = piped(&["test", "-", "--debug"], program);
    assert_eq!((code, out.as_str()), (0, "test adds ... ok\n1 test(s) passed.\n"));
    let (code, out, _) = piped(&["check", "-"], program);
    assert_eq!(code, 0);
    assert!(out.contains("standard input"), "{out}");
    let (code, _, err) = piped(&["check", "-"], "up fn main() -> i64 {\n    return missing\n}\n");
    assert_eq!(code, 1);
    assert!(err.contains("stdin.str:2:"), "{err}");
    let (code, _, err) = piped(&["build", "-"], program);
    assert_eq!(code, 2);
    assert!(err.contains("give one with -o"), "{err}");
    let (code, _, err) = piped(&["build", "-", "-o", "piped.exe"], program);
    assert_eq!(code, 0, "{err}");
    assert!(dir.join("piped.exe").exists());
    assert!(!dir.join("stdin.str").exists(), "a file was written for the source");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m299_a_test_program_builds_in_time_linear_in_its_tests() {
    // Kept in Rust: it times the compiler from outside.
    // Test programs of 1,000 and 10,000 small tests, generated and built in memory: ten times the
    // tests must not take much more than ten times as long (the runner the compiler writes calls
    // every test from one function, where a pass that grew faster would show). The limit is
    // generous, for a busy machine; the times are printed for the record of how test builds scale (ROADMAP, M299).
    let generate = |n: usize| {
        let mut src = String::from("use std.mem\nuse std.vec\n\n");
        for i in 0..n {
            let k = i % 17 + 3;
            src.push_str(&format!(
                "test \"t{i}\" {{\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    loop k in 0..{k} {{ v.push(k * {i}) }}\n    assert(v.len == {k})\n}}\n\n"
            ));
        }
        src
    };
    let entry = std::env::temp_dir().join("strata_m299_scale").join("main.str");
    let build = |n: usize| {
        let src = generate(n);
        let started = std::time::Instant::now();
        strata::compile_tests_source(&entry, &src, Some(std_dir()), false).unwrap_or_else(|e| panic!("{e}"));
        started.elapsed().as_secs_f64()
    };
    let _ = build(100);
    let small = build(1_000);
    let large = build(10_000);
    eprintln!("built in memory: 1,000 tests {:.0} ms, 10,000 tests {:.0} ms", small * 1000.0, large * 1000.0);
    assert!(large < small * 20.0, "10,000 tests took {large:.2} s against {small:.2} s for 1,000");
}


#[test]
fn test_t11_a_files_tests_are_a_module_of_their_own() {
    // Kept in Rust: it builds a file two ways, as a program uses it and as its own tests run, and
    // checks what each loads.
    // `test use` and `test fn` belong to the file's tests (REFERENCE.md §11): in the file's own
    // test build they are a module after everything else, which sees the file's private items and
    // may import a module that imports the file; a program that uses the file never loads them.
    let dir = locate_test_dir("t11_tests_apart");
    fs::write(
        dir.join("a.str"),
        "test use b\n\ntype Counter = { n: i64 }\n\nfn Counter.bump(self: *Counter) {\n    self.n += 1\n}\n\n\
         fn secret() -> i64 {\n    return 21\n}\n\nup fn value() -> i64 {\n    return secret()\n}\n\n\
         test fn doubled() -> i64 {\n    return b.twice()\n}\n\n\
         test \"the tests see private items and import what imports the file\" {\n    var c = Counter { n: 1 }\n    c.bump()\n    \
         assert(c.n == 2 && secret() == 21 && doubled() == 42)\n}\n",
    )
    .unwrap();
    fs::write(dir.join("b.str"), "use a\n\nup fn twice() -> i64 {\n    return a.value() * 2\n}\n").unwrap();
    fs::write(dir.join("prog.str"), "use a\n\nup fn main() -> i64 {\n    return a.value() - 21\n}\n").unwrap();
    for build in [&["test", "a.str"][..], &["test", "a.str", "--debug"][..]] {
        let (code, out, err) = strata_in(&dir, None, build);
        assert_eq!(code, 0, "{build:?}: {out}{err}");
        assert!(out.contains("1 test(s) passed."), "{out}");
    }
    // A program that uses `a` never loads `b`: here `b` could not be compiled at all.
    fs::write(dir.join("b.str"), "use a\n\nup fn twice() -> i64 {\n    return \"not a number\"\n}\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "prog.str"]);
    assert_eq!(code, 0, "{out}{err}");
    // Nor is a `test fn` there for the rest of the file.
    fs::write(dir.join("c.str"), "test fn helper() -> i64 {\n    return 1\n}\n\nup fn main() -> i64 {\n    return helper()\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["build", "c.str", "-o", "c.exe"]);
    assert_ne!(code, 0);
    assert!(err.contains("helper"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_t11_test_items_are_written_and_refused_as_the_grammar_says() {
    // Kept in Rust: what the formatter writes and what the compiler refuses.
    let src = "test use std.mem\n\ntest fn helper() -> i64 {\n    return 1\n}\n\ntest \"t\" {\n    assert(helper() == 1)\n}\n";
    assert_eq!(format_source(src, "a.str").unwrap(), src);
    let up = check_snippet_error("t11_up", "test up fn f() {\n}\n");
    assert!(up.contains("a `test` item belongs to the file's tests, which nothing imports: it cannot be `up`"), "{up}");
    let what = check_snippet_error("t11_what", "test assert(true)\n");
    assert!(what.contains("`test` goes before a test's name"), "{what}");
    let snode = check_snippet_error("t11_snode", "snode s {\n    test fn f() {\n    }\n}\n");
    assert!(snode.contains("a `test` function goes outside it"), "{snode}");
}

#[test]
fn test_m316_a_run_can_be_a_mutant_and_tests_report_what_they_reach() {
    // Kept in Rust: it checks how `strata test` runs a program and what it reports, from outside.
    // The runner's room for mutation testing (REFERENCE.md §11): `--mutant n` reaches the program
    // as `std.testrun.mutant`; passes are kept for each mutant apart; and a program that records
    // the points of its code each test reaches reports them, in `--json`, however many there are.
    let dir = locate_test_dir("m316_room");
    let src = "test use std.testrun\n\n\
        test var points: [8]u8 = [0; 8]\n\
        test var many: [100000]u8 = [0; 100000]\n\n\
        test fn record(p: i64) {\n    testrun.reached = ^points[0]\n    testrun.reached_count = 8\n    points[p] = 1\n}\n\n\
        test \"reaches two and five\" {\n    record(2)\n    record(5)\n}\n\n\
        test \"reaches a third of many\" {\n    testrun.reached = ^many[0]\n    testrun.reached_count = 100000\n    \
        loop i in 0..100000 {\n        if i % 3 == 0 { many[i] = 1 }\n    }\n}\n\n\
        test \"is the mutant asked for\" {\n    assert(testrun.mutant == 3)\n}\n";
    fs::write(dir.join("room.str"), src).unwrap();
    let (code, out, err) = strata_in(&dir, None, &["test", "room.str", "--json", "--no-cache"]);
    assert_eq!(code, 1, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].contains("\"result\":\"passed\"") && lines[0].ends_with(",\"reached\":[2,5]}"), "{}", lines[0]);
    let many = lines[1].split("\"reached\":[").nth(1).expect("the points reached").trim_end_matches("]}");
    let points: Vec<u64> = many.split(',').map(|p| p.parse().unwrap()).collect();
    assert_eq!(points.len(), 33334);
    assert!(points.iter().enumerate().all(|(k, &p)| p == 3 * k as u64));
    // A program that records nothing says nothing of it.
    assert!(lines[2].contains("\"result\":\"failed\"") && !lines[2].contains("reached"), "{}", lines[2]);

    // The mutant asked for, and its passes kept apart from the program's own.
    let (code, out, err) = strata_in(&dir, None, &["test", "room.str", "--mutant", "3", "--cache"]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, out, _) = strata_in(&dir, None, &["test", "room.str", "--mutant", "3", "--cache"]);
    assert_eq!(code, 0);
    assert!(out.ends_with("3 test(s) passed (3 cached).\n"), "{out}");
    let (code, out, _) = strata_in(&dir, None, &["test", "room.str", "--cache"]);
    assert_eq!(code, 1);
    assert!(out.contains("test is the mutant asked for ... FAILED"), "{out}");
    let (code, _, err) = strata_in(&dir, None, &["test", "room.str", "--mutant", "x"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--mutant takes a whole number from 0 to 9223372036854775807, not 'x'"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug241_a_small_debug_program_writes_its_stack() {
    // Kept in Rust: it checks the line table the compiler fills, through what a stopping program prints.
    // Pruning unreached functions renumbered them but not `std.trace.stop`, so the line table was
    // filled for whatever function had stop's old number, or, in a program small enough that none
    // had, left empty: a stop wrote no stack.
    let dir = locate_test_dir("bug241_stack");
    fs::write(dir.join("t.str"), "test \"alone\" {\n    assert(1 == 2)\n}\n").unwrap();
    let (code, out, _) = strata_in(&dir, None, &["test", "t.str", "--debug"]);
    assert_eq!(code, 1);
    assert!(out.contains("t.str:2: assert(1 == 2) failed\nthe stack, innermost first:\n    assertion.str:"), "{out}");
    assert!(out.contains("\n    t.str:2\n"), "{out}");
    fs::write(dir.join("main.str"), "fn go(n: i64) {\n    if n > 2 { panic(\"too far\") }\n}\n\nup fn main() -> i64 {\n    go(5)\n    return 0\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["run", "main.str", "--debug"]);
    assert_eq!(code, 1);
    assert!(err.contains("panic at main.str:2: too far\nthe stack, innermost first:\n    main.str:2\n"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug242_a_mutant_number_is_one_the_program_can_hold() {
    // Kept in Rust: it checks `strata test`'s options and what reaches the test program.
    // `--mutant` took any `u64`, which the program, keeping it in an `i64`, read as a negative
    // number or, under `--debug`, stopped on before any test ran.
    let dir = locate_test_dir("bug242_mutant");
    fs::write(dir.join("t.str"), "use std.testrun\nuse std.io\n\ntest \"which\" {\n    io.println_i64(testrun.mutant)\n}\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["test", "t.str", "--both", "--mutant", "9223372036854775807"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(out.matches("9223372036854775807").count(), 2, "{out}");
    let (code, _, err) = strata_in(&dir, None, &["test", "t.str", "--mutant", "9223372036854775808"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--mutant takes a whole number from 0 to 9223372036854775807, not '9223372036854775808'"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m318_strata_rails_starts_the_rails_beside_it_or_says_how_to_get_it() {
    // Kept in Rust: it checks the compiler's own commands, run as programs from a folder of their own.
    let bin = Path::new(env!("CARGO_BIN_EXE_strata"));
    // The build: the library's stamp, the same in every program built on it.
    let out = Command::new(bin).args(["version", "--build"]).output().unwrap();
    let build = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(build, strata::BUILD);
    assert!(build.len() == 16 && build.chars().all(|c| c.is_ascii_hexdigit()), "{build}");
    let out = Command::new(bin).arg("version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("strata {}", env!("CARGO_PKG_VERSION")));

    // A compiler with no rails beside it says how to get it.
    let dir = locate_test_dir("m318_rails");
    let alone = dir.join("bin");
    fs::create_dir_all(&alone).unwrap();
    fs::copy(bin, alone.join("strata.exe")).unwrap();
    let out = Command::new(alone.join("strata.exe")).args(["rails", "light", "a.str"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("strata rails needs strata-rails.exe beside strata.exe"), "{err}");
    assert!(err.contains("'cargo build --release' in the compiler's workspace makes both"), "{err}");

    // With one beside it, `strata rails` starts it with the same arguments and the compiler's
    // build, and ends as it ends. A Strata program stands in for it here.
    let stub = "use std.env\nuse std.io\nuse std.mem\n\nup fn main() -> i64 {\n    let args = env.args(&mem.heap)\n    loop i in 1..args.len {\n        io.println(args.ptr[i])\n    }\n    let build = env.get(\"STRATA_RAILS_COMPILER_BUILD\", &mem.heap) catch { return 9 }\n    if build == null {\n        io.println(\"no build\")\n    } else {\n        io.println(build)\n    }\n    return 3\n}\n";
    fs::write(dir.join("stub.str"), stub).unwrap();
    let out = Command::new(bin).args(["build", "stub.str", "-o"]).arg(alone.join("strata-rails.exe")).current_dir(&dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new(alone.join("strata.exe")).args(["rails", "moderate", "--memory", "two words.str"]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert_eq!(said, format!("moderate\n--memory\ntwo words.str\n{build}\n"));
    assert_eq!(out.status.code(), Some(3));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_a_reserved_word_and_a_later_declaration_say_how_to_fix_them() {
    // Kept in Rust: it checks the compiler's messages for a file it refuses.
    let dir = locate_test_dir("messages_fix");
    fs::write(dir.join("ok.str"), "up fn main() -> i64 {\n    var ok = true\n    return 0\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["check", "ok.str"]);
    assert_eq!(code, 1);
    assert!(err.contains("ok.str:2:9: error: expected variable name, found `ok`, a reserved word, which cannot be a name"), "{err}");
    fs::write(dir.join("order.str"), "up fn main() -> i64 {\n    return helper()\n}\n\nfn helper() -> i64 {\n    return 3\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["check", "order.str"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("cannot reference 'helper' before its declaration (Strata enforces bottom-up declaration order); it is declared at line 5, so move it above this use"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m322_a_build_runs_a_tools_pass_over_the_ir_before_code_is_made() {
    // Kept in Rust: it checks the compiler's library, which a tool's pass goes through.
    // The pass sees the program as lowered and may change it; here it turns `main`'s 7 into 9.
    let dir = locate_test_dir("m322_pass");
    let src = "up fn main() -> i64 {\n    return 7\n}\n";
    let seen = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counted = std::sync::Arc::clone(&seen);
    let pass = strata::driver::ExtraPass {
        name: "seven to nine".to_string(),
        run: std::sync::Arc::new(move |ir: &mut strata::ir::IrProgram| {
            for f in &mut ir.functions {
                for b in &mut f.blocks {
                    for i in &mut b.instrs {
                        if let strata::ir::Instr::ConstInt { val, .. } = i
                            && *val == 7
                        {
                            *val = 9;
                            *counted.lock().unwrap() += 1;
                        }
                    }
                }
            }
        }),
    };
    let request = strata::driver::BuildRequest {
        source: Some(src.to_string()),
        extra_pass: Some(pass),
        libraries: Some(strata::locate::Libraries::beside(&std_dir())),
        ..strata::driver::BuildRequest::new(dir.join("p.str"), strata::driver::Product::Program)
    };
    let plain = strata::driver::BuildRequest { extra_pass: None, ..request.clone() };
    // A build with a pass is never taken for one without.
    assert_ne!(request.key(), plain.key());
    let built = strata::driver::build(&request).unwrap();
    assert_eq!(*seen.lock().unwrap(), 1);
    let exe = dir.join("p.exe");
    fs::write(&exe, built.bytes().unwrap()).unwrap();
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(9));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug250_a_generic_types_methods_satisfy_an_interface() {
    // Kept in Rust: it checks a program's diagnostics as well as its run.
    // `Gen.run[T]` is a template; converting `*Gen[i64]` to the interface tells `T` from the
    // receiver and uses that instantiation, as a call through the receiver does.
    let dir = locate_test_dir("bug250_generic_iface");
    let src = "type RangeBody = interface {\n    fn run(self, lo: i64, hi: i64) -> i64\n}\n\n\
               type Gen[T] = {\n    k: T,\n}\n\n\
               fn Gen.run[T](self: *Gen[T], lo: i64, hi: i64) -> i64 {\n    return (hi - lo) * (self.k as i64)\n}\n\n\
               type Plain = {\n    k: i64,\n}\n\n\
               fn Plain.run(self: *Plain, lo: i64, hi: i64) -> i64 {\n    return hi - lo + self.k\n}\n\n\
               fn twice(b: RangeBody) -> i64 {\n    return b.run(0, 3) + b.run(10, 12)\n}\n\n\
               up fn main() -> i64 {\n    var g = Gen[i64] { k: 7 }\n    var h = Gen[u8] { k: 2 }\n    var p = Plain { k: 1 }\n\
               \x20   return twice(&g) + twice(&h) + twice(&p)\n}\n";
    fs::write(dir.join("g.str"), src).unwrap();
    // 35 + 10 + 7
    let (code, out, err) = strata_in(&dir, None, &["run", "g.str"]);
    assert_eq!(code, 52, "{out}{err}");
    // A method whose signature differs from the interface's is still refused, and says so.
    let bad = src.replace("fn Gen.run[T](self: *Gen[T], lo: i64, hi: i64)", "fn Gen.run[T](self: *Gen[T], lo: i64, hi: T)").replace("(hi - lo)", "(hi as i64 - lo)");
    fs::write(dir.join("g.str"), &bad).unwrap();
    let (code, _, err) = strata_in(&dir, None, &["run", "g.str"]);
    assert_ne!(code, 0);
    assert!(err.contains("method 'run' on type 'Gen[u8]' does not match interface 'RangeBody' signature"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m323_a_generic_function_as_a_value_says_what_it_needs() {
    // Kept in Rust: it checks diagnostics. `tests/fn_values.str` has the values that work.
    let dir = locate_test_dir("m323_fn_values");
    let head = "fn double[T](x: T) -> T {\n    return x + x\n}\n\nfn pair[A, B](a: A, b: B) -> i64 {\n    return 0\n}\n\n\
                fn plain(x: i64) -> i64 {\n    return x\n}\n\n";
    let cases = [
        ("let f = double", "'double' is generic: give its type arguments (`double[...]`), or use it where a function type says what they are"),
        ("let f = pair[i64]", "'pair' takes 2 type argument(s), but 1 are given"),
        ("let f = plain[i64, u8]", "'plain' is not generic, so it takes no type arguments"),
        ("let x: i64 = 3\n    let f = x[i64, u8]", "type arguments in brackets follow a generic function's name (`f[i64, u8]`), and this is not one"),
        ("let f: fn(i64) -> u8 = double[i64]", "type mismatch"),
    ];
    for (body, want) in cases {
        let src = format!("{head}up fn main() -> i64 {{\n    {body}\n    return 0\n}}\n");
        fs::write(dir.join("v.str"), &src).unwrap();
        let (code, out, err) = strata_in(&dir, None, &["check", "v.str"]);
        assert_ne!(code, 0, "{body}: {out}");
        assert!(err.contains(want), "{body}: {err}");
    }
    // The formatter writes type arguments back as they were.
    let src = format!("{head}up fn main() -> i64 {{\n    let f = pair[i64, *u8]\n    let g: fn(i64) -> i64 = double[i64]\n    return g(f(1, null))\n}}\n");
    fs::write(dir.join("v.str"), &src).unwrap();
    let (code, out, err) = strata_in(&dir, None, &["fmt", "--check", "v.str"]);
    assert_eq!(code, 0, "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m325_an_atomic_keeps_the_order_the_program_asked_for() {
    // Kept in Rust: it checks the IR a tool reads through the library.
    // x86 needs only whether an atomic is sequentially consistent, but the IR keeps the order
    // whole, for a processor that orders less and for rails' `threads`.
    use strata::builtins::{Intrinsic, MemOrder};
    let dir = locate_test_dir("m325_order");
    let src = "use std.atomic\n\nup fn main() -> i64 {\n    var x: u32 = 0\n    atomic.store(&x, 1 as u32, atomic.Order.Release)\n\
               \x20   let a = atomic.load(&x, atomic.Order.Acquire)\n    let b = atomic.fetch_add(&x, 1 as u32, atomic.Order.Relaxed)\n\
               \x20   atomic.fence(atomic.Order.SeqCst)\n    return (a + b) as i64\n}\n";
    let request = strata::driver::BuildRequest {
        source: Some(src.to_string()),
        libraries: Some(strata::locate::Libraries::beside(&std_dir())),
        ..strata::driver::BuildRequest::new(dir.join("o.str"), strata::driver::Product::Program)
    };
    let program = strata::driver::check_program(&request).unwrap();
    let ir = strata::ir::IrLowerer::lower_with_options(&program, true);
    let mut seen = Vec::new();
    for f in &ir.functions {
        for b in &f.blocks {
            for i in &b.instrs {
                if let strata::ir::Instr::Intrinsic { op, .. } = i {
                    match op {
                        Intrinsic::AtomicStore { order, .. } => seen.push(("store", *order)),
                        Intrinsic::AtomicLoad { order, .. } => seen.push(("load", *order)),
                        Intrinsic::AtomicFetch { order, .. } => seen.push(("fetch", *order)),
                        Intrinsic::Fence { order } => seen.push(("fence", *order)),
                        _ => {}
                    }
                }
            }
        }
    }
    assert_eq!(seen, vec![("store", MemOrder::Release), ("load", MemOrder::Acquire), ("fetch", MemOrder::Relaxed), ("fence", MemOrder::SeqCst)]);
    // And it runs as before.
    let built = strata::driver::build(&request).unwrap();
    let exe = dir.join("o.exe");
    fs::write(&exe, built.bytes().unwrap()).unwrap();
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(2));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_m326_a_game_uses_its_engine_from_the_engines_folder() {
    // Kept in Rust: it checks the commands on projects laid out on disk.
    // An engine kit and a game, each a project of its own in sibling folders: the game names the
    // engine in [dev-dependencies] and uses it from disk, changes included, with nothing installed.
    let dir = locate_test_dir("m326_dev");
    let (engine, game) = (dir.join("engine"), dir.join("game"));
    fs::create_dir_all(engine.join("src")).unwrap();
    fs::create_dir_all(game.join("src")).unwrap();
    fs::write(engine.join("strata.toml"), "[package]\nname = \"engine\"\nkind = \"kit\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(engine.join("src").join("math.str"), "up fn scale(x: i64) -> i64 {\n    return x * 2\n}\n").unwrap();
    fs::write(game.join("strata.toml"), "[package]\nname = \"game\"\n\n[dev-dependencies]\nengine = \"../engine\"\n").unwrap();
    fs::write(
        game.join("src").join("main.str"),
        "use kit.engine.math\n\nup fn main() -> i64 {\n    return math.scale(21)\n}\n\ntest \"the engine scales\" {\n    assert(math.scale(2) > 2)\n}\n",
    )
    .unwrap();
    let home = std_dir().parent().unwrap().to_path_buf();
    let (code, out, err) = strata_in(&game, Some(&home), &["run"]);
    assert_eq!(code, 42, "{out}{err}");
    // A change to the engine is in the game's next build, with nothing installed.
    fs::write(engine.join("src").join("math.str"), "up fn scale(x: i64) -> i64 {\n    return x * 3\n}\n").unwrap();
    let (code, out, err) = strata_in(&game, Some(&home), &["run"]);
    assert_eq!(code, 63, "{out}{err}");
    let (code, out, err) = strata_in(&game, Some(&home), &["check"]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, out, err) = strata_in(&game, Some(&home), &["test"]);
    assert_eq!(code, 0, "{out}{err}");
    // A path on this machine is no release: the game is neither packed nor installed.
    let store = dir.join("store");
    let run_with_store = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_strata")).args(args).current_dir(&game).env("STRATA_HOME", &home).env("STRATA_KITSTORE", &store).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"))
    };
    let (code, err) = run_with_store(&["kit", "pack"]);
    assert_ne!(code, 0);
    assert!(err.contains("game has dev dependencies (engine), folders on this machine and no release: it is packed once each is a version in [dependencies]"), "{err}");
    let (code, err) = run_with_store(&["kit", "install"]);
    assert_ne!(code, 0);
    assert!(err.contains("game has dev dependencies (engine)"), "{err}");
    // A folder that holds no kit of that name is said so.
    fs::write(game.join("strata.toml"), "[package]\nname = \"game\"\n\n[dev-dependencies]\nengine = \"../nowhere\"\n").unwrap();
    let (code, out, err) = strata_in(&game, Some(&home), &["check"]);
    assert_ne!(code, 0);
    assert!(format!("{out}{err}").contains("dev dependency engine of game:"), "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug268_a_byte_order_mark_is_not_code() {
    // UTF-8 with a byte order mark, as Visual Studio and PowerShell 5.1 save it.
    let dir = locate_test_dir("bug268_bom");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("m.str"), "\u{feff}use std.io\nfn main() {\n    io.println(\"marked\")\n}\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "m.str"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("marked"), "{out}{err}");
    // An error on the first line is still at its first column.
    fs::write(dir.join("e.str"), "\u{feff}fn main() { let x: i64 = \"no\" }\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["check", "e.str"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("e.str:1:"), "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn test_m341_a_threads_context_is_typed() {
    let dir = locate_test_dir("m341_typed_spawn");
    fs::create_dir_all(&dir).unwrap();
    // A typed context: the worker takes the record itself, no casts.
    fs::write(
        dir.join("typed.str"),
        "use std.io\nuse std.sync\ntype Job = { n: i64, sum: i64 }\nfn work(j: *Job) -> u32 {\n    loop i in 0..j.n { j.sum += i }\n    return 0\n}\nfn main() {\n    var j = Job { n: 101, sum: 0 }\n    let t = sync.spawn(work, &j)\n    t.join()\n    var k = Job { n: 11, sum: 0 }\n    let u = sync.spawn_with_stack(work, &k, 1048576)\n    u.join()\n    io.println_i64(j.sum + k.sum)\n}\n",
    )
    .unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "typed.str"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("5105"), "{out}{err}");
    // A call written before contexts were typed still compiles, as `spawn[u8]`.
    fs::write(
        dir.join("old.str"),
        "use std.io\nuse std.sync\ntype Job = { sum: i64 }\nfn work(p: *u8) -> u32 {\n    let j = p as *Job\n    j.sum = 7\n    return 0\n}\nfn main() {\n    var j = Job { sum: 0 }\n    let t = sync.spawn(work, (&j) as *u8)\n    t.join()\n    io.println_i64(j.sum)\n}\n",
    )
    .unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "old.str"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains('7'), "{out}{err}");
    // A context of another type than the worker takes is refused.
    fs::write(
        dir.join("wrong.str"),
        "use std.sync\ntype Job = { sum: i64 }\ntype Other = { x: u8 }\nfn work(j: *Job) -> u32 {\n    j.sum = 1\n    return 0\n}\nfn main() {\n    var o = Other { x: 0 }\n    let t = sync.spawn(work, &o)\n    t.join()\n}\n",
    )
    .unwrap();
    let (code, out, err) = strata_in(&dir, None, &["check", "wrong.str"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains("wrong.str:10:"), "{out}{err}");
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn test_m341_lint_hints_a_redundant_cast_and_a_catch_that_is_try() {
    let src = r#"type E =
    | Bad
fn may(n: i64) -> i64 ! E {
    if n < 0 { return err(E.Bad) }
    return ok(n)
}
fn same[T](x: T) -> i64 { return x as i64 }
fn passes(n: i64) -> i64 ! E {
    let a = may(n) catch |e| { return err(e) }
    let b = may(n) catch |e| {
        // kept: a fix would delete this comment
        return err(e)
    }
    let c = may(n) catch |e| { return err(E.Bad) }
    return ok(a + b + c)
}
up fn main() -> i64 {
    let x: i64 = 2
    let y = (x as i64) + 1 as i64
    let small = x as u16
    let total = passes(y) catch { return 0 }
    return total + same(x) + same(small) + small as i64
}
"#;
    let file = Path::new("lint_hints_probe.str");
    let hints = strata::lint::lint_source(file, src).unwrap();
    let found: Vec<_> = hints.iter().map(|h| (h.code, h.span.line)).collect();
    assert_eq!(
        found,
        [("catch_is_try", 9), ("catch_is_try", 10), ("redundant_cast", 19), ("redundant_cast", 19)],
        "{:?}",
        hints.iter().map(|h| (h.code, h.span.line, h.name.as_str())).collect::<Vec<_>>()
    );
    assert!(hints[1].edits.is_empty(), "a fix through a comment is not offered");
    assert_eq!(compile_and_run_snippet("lint_hints_before", src).0, 15);
    let mut edits: Vec<_> = hints.iter().flat_map(|h| h.edits.iter().cloned()).collect();
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut fixed = src.to_owned();
    for (range, text) in edits { fixed.replace_range(range, &text); }
    assert!(fixed.contains("let a = try may(n)\n"), "{fixed}");
    assert!(fixed.contains("let y = (x) + 1\n"), "{fixed}");
    let left: Vec<_> = strata::lint::lint_source(file, &fixed).unwrap().iter().map(|h| h.span.line).collect();
    assert_eq!(left, [10], "only the hint with no fix is left:\n{fixed}");
    assert_eq!(compile_and_run_snippet("lint_hints_after", &fixed).0, 15);
}
#[test]
fn test_m342_the_language_server_checks_types() {
    // Driven as an editor drives `strata lsp`: through its standard input and output.
    let dir = locate_test_dir("m342_lsp_checks");
    fs::create_dir_all(&dir).unwrap();
    let uri = |name: &str| format!("file:///{}", dir.join(name).display().to_string().replace('\\', "/"));
    let typed = "up fn main() -> i64 {\n    let s: i64 = \"text\"\n    return s\n}\n";
    let escape = "fn leak() -> *i64 {\n    var x: i64 = 1\n    return &x\n}\nup fn main() -> i64 { return leak().* }\n";
    // `lib.str` is not open: its error is shown in it, and `main.str`, which is right, shows none.
    fs::write(dir.join("lib.str"), "up fn broken() -> i64 {\n    return missing\n}\n").unwrap();
    let main = "use lib\nup fn main() -> i64 { return lib.broken() }\n";
    for (name, text) in [("typed.str", typed), ("escape.str", escape), ("main.str", main), ("scratch.str", "")] {
        fs::write(dir.join(name), text).unwrap();
    }
    let change = |name: &str, text: &str| format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{}","version":2}},"contentChanges":[{{"text":"{}"}}]}}}}"#,
        uri(name), strata::ide::escape_json(text)
    );
    let messages = [
        TOOLS_LSP_INIT.to_string(),
        tools_lsp_open(&uri("typed.str"), typed),
        // Answered while the check waits for the edits to pause.
        tools_lsp_at(2, "hover", &uri("typed.str"), 0, 7, ""),
        tools_lsp_open(&uri("escape.str"), escape),
        tools_lsp_open(&uri("main.str"), main),
        // An edit before the pause takes the place of the text opened: only it is checked.
        tools_lsp_open(&uri("scratch.str"), "up fn main() -> i64 { return nothing }\n"),
        change("scratch.str", "up fn main() -> i64 { return 0 }\n"),
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_strata"))
        .arg("lsp")
        .current_dir(&dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("start strata lsp");
    {
        let mut stdin = child.stdin.take().unwrap();
        for body in &messages {
            std::io::Write::write_all(&mut stdin, format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
        }
        // Closing the input ends the session once the last check is shown.
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut frames = std::io::Cursor::new(output.stdout);
    let mut replies = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut frames).unwrap() { replies.push(m); }
    let shown = |name: &str| -> Vec<&String> {
        let key = format!("{name}\",\"diagnostics\"");
        replies.iter().filter(|m| m.contains("publishDiagnostics") && m.contains(&key)).collect()
    };
    let hover = replies.iter().position(|m| m.contains("\"id\":2,")).expect("hover answered");
    let first_check = replies.iter().position(|m| m.contains("publishDiagnostics")).expect("diagnostics");
    assert!(hover < first_check, "the hover waits for no check: {replies:?}");
    let typed = shown("typed.str");
    assert!(typed.last().unwrap().contains("type mismatch in binding 's'") && typed.last().unwrap().contains("\"line\":1,\"character\":4"), "{typed:?}");
    let escape = shown("escape.str");
    assert!(escape.last().unwrap().contains("would dangle") && escape.last().unwrap().contains("\"line\":2,"), "{escape:?}");
    let main = shown("main.str");
    assert!(main.last().unwrap().contains("\"diagnostics\":[]"), "{main:?}");
    let lib = shown("lib.str");
    assert!(lib.last().is_some_and(|m| m.contains("undefined symbol 'missing'") && m.contains("\"line\":1,")), "{replies:?}");
    let scratch = shown("scratch.str");
    assert_eq!(scratch.len(), 1, "{scratch:?}");
    assert!(scratch[0].contains("\"diagnostics\":[]"), "{scratch:?}");
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn test_m344_type_info_needs_no_import_and_reflect_is_found_in_std() {
    // A project in a folder named `std`, with a `reflect.str` of its own: once taken for
    // `std.reflect` because of the two names.
    let dir = locate_test_dir("m344_reflect_found").join("std");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("reflect.str"), "up type TypeInfo = { mine: i64 }\nup fn mine() -> i64 { return 3 }\n").unwrap();
    fs::write(
        dir.join("main.str"),
        "use std.io\nuse reflect\ntype Point = { x: i64, y: f64 }\nup fn main() {\n    // No `use std.reflect`: the compiler loads it for `type_info`.\n    let t = type_info(Point)\n    io.println(t.name)\n    io.println(t.fields[1].name)\n    io.println_i64(t.size + reflect.mine())\n}\n",
    )
    .unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("Point\ny\n19"), "{out}{err}");
    let _ = fs::remove_dir_all(dir.parent().unwrap());
}
#[test]
fn test_m344_a_distinct_type_is_described_as_itself_with_its_base() {
    let src = "use std.io\ntype Meters = distinct f64\ntype Id = distinct i64\ntype Leg = { name: str, length: Meters, id: Id }\ntype Shape =\n    | Line(Meters)\n    | Dot\nup fn main() -> i64 {\n    let m = type_info(Meters)\n    io.println(m.name)\n    let b = m.base\n    if b == null { return 1 }\n    io.println(b.name)\n    if b.kind != m.kind || b.size != m.size { return 2 }\n    let leg = type_info(Leg)\n    io.println(leg.fields[1].info.name)\n    io.println(leg.fields[2].info.name)\n    io.println(type_info(Shape).variants[0].fields[0].info.name)\n    if type_info(f64).base != null { return 3 }\n    return 0\n}\n";
    let (code, out) = compile_and_run_snippet("m344_distinct", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "Meters\nf64\nMeters\nId\nMeters\n");
}

#[test]
fn test_m344_each_description_has_a_comparison_plan() {
    // Fields flattened, padding left out, adjacent bytes merged and split into 8, 4, 2 and 1;
    // a step of its own for floats, slices, optionals, choices and long arrays; an overlay
    // refused; a plain type one run. Read at run time and, for `M_STEPS`, when compiling.
    let src = r#"use std.io
use std.reflect
type M = { a: i64, b: u8, s: str, c: i32, d: i32 }
type P = { x: i64, y: i64 }
type F = { x: f64, y: f32 }
type Shape =
    | Circle(f64)
    | Box(i32, i32)
    | Nothing
type Bits = { lo: u8:3, hi: u8:5, n: u16 }
type Outer = { p: P, tag: u8, m: ?i32 }
type Meters = distinct f64
type Ov = union { i: i64, f: f64 }
fn op_name(o: reflect.Op) -> str {
    return match o {
        reflect.Op.Bytes => "B",
        reflect.Op.Float => "F",
        reflect.Op.Slice => "S",
        reflect.Op.Array => "A",
        reflect.Op.Optional => "O",
        reflect.Op.Choice => "C",
        reflect.Op.Refused => "R",
    }
}
fn show_plan(plan: []reflect.Step) {
    loop i in 0..plan.len {
        io.print(" ")
        io.print(op_name(plan[i].op))
        io.print_i64(plan[i].len)
        io.print("@")
        io.print_i64(plan[i].offset)
    }
    io.println("")
}
fn show(t: *reflect.TypeInfo) {
    io.print(t.name)
    io.print(if t.plain { " plain:" } else { ":" })
    show_plan(t.plan)
}
let M_STEPS: i64 = type_info(M).plan.len
up fn main() {
    show(type_info(M))
    show(type_info(P))
    show(type_info(F))
    show(type_info(?i64))
    show(type_info(Shape))
    let v = type_info(Shape).variants
    loop i in 0..v.len {
        io.print(v[i].name)
        show_plan(v[i].plan)
    }
    show(type_info([2]str))
    show(type_info([100]i64))
    show(type_info([40]str))
    show(type_info(Bits))
    show(type_info(Outer))
    show(type_info(Meters))
    show(type_info(Ov))
    let s = type_info(M).plan[2].info
    if s != null { io.println(s.name) }
    io.println_i64(M_STEPS)
}
"#;
    let (code, out) = compile_and_run_snippet("m344_plans", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, r#"M: B8@0 B1@8 S16@16 B8@32
P plain: B8@0 B8@8
F: F8@0 F4@8
?i64: O16@0
Shape: C16@0
Circle F8@8
Box B8@4
Nothing
[2]str: S16@0 S16@16
[100]i64 plain: B800@0
[40]str: A640@0
Bits: B1@0 B2@2
Outer: B8@0 B8@8 B1@16 O8@20
Meters: F8@0
Ov: R8@0
str
4
"#);
}

#[test]
fn test_m345_equality_on_records_tuples_arrays_and_choices_calls_eq() {
    // By contents: the text in `n` is at another address; padding and `-0.0` do not matter.
    let src = "type P = { id: i64, tag: u8, n: str, w: f64 }\ntype S =\n    | Circle(f64)\n    | Named(str)\n    | Nothing\nup fn main() -> i64 {\n    var t: [2]u8 = ['h', 'i']\n    let a = P { id: 1, tag: 2, n: \"hi\", w: 0.0 }\n    let b = P { id: 1, tag: 2, n: t[0..2], w: -0.0 }\n    if a != b { return 1 }\n    let c = P { id: 1, tag: 3, n: \"hi\", w: 0.0 }\n    if a == c { return 2 }\n    if S.Named(\"hi\") != S.Named(t[0..2]) || S.Circle(1.0) == S.Nothing { return 3 }\n    var xs: [3]S = [S.Nothing, S.Named(\"x\"), S.Circle(2.0)]\n    var ys: [3]S = [S.Nothing, S.Named(\"x\"), S.Circle(2.0)]\n    if xs != ys || (1, a) != (1, b) { return 4 }\n    return 9\n}\n";
    assert_eq!(compile_and_run_snippet("m345_eq", src).0, 9);
    // What cannot be compared is refused when compiling, by `==` and by `reflect.eq` itself.
    let msg = check_snippet_error("m345_eq_overlay", "type O = union { i: i64, f: f64 }\ntype R = { o: O }\nup fn main() {\n    let a = R { o: O { i: 1 } }\n    let b = a\n    if a == b { }\n}\n");
    assert!(msg.contains("cannot compare values of type R: O is an overlay"), "{msg}");
    let msg = check_snippet_error("m345_eq_interface", "use std.io\nuse std.reflect\ntype W = { w: io.Writer }\nfn f(a: *W, b: *W) -> bool { return reflect.eq(a, b) }\nup fn main() { }\n");
    assert!(msg.contains("`reflect.eq` cannot take values of type W: Writer is an interface"), "{msg}");
    // Text keeps its own message: `==` compares numbers, pointers and records, not slices.
    let msg = check_snippet_error("m345_eq_str", "up fn main() -> i64 { return if \"a\" == \"a\" { 1 } else { 0 } }\n");
    assert!(msg.contains("use str.eq"), "{msg}");
}
#[test]
fn test_m346_floats_are_written_as_the_shortest_text_that_reads_back() {
    // The program makes its own random floats (any bits, every exponent, subnormals too) and
    // writes each one's bits and its text; Rust checks the text reads back as those bits and has
    // as many digits as the shortest text Rust itself finds.
    let src = "use std.io\nuse std.num\ntype F64Bits = union { value: f64, word: u64 }\ntype F32Bits = union { value: f32, word: u32 }\n\
        var seed: u64 = 0x9E37_79B9_7F4A_7C15\nfn next() -> u64 {\n    seed = seed ^ (seed << 13)\n    seed = seed ^ (seed >> 7)\n    seed = seed ^ (seed << 17)\n    return seed\n}\n\
        fn line(bits: u64, text: str) {\n    io.print_i64(bits as i64)\n    io.print(\" \")\n    io.println(text)\n}\n\
        up fn main() {\n    var buf: [330]u8 = [0; 330]\n    loop k in 0..20000 {\n        var w = next()\n        if ((w >> 52) & 0x7FF) == 0x7FF { w = w & 0x800F_FFFF_FFFF_FFFF }\n        let n = num.format_f64(F64Bits { word: w }.value, buf[0..330])\n        io.print(\"d \")\n        line(w, buf[0..n])\n    }\n\
        loop e in 1..2047 {\n        let w = (e as u64) << 52\n        let n = num.format_f64(F64Bits { word: w }.value, buf[0..330])\n        io.print(\"d \")\n        line(w, buf[0..n])\n    }\n    loop e in 0..52 {\n        let w = (1 as u64) << (e as u64)\n        let n = num.format_f64(F64Bits { word: w }.value, buf[0..330])\n        io.print(\"d \")\n        line(w, buf[0..n])\n    }\n    loop k in 1..2001 {\n        let x = k as f64\n        let y = x / 1000.0\n        let a = num.format_f64(x, buf[0..330])\n        io.print(\"d \")\n        line(F64Bits { value: x }.word, buf[0..a])\n        let b = num.format_f64(y, buf[0..330])\n        io.print(\"d \")\n        line(F64Bits { value: y }.word, buf[0..b])\n    }\n    loop k in 0..5000 {\n        var w = (next() & 0xFFFF_FFFF) as u32\n        if ((w >> 23) & 0xFF) == 0xFF { w = w & 0x807F_FFFF }\n        let n = num.format_f32(F32Bits { word: w }.value, buf[0..330])\n        io.print(\"f \")\n        line(w as u64, buf[0..n])\n    }\n}\n";
    let (code, out) = compile_and_run_snippet("m346_shortest", src);
    assert_eq!(code, 0, "{out}");
    // Significant digits: leading zeros and a whole number's padding zeros do not count.
    let digits = |e: &str| {
        let m = e.split('e').next().unwrap();
        let m = if m.contains('.') { m } else { m.trim_end_matches('0') };
        m.chars().filter(|c| c.is_ascii_digit()).count()
    };
    let (mut doubles, mut floats) = (0, 0);
    for row in out.lines() {
        let mut parts = row.splitn(3, ' ');
        let (kind, bits, text) = (parts.next().unwrap(), parts.next().unwrap().parse::<i64>().unwrap() as u64, parts.next().unwrap());
        if kind == "d" {
            let x = f64::from_bits(bits);
            let back: f64 = text.parse().unwrap_or_else(|_| panic!("{text} does not read as a number"));
            assert_eq!(back.to_bits(), x.to_bits(), "{text} reads back as {back:e}, not {x:e}");
            if x != 0.0 {
                assert_eq!(digits(text.trim_start_matches(['-', '0', '.'])), digits(&format!("{:e}", x.abs())), "{text} for {x:e}");
            }
            doubles += 1;
        } else {
            let x = f32::from_bits(bits as u32);
            let back: f32 = text.parse().unwrap_or_else(|_| panic!("{text} does not read as an f32"));
            assert_eq!(back.to_bits(), x.to_bits(), "{text} reads back as {back:e}, not {x:e}");
            if x != 0.0 {
                assert_eq!(digits(text.trim_start_matches(['-', '0', '.'])), digits(&format!("{:e}", x.abs())), "{text} for {x:e} (f32)");
            }
            floats += 1;
        }
    }
    // Random bits, every power of two (2046 normal, 52 below), and k and k/1000 for k to 2000.
    assert_eq!((doubles, floats), (20000 + 2046 + 52 + 4000, 5000));
}
#[test]
fn test_m346_floats_are_read_exactly() {
    // The program writes random decimals (1 to 40 digits, a point anywhere, exponents from -360 to
    // 320) and some known hard ones, reads each as an f64 and an f32, and writes the text and the
    // bits; Rust reads the same text and must find the same bits.
    let src = "use std.io\nuse std.num\ntype F64Bits = union { value: f64, word: u64 }\ntype F32Bits = union { value: f32, word: u32 }\n\
        var seed: u64 = 0x2545_F491_4F6C_DD1D\nfn next() -> u64 {\n    seed = seed ^ (seed << 13)\n    seed = seed ^ (seed >> 7)\n    seed = seed ^ (seed << 17)\n    return seed\n}\n\
        fn check(text: str) {\n    let x = num.parse_f64(text) catch { 0.0 }\n    let y = num.parse_f32(text) catch { 0.0 as f32 }\n    io.print(text)\n    io.print(\" \")\n    io.print_i64(F64Bits { value: x }.word as i64)\n    io.print(\" \")\n    io.println_i64(F32Bits { value: y }.word as i64)\n}\n\
        up fn main() {\n    var buf: [900]u8 = [0; 900]\n    loop k in 0..20000 {\n        let digits = (next() % 40 + 1) as i64\n        let point = (next() % (digits as u64 + 1)) as i64\n        var n: i64 = 0\n        loop d in 0..digits {\n            if d == point && d > 0 { buf[n] = '.'\n n += 1 }\n            buf[n] = ('0' as u64 + next() % 10) as u8\n            n += 1\n        }\n        buf[n] = 'e'\n        n += 1\n        var e = (next() % 681) as i64 - 360\n        if e < 0 { buf[n] = '-'\n n += 1\n e = -e }\n        var et: [4]u8 = [0; 4]\n        var en: i64 = 0\n        loop { et[3 - en] = ('0' as i64 + e % 10) as u8\n e = e / 10\n en += 1\n if e == 0 { break } }\n        loop j in 0..en { buf[n + j] = et[4 - en + j] }\n        n += en\n        check(buf[0..n])\n    }\n\
        check(\"9007199254740993\")\n    check(\"9007199254740995\")\n    check(\"2.2250738585072011e-308\")\n    check(\"2.2250738585072014e-308\")\n    check(\"4.9406564584124654e-324\")\n    check(\"2.4703282292062327e-324\")\n    check(\"2.4703282292062328e-324\")\n    check(\"1.7976931348623157e308\")\n    check(\"1.7976931348623159e308\")\n    check(\"0.1\")\n    check(\"1_000.5\")\n    check(\"3.4028235e38\")\n    check(\"1.4e-45\")\n    check(\"7.038531e-26\")\n    check(\"0.000000000000000000000000000000000000000000000000000000001\")\n    loop k in 0..800 { buf[k] = '1' }\n    buf[800] = 'e'\n    buf[801] = '-'\n    buf[802] = '9'\n    buf[803] = '0'\n    buf[804] = '0'\n    check(buf[0..805])\n    buf[0] = '2'\n    check(buf[0..805])\n}\n";
    let (code, out) = compile_and_run_snippet("m346_parse", src);
    assert_eq!(code, 0, "{out}");
    let mut n = 0;
    for row in out.lines() {
        let mut parts = row.rsplitn(3, ' ');
        let (bits32, bits64, text) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let plain = text.replace('_', "");
        let want64: f64 = plain.parse().unwrap();
        let want32: f32 = plain.parse().unwrap();
        assert_eq!(bits64.parse::<i64>().unwrap() as u64, want64.to_bits(), "{text} as f64: {want64:e}");
        assert_eq!(bits32.parse::<i64>().unwrap() as u32, want32.to_bits(), "{text} as f32: {want32:e}");
        n += 1;
    }
    assert_eq!(n, 20017);
}
#[test]
fn test_m348_integers_and_collections() {
    let src = "use std.io\nuse std.math\nuse std.mem\nuse std.sort\nuse std.str\nuse std.u128\nuse std.vec\n\
        type Item = { key: i64, seq: i64 }\nfn by_key(a: Item, b: Item) -> i64 { return a.key - b.key }\n\
        up fn main() -> i64 {\n    let p = u128.I128.mul_i64(-4611686018427387904, 4)\n    if !p.is_negative() || p.hi != 0xFFFF_FFFF_FFFF_FFFF { return 1 }\n\
            let (q, r) = u128.I128.from_i64(-7).divmod(u128.I128.from_i64(2))\n    if !q.eq(u128.I128.from_i64(-3)) || !r.eq(u128.I128.from_i64(-1)) { return 2 }\n\
            let big: i64 = 9223372036854775807\n    if math.checked_add[i64](big, 1) != null { return 3 }\n    let s = math.checked_mul[i16](181, 181)\n    if s == null || s != 32761 { return 4 }\n\
            var v = vec.Vec.new[Item](&mem.heap)\n    defer v.free()\n    v.push(Item { key: 2, seq: 0 })\n    v.push(Item { key: 1, seq: 1 })\n    v.insert(0, Item { key: 2, seq: 2 })\n    v.push(Item { key: 1, seq: 3 })\n\
            sort.stable[Item](v.slice(), by_key, &mem.heap)\n    if v.ptr[0].seq != 1 || v.ptr[1].seq != 3 || v.ptr[2].seq != 2 || v.ptr[3].seq != 0 { return 5 }\n\
            let gone = v.swap_remove(0)\n    if gone.seq != 1 || v.len != 3 { return 6 }\n\
            let name = str.strip_suffix(\"main.str\", \".str\")\n    if name == null || !str.eq(name, \"main\") || !str.eq_ignore_case(\"ABC\", \"abc\") { return 7 }\n\
            let dot = str.last_index_of(\"a.b.c\", \".\")\n    if dot == null || dot != 3 || !str.is_ident_start('_') { return 8 }\n\
            io.println(\"ok\")\n    return 0\n}\n";
    let (code, out) = compile_and_run_snippet("m348", src);
    assert_eq!((code, out.as_str()), (0, "ok\n"));
}
#[test]
fn test_m349_a_files_full_path_its_time_and_utf16() {
    let src = "use std.fs\nuse std.io\nuse std.mem\nuse std.utf8\nup fn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n\
        let p = fs.full_path(\"x\\\\..\\\\main.str\", &a) catch { return 1 }\n    if p.len < 10 || p[1] != ':' { return 2 }\n\
        let t = fs.modified(\".\") catch { return 3 }\n    if t < 1600000000 * 1000000000 { return 4 }\n\
        let w = utf8.to_utf16(\"h\\xC3\\xA9llo \\xF0\\x9F\\x98\\x80\", &a) catch { return 5 }\n    if w.len != 8 || w[1] != 0xE9 || w[6] != 0xD83D { return 6 }\n\
        let back = utf8.from_utf16(w, &a) catch { return 7 }\n    if back.len != 11 { return 8 }\n    io.println(\"ok\")\n    return 0\n}\n";
    let (code, out) = compile_and_run_snippet("m349", src);
    assert_eq!((code, out.as_str()), (0, "ok\n"));
}
#[test]
fn test_m350_buffered_output_and_fast_std() {
    let src = "use std.fmt\nuse std.io\nuse std.map\nuse std.mem\nuse std.str\nuse std.utf8\n\
        up fn main() -> i64 {\n    var sb = fmt.StringBuilder.new(&mem.heap)\n    defer sb.free()\n\
            var space: [16]u8 = [0; 16]\n    var out = io.Buffered.new(&sb, space[0..16])\n\
            loop i in 0..5 {\n        io.write_i64(&out, i * 1000)\n        let _ = out.write_str(\",\")\n    }\n\
            if sb.len() != 16 { return 1 }\n    out.flush()\n    if !str.eq(sb.as_str(), \"0,1000,2000,3000,4000,\") { return 2 }\n\
            let a = mem.heap_alloc(203)\n    let b = mem.heap_alloc(203)\n    loop i in 0..203 { a[i] = (i * 31 % 127) as u8 }\n\
            mem.copy_bytes(^b[3], ^a[3], 199)\n    if !str.eq(a[3..202], b[3..202]) { return 3 }\n\
            b[150] ^= 1\n    if str.eq(a[3..202], b[3..202]) || !utf8.is_valid(a[0..203]) { return 4 }\n\
            a[200] = 0xC3\n    if utf8.is_valid(a[0..202]) { return 5 }\n\
            var m = map.StrMap.new[i64](&mem.heap, 4)\n    defer m.free()\n    let _ = m.insert(\"one long key past eight bytes\", 1)\n    let _ = m.insert(\"two\", 2)\n\
            let v = m.get(\"one long key past eight bytes\")\n    if v == null || v != 1 || m.get(\"tw\") != null { return 6 }\n\
            mem.heap_free(a)\n    mem.heap_free(b)\n    io.println(\"ok\")\n    return 0\n}\n";
    let (code, out) = compile_and_run_snippet("m350", src);
    assert_eq!((code, out.as_str()), (0, "ok\n"));
}
#[test]
fn test_m351_processes_and_standard_input_and_output() {
    let echo = "use std.env\nuse std.io\nuse std.mem\nup fn main() {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n\
        let args = env.args(&a)\n    loop i in 1..args.len {\n        io.print(\"[\")\n        io.print(args.ptr[i])\n        io.println(\"]\")\n    }\n}\n";
    let reader = "use std.io\nuse std.mem\nup fn main() -> i64 {\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n\
        var space: [64]u8 = [0; 64]\n    var out = io.Buffered.new(&io.stdout, space[0..64])\n    defer out.flush()\n\
        let line = io.read_line(&a)\n    if line == null { return 1 }\n    let _ = out.write_str(\"[\")\n    let _ = out.write_str(line)\n    let _ = out.write_str(\"]\")\n\
        let five = io.read_exact(5, &a)\n    if five == null { return 2 }\n    let _ = out.write_str(five)\n\
        let rest = io.read_all(&a)\n    let _ = out.write_str(\"|\")\n    let _ = out.write_str(rest)\n\
        if io.read_line(&a) != null || io.read_exact(1, &a) != null { return 3 }\n    io.eprintln(\"to stderr\")\n    return 0\n}\n";
    let dir = write_project("m351", &[("echo_args.str", echo), ("reader.str", reader)]);
    for name in ["echo_args.str", "reader.str"] {
        let (code, _, stderr) = strata_in(&dir, None, &["build", name]);
        assert_eq!(code, 0, "{stderr}");
    }

    // Standard input: a line (its \r\n taken off), an exact count, then the rest.
    let mut child = Command::new(dir.join("reader.exe"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"first line\r\nABCDErest\nof it").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "[first line]ABCDE|rest\nof it");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "to stderr\n");

    // A command as a list of arguments arrives whole, through env.args.
    let exe = dir.join("echo_args.exe").to_string_lossy().replace('\\', "\\\\");
    let runner = format!(
        "use std.io\nuse std.mem\nuse std.proc\nuse std.str\nup fn main() -> i64 {{\n    var a = mem.Arena.new(&mem.heap)\n    defer a.destroy()\n\
            var args: [7]str = [\"{exe}\", \"a b\", \"\", \"say \\\"hi\\\"\", \"end\\\\\", \"tab\\there\", \"q\\\\\\\"x \\\\\\\\\"]\n\
            var c = proc.Command {{ args: args[0..7] }}\n    let o = c.capture(\"\", 10000, &a) catch {{ return 1 }}\n\
            let want = \"[a b]\\n[]\\n[say \\\"hi\\\"]\\n[end\\\\]\\n[tab\\there]\\n[q\\\\\\\"x \\\\\\\\]\\n\"\n\
            if o.exit_code != 0 || o.timed_out {{ return 2 }}\n    if !str.eq(o.stdout, want) {{\n        io.print(o.stdout)\n        return 3\n    }}\n    io.println(\"ok\")\n    return 0\n}}\n"
    );
    let (code, out) = compile_and_run_snippet("m351_runner", &runner);
    assert_eq!((code, out.as_str()), (0, "ok\n"));
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn test_m352_local_time_and_time_zones() {
    let src = "use std.date\nuse std.io\nuse kit.time.zone\n\
        fn at(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> date.DateTime {\n    return date.DateTime { year: y, month: mo, day: d, hour: h, minute: mi, second: 0, millis: 0 }\n}\n\
        up fn main() -> i64 {\n    let tokyo = zone.named(\"Tokyo Standard Time\")\n    if tokyo == null { return 1 }\n    var t = tokyo\n\
            let l = t.to_local(at(2024, 12, 31, 20, 0)) catch { return 2 }\n    if l.time != at(2025, 1, 1, 5, 0) || l.offset_minutes != 540 || l.daylight { return 3 }\n\
            let ny = zone.named(\"Eastern Standard Time\")\n    if ny == null { return 4 }\n    var e = ny\n\
            let r = e.from_local(at(2024, 11, 3, 1, 15)) catch { return 5 }\n\
            match r {\n        zone.Reading.Twice(b) => { if b.earlier != at(2024, 11, 3, 5, 15) || b.later != at(2024, 11, 3, 6, 15) { return 6 } }\n        _ => { return 7 }\n    }\n\
            let gap = e.from_local(at(2024, 3, 10, 2, 15)) catch { return 8 }\n\
            match gap {\n        zone.Reading.Never(_) => {}\n        _ => { return 9 }\n    }\n\
            io.println(\"ok\")\n    return 0\n}\n";
    let (code, out) = compile_and_run_snippet("m352", src);
    assert_eq!((code, out.as_str()), (0, "ok\n"));
}

#[test]
fn test_m353_the_same_bits_everywhere() {
    // Kept in Rust: it compares an optimized build with a `--debug` one and reads the machine code.
    let program = r#"use std.io
use std.math

var w1: u64 = 0x7FF8000000000001
var w2: u64 = 0xFFF8000000000002

fn mix(h: u64, word: u64) -> u64 {
    return (h ^ word) *% 0x9E3779B97F4A7C15
}

// A NaN's own bits, which `math.f64_to_bits` gives as the one NaN: a copy of its bytes.
type Raw = union { word: u64, value: f64 }
fn raw(x: f64) -> u64 {
    return (Raw { value: x }).word
}

fn digest() -> u64 {
    var h: u64 = 0
    var x: f64 = -9.5
    loop i in 0..400 {
        let y = x * 1.7
        let r = math.sin(x) + math.cos(y) * math.exp(x * 0.1) - math.ln(y * y + 1.0) / math.sqrt(x * x + 2.0)
        let f = x as f32
        let r32 = math.sin(f) * math.exp(f * 0.1) + math.sqrt(f * f) - math.pow(1.5, f * 0.5)
        h = mix(h, math.f64_to_bits(r))
        h = mix(h, math.f32_to_bits(r32) as u64)
        h = mix(h, math.f64_to_bits(math.pow(2.5, x) + math.floor(x) * math.round(y) - math.tan(x * 0.1)))
        x += 0.0475
    }
    return h
}

let AT_COMPILE: u64 = digest()

up fn main() -> i64 {
    let a = math.f64_from_bits(w1)
    let b = math.f64_from_bits(w2)
    let s1 = a + b
    let s2 = b + a
    let p1 = a * b
    let p2 = b * a
    io.println_i64(raw(s1) as i64)
    io.println_i64(raw(s2) as i64)
    io.println_i64(raw(p1) as i64)
    io.println_i64(raw(p2) as i64)
    io.println_i64(digest() as i64)
    io.println_i64(AT_COMPILE as i64)
    return 0
}
"#;
    let dir = locate_test_dir("m353");
    fs::write(dir.join("main.str"), program).unwrap();

    // The same bits in an optimized build, in a `--debug` one, and when compiling.
    let (code, fast, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, checked, stderr) = strata_in(&dir, None, &["run", "--debug", "main.str"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fast, checked, "an optimized build and a --debug one differ");
    let lines: Vec<&str> = fast.lines().collect();
    assert_eq!(lines.len(), 6, "{fast}");
    // BUG 276: of two NaNs, the first operand's comes out, whichever way round they are written.
    let first = (0x7FF8000000000001u64 as i64).to_string();
    let second = (0xFFF8000000000002u64 as i64).to_string();
    assert_eq!(&lines[..4], &[first.as_str(), second.as_str(), first.as_str(), second.as_str()]);
    assert_eq!(lines[4], lines[5], "the digest differs between running and compiling");

    // The backend emits no approximate reciprocal or square root and no x87 instruction: each
    // would give other bits on some processor. A fused multiply-add is exact, and `std.math` calls
    // it by name (MATH.md, decision 36), so it is allowed here; that an operator is never fused is
    // held below, by a program that calls no `fma`.
    let out = compile_file(&dir.join("main.str"), Some(std_dir())).expect("compile");
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    for marker in [" db 0x", "sse2 0x", " alu ", "grp3", "grp5", " shift ", " vex ", "<eof>"] {
        assert!(!text.contains(marker), "disassembly contains {marker:?}, so it may hide an instruction");
    }
    assert!(text.contains("vmulsd xmm") && text.contains("vsqrtss xmm"), "no float code was disassembled");
    // `  00401000: C5 FB 59 C1    vmulsd xmm0, xmm0, xmm1`: the first word after the bytes.
    fn mnemonic(line: &str) -> &str {
        let is_byte = |t: &&str| t.len() == 2 && t.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b));
        line.split_whitespace().skip(1).find(|t| !is_byte(t)).unwrap_or("")
    }
    let fused = |m: &str| m.starts_with("vfm") || m.starts_with("vfnm");
    assert!(text.lines().any(|l| fused(mnemonic(l))), "std.math's `fma` calls left no fused instruction");
    for line in text.lines() {
        let mnemonic = mnemonic(line);
        let forbidden = mnemonic.starts_with("rcp")
            || mnemonic.starts_with("rsqrt")
            || mnemonic.starts_with("vrcp")
            || mnemonic.starts_with("vrsqrt")
            || ["fld", "fst", "fstp", "fsin", "fcos", "fptan", "fsqrt", "fmul", "fadd", "fyl2x", "f2xm1"].contains(&mnemonic);
        assert!(!forbidden, "the backend emitted {line}");
    }

    // Products added to and taken from, in both widths and every order, with no `fma` called:
    // the backend fuses none of them.
    let operators = r#"use std.io

var a: f64 = 1.1
var b: f64 = 2.3
var c: f64 = -0.7
var d: f64 = 5.5
var p: f32 = 1.5
var q: f32 = -2.25
var r: f32 = 0.125

fn mixed(x: f64, y: f64, z: f64, w: f64) -> f64 {
    let s = x * y + z
    let t = z - x * y
    let u = x * y - z
    let v = x * y + z * w
    let k = -(x * y) - w
    return s * t + u * v - k * s
}

fn mixed32(x: f32, y: f32, z: f32) -> f32 {
    return (x * y + z) * (z - x * y) + x * y * z - y
}

up fn main() -> i64 {
    var total = 0.0
    loop i in 0..10 {
        total = total * c + mixed(a, b, c, d) + (mixed32(p, q, r) as f64)
        a = a * 0.5 + 0.25
    }
    io.println_i64(total as i64)
    return 0
}
"#;
    fs::write(dir.join("operators.str"), operators).unwrap();
    let out = compile_file(&dir.join("operators.str"), Some(std_dir())).expect("compile");
    let _ = fs::remove_dir_all(&dir);
    let text = strata::codegen::disassemble_object(&out.obj, out.link.text_rva);
    assert!(text.contains("vmulsd xmm") && text.contains("vmulss xmm"), "no float code was disassembled");
    for line in text.lines() {
        assert!(!fused(mnemonic(line)), "the backend fused an operator: {line}");
    }
}

#[test]
fn test_m354_accurate_math() {
    // Kept in Rust: it compares an optimized build with a `--debug` one.
    // The nearest doubles and floats to the exact values, from Python's `decimal` at 80 digits
    // (tools/math_ulp.py), worked out when compiling and when running.
    let program = r#"use std.io
use std.math

var huge: f64 = 1.0e300
var angle: f32 = 30000.5
var base: f64 = -2.0

fn show(x: f64) {
    io.println_i64(math.f64_to_bits(x) as i64)
}

let COS_HUGE: f64 = math.cos(1.0e300)
let SIN_F32: f32 = math.sin(30000.5 as f32)

up fn main() -> i64 {
    show(math.cos(huge))
    show(COS_HUGE)
    io.println_i64(math.f32_to_bits(math.sin(angle)) as i64)
    io.println_i64(math.f32_to_bits(SIN_F32) as i64)
    io.println_i64(math.f32_to_bits(math.exp(10.25 as f32)) as i64)
    show(math.pow(base, 3.0))
    show(math.pow(base, 0.5))
    show(math.exp(-745.0))
    return 0
}
"#;
    let dir = locate_test_dir("m354");
    fs::write(dir.join("main.str"), program).unwrap();
    let (code, fast, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, checked, stderr) = strata_in(&dir, None, &["run", "--debug", "main.str"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fast, checked, "an optimized build and a --debug one differ");
    let want = [
        0xBFE2699022ADC4C1u64 as i64,
        0xBFE2699022ADC4C1u64 as i64,
        0xBF7D877F,
        0xBF7D877F,
        0x46DCF515,
        0xC020000000000000u64 as i64,
        0x7FF8000000000000u64 as i64,
        1,
    ];
    let got: Vec<i64> = fast.lines().map(|l| l.trim().parse().unwrap()).collect();
    assert_eq!(got, want, "{fast}");
}

#[test]
fn test_m355_the_missing_math() {
    // Kept in Rust: it compares an optimized build with a `--debug` one.
    let program = r#"use std.io
use std.math

var a: f64 = 0.1
var big: f64 = 1.7976931348623157e308
var y: f64 = -1.0
var n: i64 = -7

fn show(x: f64) {
    io.println_i64(math.f64_to_bits(x) as i64)
}

let AT_COMPILE: f64 = math.atan2(1.0, -1.0) + math.cbrt(2.0) + math.fma(0.1, 10.0, -1.0)

up fn main() -> i64 {
    show(math.fma(a, 10.0, -1.0))
    show(math.fma(big, 2.0, -big))
    show(math.atan2(0.0, y * 0.0))
    show(math.atan2(1.0, y) + math.cbrt(2.0) + math.fma(a, 10.0, -1.0))
    show(AT_COMPILE)
    show(math.hypot(3.0e-320, 4.0e-320))
    show(math.fast_sin(a) - math.sin(a))
    io.println_i64(math.div_floor[i64](n, 2))
    io.println_i64(math.mod_floor[i64](n, 2))
    io.println_i64(math.sat_add[i8](100, 100) as i64)
    io.println_i64(math.isqrt[u64](0xFFFFFFFFFFFFFFFF) as i64)
    return 0
}
"#;
    let dir = locate_test_dir("m355");
    fs::write(dir.join("main.str"), program).unwrap();
    let (code, fast, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, checked, stderr) = strata_in(&dir, None, &["run", "--debug", "main.str"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fast, checked, "an optimized build and a --debug one differ");
    let lines: Vec<&str> = fast.lines().collect();
    // fma rounds once: 2^-54 where `a * 10.0 - 1.0` gives 0; MAX * 2 - MAX is MAX, not infinity.
    assert_eq!(lines[0], (0x3C90000000000000u64 as i64).to_string());
    assert_eq!(lines[1], (0x7FEFFFFFFFFFFFFFu64 as i64).to_string());
    // atan2(+0, -0) is pi.
    assert_eq!(lines[2], (0x400921FB54442D18u64 as i64).to_string());
    // The same sum when running and when compiling.
    assert_eq!(lines[3], lines[4]);
    assert_eq!(lines[5], 0x2788.to_string());
    assert_eq!(lines[6], "0", "fast_sin(0.1) differs from sin(0.1)");
    assert_eq!(&lines[7..], &["-4", "1", "127", "4294967295"]);
}

#[test]
fn test_m356_fixed_point_numbers() {
    // Kept in Rust: it compares an optimized build with a `--debug` one.
    let program = r#"use std.io
use std.mem
use kit.math.fixed

up fn main() -> i64 {
    var arena = mem.Arena.pages(65536)
    defer arena.destroy()
    // A tenth is 429496730 steps, a little over; ten of them are exactly ten times that.
    let tenth = fixed.parse("0.1")
    if tenth == null { return 1 }
    var sum = fixed.ZERO
    loop i in 0..10 { sum = sum.add(tenth) }
    io.println(sum.to_text(10, &arena))
    io.println(fixed.ONE.div(fixed.from_int(3)).to_text(12, &arena))
    io.println(fixed.from_int(2).sqrt().to_text(9, &arena))
    io.println(fixed.sin(fixed.from_int(1000000)).to_text(9, &arena))
    io.println(fixed.atan2(fixed.from_int(1), fixed.from_int(-1)).to_text(9, &arena))
    return 0
}
"#;
    let dir = locate_test_dir("m356");
    fs::write(dir.join("main.str"), program).unwrap();
    let (code, fast, stderr) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, checked, stderr) = strata_in(&dir, None, &["run", "--debug", "main.str"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fast, checked, "an optimized build and a --debug one differ");
    // sin(1e6) = -0.349993502..., 3pi/4 = 2.356194490...
    assert_eq!(fast, "1.0000000009\n0.333333333256\n1.414213562\n-0.349993502\n2.356194490\n");
}

#[test]
fn test_bug278_a_value_copied_to_itself_does_not_stop_the_compiler() {
    // Kept in Rust: the compiler itself never finished, so the build runs on a thread of its
    // own with a time limit. `v1 |= 0` is left as a copy of `v1` to itself, and the check of the
    // register assignment took `[v1, v1]` and `[v1]` for different answers each time round.
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let ran = compile_and_run_snippet(
            "bug278",
            r#"
use std.io

fn f4() -> i64 {
    var t: i64 = 0
    var sb: i64 = 2
    var v1: i64 = 1
    v1 |= (sb -% sb)
    loop v3 in 0..(if v1 >= 1 { 1 } else { 1 }) {
        t = (if 1 < sb { sb } else { 1 })
        if v3 == 1 { continue }
        v1 +%= 1
    }
    return t + v1
}

up fn main() -> i64 {
    io.println_i64(f4())
    return 0
}
"#,
        );
        let _ = send.send(ran);
    });
    let (code, out) = receive
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the compiler did not finish building the program");
    assert_eq!((code, out.as_str()), (0, "4\n"));
}

#[test]
fn test_bug279_the_same_source_builds_the_same_program_every_time() {
    // Kept in Rust: it compares the files the compiler writes. A loop of a known count whose
    // body is several blocks is unrolled, each copy naming the body's own values afresh; they
    // were named in a hash set's order, which differs each time one is made, and a value's name
    // decides its register.
    let dir = locate_test_dir("bug279");
    let src = dir.join("main.str");
    fs::write(
        &src,
        r#"use std.io

fn tally(data: []i64, bias: i64) -> i64 {
    var total: i64 = 0
    loop i in 0..6 {
        let a = data[i] * 3 + bias
        let b = a ^ (a >> 2)
        let c = b + i * 7
        let d = c - (a & 5)
        if c > 10 {
            total += d - a
        } else {
            total -= b + d
        }
    }
    return total
}

up fn main() -> i64 {
    var d: [8]i64 = [5, -3, 12, 7, 0, 9, 1, 4]
    io.println_i64(tally(d[0..8], 2))
    return 0
}
"#,
    )
    .unwrap();
    let build = || compile_file(&src, Some(std_dir())).unwrap_or_else(|e| panic!("{e}")).link.exe_bytes;
    let first = build();
    for again in 1..12 {
        assert!(build() == first, "build {again} of the same source differs from the first");
    }
    let (code, out) = compile_and_run_file(&src);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!((code, out.as_str()), (0, "108\n"));
}

#[test]
fn test_bug336_a_copy_of_a_constant_that_is_zeroed_reads_as_zero() {
    // Kept in Rust: it runs one program as a release build and as a `--debug` one.
    // `var t = K` copies a module-level constant into a slot, and a load from the slot was
    // folded to the constant's bytes until something wrote memory. `t = P { a: 0, b: 0 }` is a
    // `MemZero`, which was not counted as a write: `t.a` read 7 in a `--debug` build, and in a
    // release build once `&t` was used later.
    let src = r#"use std.fmt

type P = { a: i32, b: i32 }
type Q = { a: u8, b: u8, c: u8, d: u8 }
type Kind = | A | B | C
type Row = { k: Kind, n: u8 }
let K = P { a: 7, b: 9 }
let KQ = Q { a: 1, b: 2, c: 3, d: 4 }
let ROWS: [3]Row = [Row { k: Kind.C, n: 5 }, Row { k: Kind.B, n: 6 }, Row { k: Kind.A, n: 7 }]

var sink: i64 = 0
fn keep(p: *P) { sink += p.a as i64 }
fn keepq(p: *Q) { sink += p.a as i64 }
var keep_slot: ?fn(*P) = null
var keepq_slot: ?fn(*Q) = null

fn one() -> i64 {
    var t = K
    t = P { a: 0, b: 0 }
    return t.a as i64 * 100 + t.b as i64
}

fn two() -> i64 {
    var t = K
    t = P { a: 0, b: 0 }
    let r = t.a as i64 * 100 + t.b as i64
    let f = keep_slot
    if f != null { f(&t) }
    return r
}

fn three() -> i64 {
    var q = KQ
    q = Q { a: 0, b: 0, c: 0, d: 0 }
    let r = q.a as i64 + q.d as i64 * 10
    let f = keepq_slot
    if f != null { f(&q) }
    return r
}

fn four(i: i64) -> i64 {
    var row = ROWS[0]
    row = Row { k: Kind.A, n: 0 }
    let r = (row.k as i64) * 10 + row.n as i64
    return r + i
}

fn five() -> i64 {
    var arr: [2]P = [K, K]
    arr[0] = P { a: 0, b: 0 }
    let r = arr[0].a as i64 * 100 + arr[1].a as i64
    let f = keep_slot
    if f != null { f(&arr[0]) }
    return r
}

let C1 = one()
let C4 = four(0)

up fn main() -> i64 {
    keep_slot = keep
    keepq_slot = keepq
    fmt.println("{} {} {} {} {} | compile time {} {}", one(), two(), three(), four(0), five(), C1, C4)
    return 0
}
"#;
    let want = "0 0 0 0 7 | compile time 0 0\n";
    let (code, out) = compile_and_run_snippet("bug336", src);
    assert_eq!((code, out.as_str()), (0, want), "release");
    let dir = locate_test_dir("bug336");
    fs::write(dir.join("main.str"), src).unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "main.str", "--debug"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!((code, out.as_str()), (0, want), "--debug: {err}");
}

#[test]
fn test_bug355_a_stack_names_the_line_of_code_after_a_check() {
    // Kept in Rust: it reads the stack a `--debug` program writes as it stops.
    // The code that goes on with a statement after its null check is in a block of its own,
    // with no position before it. Its line was that of the block laid out before it, the
    // failing side of an earlier statement's check: the call on line 14 was said to be on
    // line 12. `shallow` is inlined, where the inliner made the same mistake of the call's
    // line; `deep` is called, where code generation made it.
    let dir = locate_test_dir("bug355");
    let program = |callee: &str| {
        format!(
            "use std.io\nuse std.mem\n\nfn shallow(x: u8) -> i64 {{\n    panic(\"stopped\")\n}}\n\n\
             fn deep(x: u8) -> i64 {{\n    var s: i64 = 0\n    loop i in 0..3 {{ s += i }}\n    if x == 7 {{ panic(\"stopped\") }}\n    return s\n}}\n\n\
             fn main() {{\n    let p = mem.heap_alloc(8)\n    p[0] = 7\n    io.println(\"a\")\n    let v = {callee}(p[0])\n    io.println(\"b\")\n}}\n"
        )
    };
    for (callee, inside) in [("shallow", 5), ("deep", 11)] {
        fs::write(dir.join("main.str"), program(callee)).unwrap();
        let (code, out, err) = strata_in(&dir, None, &["run", "main.str", "--debug"]);
        assert_ne!(code, 0, "{callee}: {out}{err}");
        let stack = err.split("the stack, innermost first:\n").nth(1).unwrap_or_else(|| panic!("{callee}: no stack in: {err}"));
        let lines: Vec<&str> = stack.lines().take(2).map(str::trim).collect();
        assert_eq!(lines, [format!("main.str:{inside}"), "main.str:19".to_string()], "{callee}: {err}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug342_a_failing_test_is_not_cached_as_passed_by_another_of_its_name() {
    // Kept in Rust: it runs `strata test` twice and reads what the second run kept.
    // Passes were kept by name: of two tests named alike, the failure removed the name and the
    // pass after it put it back, and the next run took both as passed.
    let dir = locate_test_dir("bug342");
    let tmp = dir.join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    fs::write(
        dir.join("dup.str"),
        "test \"same\" {\n    assert(1 == 2)\n}\n\ntest \"same\" {\n    assert(2 == 2)\n}\n\nfn main() {}\n",
    )
    .unwrap();
    let test = || -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_strata"))
            .args(["test", "dup.str"])
            .current_dir(&dir)
            .env_remove("STRATA_HOME")
            .env("TMP", &tmp)
            .env("TEMP", &tmp)
            .output()
            .unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"))
    };
    let (code, first) = test();
    assert_eq!(code, 1, "{first}");
    assert!(first.contains("1 passed, 1 failed."), "{first}");
    let (code, second) = test();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 1, "{second}");
    assert!(second.contains("test same ... FAILED"), "{second}");
    assert!(second.contains("test same ... ok (cached)"), "{second}");
    assert!(second.contains("1 passed (1 cached), 1 failed."), "{second}");
}

#[test]
fn test_bug345_a_project_debug_build_writes_its_pdb() {
    // Kept in Rust: it checks the files `strata build` leaves in a project.
    // The program's debug directory names `app.pdb`; only a build of one file wrote it.
    let dir = locate_test_dir("bug345");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("strata.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nkind = \"exe\"\nentry = \"src/main.str\"\n").unwrap();
    fs::write(dir.join("src").join("main.str"), "use std.io\n\nfn main() {\n    io.println(\"x\")\n}\n").unwrap();
    let pdb = dir.join("build").join("debug").join("app.pdb");
    let (code, _, err) = strata_in(&dir, None, &["build", "--debug"]);
    assert_eq!(code, 0, "{err}");
    assert!(fs::metadata(&pdb).is_ok_and(|m| m.len() > 0), "no {} after: {err}", pdb.display());
    // One that is gone is made again, though the program itself is up to date.
    fs::remove_file(&pdb).unwrap();
    let (code, _, err) = strata_in(&dir, None, &["build", "--debug"]);
    assert_eq!(code, 0, "{err}");
    assert!(pdb.is_file(), "the .pdb was not made again: {err}");
    let (_, _, err) = strata_in(&dir, None, &["build", "--debug"]);
    assert!(err.contains("Up to date"), "{err}");
    // A release build names none and writes none.
    let (code, _, err) = strata_in(&dir, None, &["build"]);
    assert_eq!(code, 0, "{err}");
    assert!(!dir.join("build").join("release").join("app.pdb").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug321_a_string_constant_has_its_bytes_at_compile_time() {
    // The lexer keeps a string's bytes one to a character, and the evaluator counted and read
    // the characters' UTF-8: a byte of 128 or more was two. `LEN` was 6 and `SECOND` 131.
    let src = "use std.fmt\n\nlet TEXT = \"\\xC3\\xA9\\xFF\"\nlet LEN = TEXT.len\nlet SECOND = TEXT[1]\nlet THIRD = TEXT[2]\nlet WRITTEN = \"\u{e9}\u{20ac}\"\nlet WRITTEN_LEN = WRITTEN.len\nlet LAST = WRITTEN[4]\n\nfn main() {\n    var room: [TEXT.len]u8 = [0; TEXT.len]\n    room[0] = 1\n    fmt.println(\"{} {} {} {} {} {} | {} {} {} {} {}\", LEN, SECOND, THIRD, room.len, WRITTEN_LEN, LAST, TEXT.len, TEXT[1], TEXT[2], WRITTEN.len, WRITTEN[4])\n}\n";
    let (code, out) = compile_and_run_snippet("bug321", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "3 169 255 3 5 172 | 3 169 255 5 172\n");
}

#[test]
fn test_bug325_two_locals_of_one_name_are_two_to_the_escape_check() {
    // What a local may point into was kept by its name for the whole function, so the `p`
    // returned here, which only ever held a parameter, was taken to hold `&x`.
    let src = r#"use std.fmt

fn pick(a: *i64, first: bool) -> *i64 {
    if first {
        var x: i64 = 1
        let p = &x
        p.* += 1
    } else {
        let p = a
        return p
    }
    loop it in 0..2 {
        var y: i64 = it
        let cur = &y
        cur.* += 1
    }
    let cur = a
    return cur
}

fn main() {
    var n: i64 = 5
    fmt.println("{} {}", pick(&n, true).*, pick(&n, false).*)
}
"#;
    let (code, out) = compile_and_run_snippet("bug325", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "5 5\n");
    // A local that does hold a local's address is still refused, in an inner block, when an
    // outer local of its name does not, and so is one read after its block has closed over it.
    let inner = "fn f(a: *i64) -> *i64 {\n    let p = a\n    if a.* > 0 {\n        var x: i64 = 1\n        let p = &x\n        return p\n    }\n    return p\n}\n\nfn main() {\n    var n: i64 = 1\n    let _ = f(&n)\n}\n";
    let msg = check_snippet_error("bug325_inner", inner);
    assert!(msg.contains("cannot return pointer or slice referencing local variable 'x'"), "{msg}");
    let shadow = "fn f(a: *i64) -> *i64 {\n    var x: i64 = 1\n    let p = &x\n    if a.* > 0 {\n        let p = a\n        p.* += 1\n    }\n    return p\n}\n\nfn main() {\n    var n: i64 = 1\n    let _ = f(&n)\n}\n";
    let msg = check_snippet_error("bug325_shadow", shadow);
    assert!(msg.contains("cannot return pointer or slice referencing local variable 'x'"), "{msg}");
}

#[test]
fn test_bug322_a_field_of_a_tuple_inside_a_tuple() {
    // `t.0.1` was `t.` and the float `0.1`: digits after a `.` are a field and nothing more.
    let src = r#"use std.fmt

type Pair = { at: (i64, (i64, i64)) }

fn main() {
    var t: ((i64, i64), i64) = ((1, 2), 3)
    t.0.1 = 20
    let deep: (i64, (i64, (i64, i64))) = (4, (5, (6, 7)))
    let p = Pair { at: (8, (9, 10)) }
    let half = 0.5
    fmt.println("{} {} {} {} {} {} {}", t.0.0, t.0.1, t.1, deep.1.1.0, deep.1.1.1, p.at.1.0, half)
}
"#;
    let (code, out) = compile_and_run_snippet("bug322", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "1 20 3 6 7 9 0.5\n");
}

#[test]
fn test_bug332_a_debug_build_names_a_division_by_zero() {
    // Kept in Rust: it reads what a program that stops writes to its error stream.
    // `/`, `%`, `/=` and `%=` by a zero known only at run time ended a `--debug` program with
    // the processor's fault and nothing written. A unary `-` that overflows named no line.
    let dir = locate_test_dir("bug332");
    fs::create_dir_all(&dir).unwrap();
    let program = |body: &str| {
        format!("use std.fmt\nuse std.env\nuse std.mem\n\nfn work(n: i64) -> i64 {{\n    var x: i64 = 7 + n\n{body}\n    return x\n}}\n\nfn main() {{\n    var arena = mem.Arena.pages(4096)\n    let n = (env.args(&arena).len as i64) - 1\n    fmt.println(\"{{}}\", work(n))\n}}\n")
    };
    let cases = [
        ("    x = x / n", "division by zero in", "(main.str:7: `/` on i64)"),
        ("    x = x % n", "division by zero in", "(main.str:7: `%` on i64)"),
        ("    x /= n", "division by zero in", "(main.str:7: `/=` on i64)"),
        ("    x %= n", "division by zero in", "(main.str:7: `%=` on i64)"),
        ("    let small = (x - 7) as u8\n    x = (9 % small) as i64", "division by zero in", "(main.str:8: `%` on u8)"),
        ("    x = -9223372036854775807 - 1 + n\n    x = -x", "integer overflow in", "(main.str:8: unary `-` on i64)"),
    ];
    for (body, what, at) in cases {
        fs::write(dir.join("main.str"), program(body)).unwrap();
        let (code, out, err) = strata_in(&dir, None, &["run", "main.str", "--debug"]);
        assert_eq!(code, 1, "{body}: {out}{err}");
        assert!(err.contains(what) && err.contains(at), "{body}: {err}");
        assert!(err.contains("the stack, innermost first:"), "{body}: {err}");
    }
    // A divisor that is not zero divides as before, and a float divided by zero is a float.
    fs::write(
        dir.join("main.str"),
        "use std.fmt\n\nfn main() {\n    var a: i64 = 17\n    var z: f64 = 0.0\n    a /= 5\n    a %= 2\n    fmt.println(\"{} {} {}\", a, 17 / (a + 4), 1.0 / z)\n}\n",
    )
    .unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "main.str", "--debug"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.replace("\r\n", "\n"), "1 3 inf\n");
}

#[test]
fn test_bug347_the_formatter_keeps_how_a_value_is_spelled() {
    // A pattern's character or hex number came out as a decimal number, a string's `\x`
    // escapes that spell UTF-8 as the characters, and the parentheses that say how `|`, `<<`,
    // `&&` and `||` group were dropped.
    let src = "fn kind(c: u8, bytes: []u8, a: bool, b: bool, d: bool) -> i64 {\n    let w = (bytes[7] as u64) | ((bytes[8] as u64) << 8)\n    let q = a || (b && d)\n    let s = \"Se\\xCC\\x81a\"\n    let r = r\"\\\\.\\pipe\\x\"\n    return match c {\n        '+' => 1\n        0x80..=0xBF => 2\n        '\\n' | '\\t' => 3\n        200 => 4\n        _ => 0\n    }\n}\n";
    let formatted = format_source(src, "main.str").unwrap();
    assert_eq!(formatted, src);
    // What is not an operand's own grouping is still tidied: parentheses round a whole value
    // or a name go, a raw tab in a string becomes its escape, and a pattern is spaced one way.
    let loose = "fn f(c: i64, w: i64) -> i64 {\n    let odd = ( w )\n    let whole = (w + 1)\n    let s = \"a\tb\"\n    return match c {\n        0x10 ..= 0x1F => (whole)\n        - 1 => odd\n        _ => 0\n    }\n}\n";
    let tidy = "fn f(c: i64, w: i64) -> i64 {\n    let odd = w\n    let whole = w + 1\n    let s = \"a\\tb\"\n    return match c {\n        0x10..=0x1F => whole\n        -1 => odd\n        _ => 0\n    }\n}\n";
    let formatted = format_source(loose, "main.str").unwrap();
    assert_eq!(formatted, tidy);
    assert_eq!(format_source(&formatted, "main.str").unwrap(), formatted);
}

#[test]
fn test_bug341_the_test_run_does_not_wait_for_what_a_test_started() {
    // Kept in Rust: it times `strata test`.
    // A process a test starts has the test program's output open, and the run read that output
    // to its end: eleven seconds here, and past the time limit for as long as the process lived.
    let dir = locate_test_dir("bug341");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("main.str"),
        "use std.proc\n\ntest \"leaves a process behind\" {\n    let c = proc.spawn(\"ping -n 12 127.0.0.1\") catch { return }\n    assert(c.pid != 0)\n}\n\ntest \"second\" {\n    assert(2 == 2)\n}\n\nfn main() {}\n",
    )
    .unwrap();
    let from = std::time::Instant::now();
    let (code, out, err) = strata_in(&dir, None, &["test", "main.str", "--no-cache"]);
    let took = from.elapsed();
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("2 test(s) passed."), "{out}");
    assert!(took.as_secs() < 8, "the run took {took:?}");
    // Past its limit a test is stopped with what it started, at the limit.
    fs::write(
        dir.join("main.str"),
        "use std.proc\n\ntest \"never ends\" {\n    let c = proc.spawn(\"ping -n 15 127.0.0.1\") catch { return }\n    var n: i64 = c.pid as i64\n    loop n != 0 {\n        n = n | 1\n    }\n}\n\nfn main() {}\n",
    )
    .unwrap();
    let from = std::time::Instant::now();
    let (code, out, err) = strata_in(&dir, None, &["test", "main.str", "--no-cache", "--timeout", "2"]);
    let took = from.elapsed();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("it did not finish within 2 s"), "{out}");
    assert!(took.as_secs() < 9, "the run took {took:?}");
}

#[test]
fn test_bug351_rename_changes_the_name_under_the_cursor_and_no_other() {
    // Kept in Rust: it talks to the language server as an editor does.
    // Rename and references went by spelling: every `i` in every open document was one name.
    use std::io::Cursor;

    fn frame(json: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{}", json.len(), json).into_bytes()
    }
    // Lines:  0 type, 2 fn first, 3 loop i, 4 use of i, 5 total += p.total, 9 fn second, 10 loop i, 11 use.
    let text = "type P = { total: i64 }\n\nfn first(p: P) -> i64 {\n    var total: i64 = 0\n    loop i in 0..3 {\n        total += i\n    }\n    return total + p.total\n}\n\nfn second() -> i64 {\n    var n: i64 = 0\n    loop i in 0..4 {\n        n += i\n    }\n    return n\n}\n";
    let open = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///two.str","languageId":"strata","version":1,"text":"{}"}}}}}}"#,
        text.replace('\n', "\\n")
    );
    let ask = |id: usize, method: &str, line: usize, character: usize, extra: &str| {
        format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"textDocument/{method}","params":{{"textDocument":{{"uri":"file:///two.str"}},"position":{{"line":{line},"character":{character}}}{extra}}}}}"#
        )
    };
    let mut input = Vec::new();
    input.extend(frame(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#));
    input.extend(frame(&open));
    // The first function's `i`, at its declaration.
    input.extend(frame(&ask(2, "rename", 4, 9, r#","newName":"k""#)));
    input.extend(frame(&ask(3, "references", 5, 17, "")));
    // The local `total`, and then the field of that spelling.
    input.extend(frame(&ask(4, "rename", 3, 9, r#","newName":"sum""#)));
    input.extend(frame(&ask(5, "rename", 7, 22, r#","newName":"sum""#)));
    input.extend(frame(&ask(6, "references", 7, 22, "")));
    // The function `second`, and a name that cannot be one.
    input.extend(frame(&ask(7, "rename", 10, 4, r#","newName":"other""#)));
    input.extend(frame(&ask(8, "rename", 10, 4, r#","newName":"loop""#)));
    input.extend(frame(r#"{"jsonrpc":"2.0","id":9,"method":"shutdown","params":null}"#));
    input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));
    let mut reader = Cursor::new(input);
    let mut out_bytes = Vec::new();
    strata::lsp::serve_lsp(&mut reader, &mut out_bytes).expect("serve_lsp");
    let mut out_reader = Cursor::new(out_bytes);
    let mut msgs = Vec::new();
    while let Some(m) = strata::lsp::read_lsp_message(&mut out_reader).expect("read_lsp") {
        if !m.contains("publishDiagnostics") {
            msgs.push(m);
        }
    }
    assert_eq!(msgs.len(), 9, "{msgs:?}");
    let lines = |m: &str| -> Vec<usize> {
        m.split("\"start\":{\"line\":").skip(1).map(|rest| rest.split(',').next().unwrap().parse().unwrap()).collect()
    };
    // The first `i`: its declaration and its one use, and nothing of the second function's.
    assert_eq!(lines(&msgs[1]), [4, 5], "{}", msgs[1]);
    assert_eq!(msgs[1].matches("\"newText\":\"k\"").count(), 2);
    assert_eq!(lines(&msgs[2]), [4, 5], "{}", msgs[2]);
    // The local `total` is three places; the field is not among them.
    assert_eq!(lines(&msgs[3]), [3, 5, 7], "{}", msgs[3]);
    assert!(msgs[3].contains("\"character\":11},\"end\":{\"line\":7,\"character\":16}"), "{}", msgs[3]);
    // A field is not renamed, and the editor is told why; its references are the two members.
    assert!(msgs[4].contains("\"error\"") && msgs[4].contains("is a field, a method"), "{}", msgs[4]);
    assert_eq!(lines(&msgs[5]), [0, 7], "{}", msgs[5]);
    assert_eq!(lines(&msgs[6]), [10], "{}", msgs[6]);
    assert!(msgs[7].contains("\"error\"") && msgs[7].contains("cannot be a name"), "{}", msgs[7]);
}

#[test]
fn test_bug328_bug331_a_choice_has_one_function_for_its_names_and_one_to_parse_them() {
    // `Kind.parse`, `k.name()` and a failed assert's variant names were written out in full at
    // every use. Each is now one function a choice; `parse` goes by length, then by the bytes
    // that tell the names apart.
    let src = r#"use std.fmt
use std.iter

type Key =
    | A
    | Ab
    | Abc
    | Abd
    | Xbc
    | Left
    | Lift
    | Loft
    | LeftShift
    | LeftCtrl_
    | RightCtrl
    | F1
    | F2
    | F10
    | F11
    | F12

fn show(s: str) {
    let k = Key.parse(s)
    if k != null {
        fmt.print("{}={} ", s, k.name())
    } else {
        fmt.print("{}=- ", s)
    }
}

fn main() {
    loop k in Key.variants() {
        let again = Key.parse(k.name())
        assert(again != null && again == k)
    }
    show("A")
    show("Ab")
    show("Abc")
    show("Abe")
    show("abc")
    show("")
    show("Lyft")
    show("Loft")
    show("LeftShift")
    show("LeftShifx")
    show("LeftCtrl_")
    show("F1")
    show("F13")
    show("F12")
    show("F120")
    fmt.println("")
    let p = &Key.F10
    fmt.println("{} {}", p.name(), Key.Xbc.name())
}
"#;
    let (code, out) = compile_and_run_snippet("bug328", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out,
        "A=A Ab=Ab Abc=Abc Abe=- abc=- =- Lyft=- Loft=Loft LeftShift=LeftShift LeftShifx=- LeftCtrl_=LeftCtrl_ F1=F1 F13=- F12=F12 F120=- \nF10 Xbc\n"
    );
    // A failed assert still shows both sides by name.
    let dir = locate_test_dir("bug331");
    fs::create_dir_all(&dir).unwrap();
    let variants: String = (0..200).map(|i| format!("    | Key{i}\n")).collect();
    let asserts: String = (0..300).map(|i| format!("    assert(pick({}) == Key.Key{})\n", i % 200, i % 200)).collect();
    let arms: String = (0..199).map(|i| format!("        {i} => Key.Key{i}\n")).collect();
    let program = format!(
        "use std.fmt\n\ntype Key =\n{variants}\nfn pick(n: i64) -> Key {{\n    return match n {{\n{arms}        _ => Key.Key199\n    }}\n}}\n\nfn main() {{\n{asserts}    let last = Key.parse(\"Key199\")\n    fmt.println(\"{{}}\", last != null)\n    assert(pick(3) == Key.Key4)\n}}\n"
    );
    fs::write(dir.join("main.str"), program).unwrap();
    let from = std::time::Instant::now();
    let (code, _, err) = strata_in(&dir, None, &["build", "main.str", "-o", "main.exe"]);
    let took = from.elapsed();
    assert_eq!(code, 0, "{err}");
    // 24 seconds and 5.6 MB when each assert carried the choice's names twice.
    assert!(took.as_secs() < 12, "the build took {took:?}");
    let size = fs::metadata(dir.join("main.exe")).unwrap().len();
    assert!(size < 1_000_000, "the program is {size} bytes");
    let run = Command::new(dir.join("main.exe")).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&run.stderr).replace("\r\n", "\n");
    assert!(String::from_utf8_lossy(&run.stdout).starts_with("true"));
    assert!(text.contains("pick(3):") && text.contains("Key3") && text.contains("Key.Key4:") && text.contains("Key4"), "{text}");
}

#[test]
fn test_large_generated_programs_compile_in_step_with_their_size() {
    // Kept in Rust: it times the compiler. Each shape took time that grew with the square or
    // the cube of its size, or doubled with each level (BUGS 284, 326, 327, 329): tens of
    // seconds to minutes at these sizes, and under a second each now.
    let dir = locate_test_dir("bug284");
    fs::create_dir_all(&dir).unwrap();
    let n = 3000;
    let arms: String = (0..n).map(|i| format!("        {i} => {}\n", i * 7 % 13)).collect();
    let tested = format!(
        "use std.fmt\n\nfn f(x: i64, y: i64) -> i64 {{\n    let v = match x {{\n{arms}        _ => -1\n    }}\n    if v == 3 {{\n        return y\n    }}\n    return v\n}}\n\nfn main() {{\n    fmt.println(\"{{}} {{}} {{}}\", f(5, 9), f(6, 9), f(-4, 9))\n}}\n"
    );
    let fields: String = (0..n).map(|i| format!("    f{i}: i64 = {i},\n")).collect();
    let reads: String = (0..n).map(|i| format!("    s += r.f{i}\n")).collect();
    let record = format!("use std.fmt\n\ntype R = {{\n{fields}}}\n\nfn main() {{\n    var r = R {{}}\n    var s: i64 = 0\n{reads}    fmt.println(\"{{}}\", s)\n}}\n");
    let generic: String = (0..n).map(|i| format!("fn g{i}[T](x: T) -> T {{\n    let y = x\n    return y\n}}\n\n")).collect();
    let generics = format!("use std.fmt\n\n{generic}fn main() {{\n    fmt.println(\"{{}}\", g0[i64](1) + g{}[i64](2))\n}}\n", n - 1);
    let mut nested = "b".to_string();
    for _ in 0..20 {
        nested = format!("wrap(B {{ n: if {nested} == b {{ 1 }} else {{ 0 }} }})");
    }
    let equal = format!("use std.fmt\n\ntype B = {{ n: i64 }}\n\nfn wrap(x: B) -> B {{\n    return x\n}}\n\nfn main() {{\n    let b = B {{ n: 1 }}\n    fmt.println(\"{{}}\", {nested} == b)\n}}\n");
    let cases = [
        ("tested", tested, "9 9 -1\n".to_string()),
        ("record", record, format!("{}\n", n * (n - 1) / 2)),
        ("generics", generics, "3\n".to_string()),
        ("equal", equal, "true\n".to_string()),
    ];
    for (name, source, want) in cases {
        fs::write(dir.join("main.str"), source).unwrap();
        let from = std::time::Instant::now();
        let (code, out, err) = strata_in(&dir, None, &["run", "main.str"]);
        let took = from.elapsed();
        assert_eq!(code, 0, "{name}: {err}");
        assert_eq!(out.replace("\r\n", "\n"), want, "{name}");
        assert!(took.as_secs() < 15, "{name} took {took:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug334_bug335_bug337_filled_arrays_loop_elements_and_short_divides() {
    // Kept in Rust: it runs one program as a release build and as a `--debug` one.
    // An array filled with a value is written by doubling copies (335); a loop's variable
    // takes only the parts of the element its body reads (334); and a divide of two numbers
    // below 2^32 is the 32-bit one, chosen when the program runs (337). The divisions' sums
    // are those of the same numbers divided in Python: wide and narrow, of either sign, and by
    // -1.
    let src = r#"use std.fmt
use std.mem

type Rec = { id: i64, a: [14]i64, tag: u8 }
type Small = { x: i32, y: i32, z: i32 }
type Nest = { head: i64, pos: Small, pad: [10]i64, tail: i64 }

fn sum_ids(recs: []Rec) -> i64 {
    var s: i64 = 0
    loop r in recs { s += r.id }
    return s
}

fn sum_whole(recs: []Rec) -> i64 {
    var s: i64 = 0
    loop r in recs {
        let copy = r
        s += copy.a[13] + (copy.tag as i64)
    }
    return s
}

fn sum_nested(ns: []Nest) -> i64 {
    var s: i64 = 0
    loop i, n in ns {
        s += (n.pos.y as i64) + n.tail * i
        if n.pad[3] != 0 { s += 1000000 }
    }
    return s
}

fn write_part(ns: []Nest) -> i64 {
    var s: i64 = 0
    loop n in ns {
        var m = n.head
        m += 1
        s += m
    }
    return s
}

fn divs(a: []u64, b: []u64) -> u64 {
    var s: u64 = 0
    loop i in 0..a.len { s = s +% a[i] / b[i] +% a[i] % b[i] }
    return s
}

fn sdivs(a: []i64, b: []i64) -> i64 {
    var s: i64 = 0
    loop i in 0..a.len { s = s +% a[i] / b[i] +% a[i] % b[i] }
    return s
}

fn main() {
    var bytes: [65536]u8 = [0xFF; 65536]
    var words: [1000]i64 = [-7; 1000]
    var smalls: [37]Small = [Small { x: 1, y: -2, z: 3 }; 37]
    var one: [1]u16 = [9; 1]
    var three: [3]u32 = [0xDEADBEEF; 3]
    var total: i64 = 0
    loop i in 0..65536 { total += bytes[i] as i64 }
    var wsum: i64 = 0
    loop i in 0..1000 { wsum += words[i] }
    var ssum: i64 = 0
    loop i in 0..37 { ssum += (smalls[i].x + smalls[i].y * 10 + smalls[i].z * 100) as i64 }
    fmt.println("fill: {} {} {} {} {:x} {:x}", total, wsum, ssum, one[0], three[0], three[2])

    let n: i64 = 1000
    let recs = mem.heap_alloc((n * sizeof(Rec)) as u64) as ^Rec
    let nests = mem.heap_alloc((n * sizeof(Nest)) as u64) as ^Nest
    loop i in 0..n {
        recs[i] = Rec { id: i, a: [i; 14], tag: (i % 200) as u8 }
        nests[i] = Nest { head: i, pos: Small { x: 1, y: (i % 50) as i32, z: 3 }, pad: [0; 10], tail: 2 }
    }
    fmt.println("loops: {} {} {} {}", sum_ids(recs[0..n]), sum_whole(recs[0..n]), sum_nested(nests[0..n]), write_part(nests[0..n]))
    let m: i64 = 100000
    let ua = mem.heap_alloc((m * 8) as u64) as ^u64
    let ub = mem.heap_alloc((m * 8) as u64) as ^u64
    let sa = mem.heap_alloc((m * 8) as u64) as ^i64
    let sb = mem.heap_alloc((m * 8) as u64) as ^i64
    var seed: u64 = 88172645463325252
    loop i in 0..m {
        seed = seed *% 6364136223846793005 +% 1442695040888963407
        let wide = i % 4 == 0
        ua[i] = if wide { seed } else { seed >> 40 }
        seed = seed *% 6364136223846793005 +% 1442695040888963407
        ub[i] = (if i % 7 == 0 { seed >> 3 } else { seed >> 45 }) | 1
        sa[i] = (ua[i] as i64) >> (if i % 3 == 0 { 1 } else { 0 })
        if i % 5 == 0 { sa[i] = 0 - sa[i] }
        sb[i] = (ub[i] >> 1) as i64 + 1
        if i % 11 == 0 { sb[i] = 0 - sb[i] }
        if i % 97 == 0 { sb[i] = -1 }
    }
    fmt.println("div: {:x} {}", divs(ua[0..m], ub[0..m]), sdivs(sa[0..m], sb[0..m]))
}
"#;
    let want = "fill: 16711680 -7000 10397 9 deadbeef deadbeef\nloops: 499500 599000 1023500 500500\ndiv: baa8fc0ddfbce1e4 -230092382557896455\n";
    let (code, out) = compile_and_run_snippet("bug335", src);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, want);
    let dir = locate_test_dir("bug335_debug");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.str"), src).unwrap();
    let (code, out, err) = strata_in(&dir, None, &["run", "main.str", "--debug"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.replace("\r\n", "\n"), want);
}


#[test]
fn test_bug330_a_variable_never_read_is_reported_in_every_file_of_the_program() {
    // Kept in Rust: it reads the warnings a build of two files writes.
    // Only the file the build started from was looked at; `part.str` said nothing.
    let dir = locate_test_dir("bug330");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("part.str"), "use std.vec\n\nup fn twice(n: i64) -> i64 {\n    let spare = n + 1\n    var other: i64 = 3\n    return n * 2\n}\n").unwrap();
    fs::write(dir.join("main.str"), "use std.fmt\nuse part\n\nfn main() {\n    let unread = 5\n    fmt.println(\"{}\", part.twice(4))\n}\n").unwrap();
    let (code, out, _) = strata_in(&dir, None, &["run", "main.str"]);
    assert_eq!(code, 0);
    assert_eq!(out.replace("\r\n", "\n"), "8\n");
    let (code, out, err) = strata_in(&dir, None, &["check", "main.str"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{err}");
    let err = format!("{out}{err}");
    for want in ["main.str:5:5: warning: unused variable 'unread'", "part.str:4:5: warning: unused variable 'spare'", "part.str:5:5: warning: unused variable 'other'"] {
        assert!(err.contains(want), "{want} is not in:\n{err}");
    }
    // The library's own files are not the program's: nothing of theirs is reported.
    assert_eq!(err.matches("warning:").count(), 3, "{err}");
}

#[test]
fn test_bug349_a_kit_is_checked_once_and_not_again_while_nothing_changes() {
    // Kept in Rust: it runs `strata check` and `strata build` in a project.
    // Each module of a kit was checked as a program of its own, loading what it imports again,
    // and a build checked the whole kit again though nothing had changed.
    let dir = locate_test_dir("bug349");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("strata.toml"), "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nkind = \"kit\"\n").unwrap();
    fs::write(dir.join("src").join("base.str"), "up type P = { x: i64, y: i64 }\n\nup fn sum(p: P) -> i64 {\n    return p.x + p.y\n}\n").unwrap();
    fs::write(dir.join("src").join("mid.str"), "use base\n\nup fn doubled(p: base.P) -> i64 {\n    let unread = 1\n    return base.sum(p) * 2\n}\n").unwrap();
    fs::write(dir.join("src").join("top.str"), "use base\nuse mid\n\nup fn all(p: base.P) -> i64 {\n    return base.sum(p) + mid.doubled(p)\n}\n").unwrap();
    let (code, out, err) = strata_in(&dir, None, &["check"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("kit shapes (3 modules)") || err.contains("kit shapes (3 modules)"), "{out}{err}");
    // A module that two others import is checked once, and what it says is said once.
    assert_eq!(err.matches("unused variable 'unread'").count(), 1, "{err}");
    let (code, _, err) = strata_in(&dir, None, &["build"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("kit shapes: 3 modules checked in"), "{err}");
    let (code, _, err) = strata_in(&dir, None, &["build"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("Up to date") && err.contains("kit shapes: 3 modules checked before"), "{err}");
    // A change to any module is checked, and a mistake in one that nothing imports is found.
    fs::write(dir.join("src").join("top.str"), "use base\nuse mid\n\nup fn all(p: base.P) -> i64 {\n    return base.sum(p) + mid.tripled(p)\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["build"]);
    let _ = fs::remove_dir_all(&dir);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("tripled"), "{err}");
}

#[test]
fn test_bug323_bug324_an_error_names_what_was_written_and_points_under_it() {
    // Kept in Rust: it reads what `strata check` writes for a file that does not compile.
    // A token was named as the compiler knows it (`Return`, `Float(0.1)`, `FatArrow`), an
    // operator likewise (`Add`); a column counted bytes, and the carets stood that many
    // spaces in, whatever tabs or letters beyond ASCII came before.
    let dir = locate_test_dir("bug323");
    fs::create_dir_all(&dir).unwrap();
    let shown = |source: &str| -> String {
        fs::write(dir.join("main.str"), source).unwrap();
        let (code, out, err) = strata_in(&dir, None, &["check", "main.str"]);
        assert_ne!(code, 0, "{source}");
        format!("{out}{err}").replace("\r\n", "\n")
    };
    let cases = [
        ("fn main() {\n    let x = (1 + return\n}\n", "found `return`"),
        ("fn main() {\n    var a: [3\n}\n", "expected ']', found the end of the line"),
        ("fn main() {\n    let x = => 2\n}\n", "found `=>`"),
        ("fn main() {\n    let x: = 2\n}\n", "expected type, found `=`"),
        ("fn f(a: i64, b: f64) -> i64 {\n    return a + b\n}\n\nfn main() {}\n", "operator '+' type mismatch: i64 vs f64"),
        ("fn main() {\n    let caf\u{e9} = 1\n}\n", "unexpected character '\u{e9}'"),
    ];
    for (source, want) in cases {
        let text = shown(source);
        assert!(text.contains(want), "{want} is not in:\n{text}");
        assert!(!text.contains("Ident(") && !text.contains("Newline") && !text.contains("FatArrow"), "{text}");
    }
    // After a tab and three two-byte letters: the column is counted in characters, and the
    // carets stand under the name, behind the line's own tab.
    let text = shown("fn main() {\n\tlet x: i64 = \"\u{e9}\u{e9}\u{e9}\" + nothing\n}\n");
    let _ = fs::remove_dir_all(&dir);
    assert!(text.contains("main.str:2:23: error: undefined symbol 'nothing'"), "{text}");
    assert!(text.contains("\n   | \t                     ^^^^^^^"), "{text}");
}

#[test]
fn test_bug339_two_builds_that_differ_have_two_debug_identities() {
    // Kept in Rust: it reads the debug directory of the programs `strata build --debug` writes.
    // The GUID a program and its `.pdb` share came from the `.pdb`'s name and the code's
    // length: a changed constant or a renamed local kept it.
    let dir = locate_test_dir("bug339");
    fs::create_dir_all(&dir).unwrap();
    let guid_of = |source: &str| -> Vec<u8> {
        fs::write(dir.join("main.str"), source).unwrap();
        let (code, _, err) = strata_in(&dir, None, &["build", "main.str", "--debug", "-o", "main.exe"]);
        assert_eq!(code, 0, "{err}");
        let bytes = fs::read(dir.join("main.exe")).unwrap();
        let at = bytes.windows(4).position(|w| w == b"RSDS").expect("a --debug program names its .pdb");
        bytes[at + 4..at + 20].to_vec()
    };
    let program = |number: i64, local: &str| format!("use std.io\n\nfn main() {{\n    let {local}: i64 = {number}\n    io.println_i64({local})\n}}\n");
    let first = guid_of(&program(41, "count"));
    assert_eq!(first, guid_of(&program(41, "count")), "the same program built twice");
    assert_ne!(first, guid_of(&program(42, "count")), "another constant");
    assert_ne!(first, guid_of(&program(41, "total")), "another local's name");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug344_a_cached_pass_goes_by_the_files_and_variables_the_test_read() {
    // Kept in Rust: it runs `strata test` several times over files it changes between runs.
    // A pass was kept while the program and what `testing.fixture` read were unchanged: a test
    // that read a file with `std.fs`, or an environment variable, was not run again when
    // those changed.
    let dir = locate_test_dir("bug344");
    fs::create_dir_all(&dir).unwrap();
    let tmp = dir.join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    fs::write(dir.join("data.txt"), "one").unwrap();
    fs::write(
        dir.join("main.str"),
        "use std.fs\nuse std.env\nuse std.mem\n\ntest \"reads a file\" {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    let text = fs.read_file(\"data.txt\", &arena) catch { \"\" }\n    assert(text.len > 0)\n}\n\ntest \"reads a variable\" {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    let v = env.get(\"BUG344_SETTING\", &arena) catch { null }\n    assert(v == null || v.len < 100)\n}\n\ntest \"writes a file, reads it and takes it away\" {\n    var arena = mem.Arena.pages(4096)\n    defer arena.destroy()\n    let _ = fs.write_file(\"scratch.txt\", \"x\") catch { 0 }\n    let text = fs.read_file(\"scratch.txt\", &arena) catch { \"\" }\n    assert(text.len == 1 && fs.delete_file(\"scratch.txt\"))\n}\n\ntest \"reads nothing\" {\n    assert(1 == 1)\n}\n\nfn main() {}\n",
    )
    .unwrap();
    let run = |setting: Option<&str>| -> String {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_strata"));
        cmd.args(["test", "main.str"]).current_dir(&dir).env("STRATA_HOME", repo_root()).env("TMP", &tmp).env("TEMP", &tmp).env_remove("BUG344_SETTING");
        if let Some(value) = setting {
            cmd.env("BUG344_SETTING", value);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
    };
    let cached = |text: &str, name: &str| text.contains(&format!("test {name} ... ok (cached)"));
    let names = ["reads a file", "reads a variable", "writes a file, reads it and takes it away", "reads nothing"];
    let first = run(None);
    assert!(names.iter().all(|n| !cached(&first, n)) && first.contains("4 test(s) passed."), "{first}");
    // Nothing changed: every pass holds, the one over a file that came and went too.
    let second = run(None);
    assert!(names.iter().all(|n| cached(&second, n)), "{second}");
    // The file is other than it was: the test that read it runs, the others do not.
    fs::write(dir.join("data.txt"), "two").unwrap();
    let third = run(None);
    assert!(!cached(&third, "reads a file") && cached(&third, "reads a variable") && cached(&third, "reads nothing"), "{third}");
    // And so with the variable, set and then set to something else.
    let fourth = run(Some("a"));
    assert!(cached(&fourth, "reads a file") && !cached(&fourth, "reads a variable"), "{fourth}");
    let fifth = run(Some("a"));
    assert!(cached(&fifth, "reads a variable"), "{fifth}");
    let sixth = run(Some("b"));
    assert!(!cached(&sixth, "reads a variable") && cached(&sixth, "reads nothing"), "{sixth}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bug348_fmt_and_lint_take_a_folder() {
    // Kept in Rust: it runs `strata fmt` and `strata lint` on a folder of files.
    // Each took one file: formatting or checking a project was a loop in the shell.
    let dir = locate_test_dir("bug348");
    fs::create_dir_all(dir.join("src").join("deep")).unwrap();
    fs::create_dir_all(dir.join("build")).unwrap();
    fs::write(dir.join("src").join("a.str"), "fn main() {\n    let x=1\n}\n").unwrap();
    fs::write(dir.join("src").join("deep").join("b.str"), "fn f() -> i64 {\n    return 1\n}\n").unwrap();
    fs::write(dir.join("build").join("made.str"), "fn   untidy(){}\n").unwrap();
    // With nothing given, the folder the command is run in; build output is not looked at.
    let (code, _, err) = strata_in(&dir, None, &["fmt", "--check"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("Needs formatting: src") && err.contains("a.str") && err.contains("1 of 2 files need formatting"), "{err}");
    assert!(!err.contains("b.str") && !err.contains("made.str"), "{err}");
    // A folder is checked or written, not printed.
    let (code, _, err) = strata_in(&dir, None, &["fmt", "src"]);
    assert_eq!(code, 2, "{err}");
    let (code, _, err) = strata_in(&dir, None, &["fmt", "src", "--write"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("Formatted") && err.contains("a.str") && !err.contains("b.str"), "{err}");
    assert_eq!(fs::read_to_string(dir.join("src").join("a.str")).unwrap(), "fn main() {\n    let x = 1\n}\n");
    assert_eq!(fs::read_to_string(dir.join("build").join("made.str")).unwrap(), "fn   untidy(){}\n");
    let (code, _, err) = strata_in(&dir, None, &["fmt", "src", "--check"]);
    assert_eq!(code, 0, "{err}");
    // A file that does not parse is reported, and the rest still looked at.
    fs::write(dir.join("src").join("c.str"), "fn broken( {\n").unwrap();
    fs::write(dir.join("src").join("deep").join("b.str"), "fn f()->i64 {\n    return 1\n}\n").unwrap();
    let (code, _, err) = strata_in(&dir, None, &["fmt", "src", "--check"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("c.str:1:12: error:") && err.contains("Needs formatting:") && err.contains("b.str"), "{err}");
    fs::remove_file(dir.join("src").join("c.str")).unwrap();
    let (code, _, err) = strata_in(&dir, None, &["lint", "src"]);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{err}");
}

#[test]
fn test_bug354_a_match_refuses_an_integer_value_written_twice() {
    // BUG 354: a variant or a bool in two arms was refused, the same integer was not, and
    // the second arm could never run.
    let dir = std::env::temp_dir().join(format!("strata_bug354_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let check = |name: &str, body: &str| {
        let path = dir.join(name);
        std::fs::write(&path, format!("fn pick(n: i64) -> i64 {{\n    match n {{\n{body}        _ => {{ return 0 }}\n    }}\n}}\n\nfn main() -> i64 {{\n    return pick(3)\n}}\n")).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_strata")).arg("check").arg(&path).env("STRATA_HOME", repo_root()).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (ok, err) = check("twice.str", "        1 => { return 10 }\n        2 => { return 20 }\n        1 => { return 30 }\n");
    assert!(!ok && err.contains("duplicate match arm for value 1: an arm above matches it"), "{err}");
    let (ok, err) = check("in_range.str", "        0..=9 => { return 10 }\n        4 => { return 20 }\n");
    assert!(!ok && err.contains("duplicate match arm for value 4"), "{err}");
    let (ok, err) = check("range_in_range.str", "        0..=9 => { return 10 }\n        2..=5 => { return 20 }\n");
    assert!(!ok && err.contains("duplicate match arm for values 2 to 5"), "{err}");
    let (ok, err) = check("in_or.str", "        1 | 2 | 1 => { return 10 }\n");
    assert!(!ok && err.contains("duplicate match arm for value 1"), "{err}");
    // Ranges that overlap in part, and a value under a guard, are as they were.
    let (ok, err) = check("fine.str", "        0..=9 => { return 10 }\n        5..=20 => { return 20 }\n        30 if n > 0 => { return 1 }\n        30 => { return 2 }\n");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{err}");
}

#[test]
fn test_bug333_a_module_level_let_or_var_holds_a_function() {
    // BUG 333: `let TABLE: [2]fn(i64) -> i64 = [one, two]`, a record constant with a function
    // field and `var hook: fn(i64) -> i64 = one` were each refused as holding "an address
    // into compile-time memory". The word is now one the linker fills in, as an interface
    // table's are, and compile time calls through it too.
    let (code, stdout) = compile_and_run_snippet(
        "bug333_fn_constants",
        r#"use std.io

type Ops = {
    f: fn(i64) -> i64,
    n: i64,
    g: ?fn(i64) -> i64,
}

fn one(x: i64) -> i64 {
    return x + 1
}

fn two(x: i64) -> i64 {
    return x * 2
}

let TABLE: [2]fn(i64) -> i64 = [one, two]
let OPS = Ops { f: two, n: 3, g: null }
let BOTH = [Ops { f: one, n: 1, g: two }, Ops { f: two, n: 2, g: null }]
let SECOND = TABLE[1]
var hook: fn(i64) -> i64 = one
var maybe: ?fn(i64) -> i64 = null

fn pick(i: i64) -> i64 {
    return TABLE[i](10)
}

// Compile time calls through the table too.
let AT_COMPILE = TABLE[0](5) + OPS.f(OPS.n)

fn main() -> i64 {
    io.println_i64(pick(0))
    io.println_i64(pick(1))
    io.println_i64(OPS.f(OPS.n))
    io.println_i64(SECOND(7))
    io.println_i64(hook(1))
    hook = two
    io.println_i64(hook(21))
    if maybe == null { io.println("none") }
    maybe = one
    if maybe != null { io.println("some") }
    var sum: i64 = 0
    loop i in 0..2 {
        sum += BOTH[i].f(BOTH[i].n)
        let g = BOTH[i].g
        if g != null { sum += 100 }
    }
    io.println_i64(sum)
    io.println_i64(AT_COMPILE)
    return 0
}
"#,
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, "11\n20\n6\n14\n2\n42\nnone\nsome\n106\n12\n");
    // A `threadlocal var` cannot start as one, and a `?fn` is not called unchecked.
    let dir = std::env::temp_dir().join(format!("strata_bug333_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let check = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_strata")).arg("check").arg(&path).env("STRATA_HOME", repo_root()).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (ok, err) = check("tl.str", "fn one(x: i64) -> i64 {\n    return x + 1\n}\n\nthreadlocal var hook: fn(i64) -> i64 = one\n\nfn main() -> i64 {\n    return hook(1)\n}\n");
    assert!(!ok && err.contains("is a `threadlocal var`, which cannot start as a function"), "{err}");
    let (ok, err) = check("opt.str", "fn one(x: i64) -> i64 {\n    return x + 1\n}\n\nvar hook: ?fn(i64) -> i64 = one\n\nfn main() -> i64 {\n    return hook(1)\n}\n");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && err.contains("this may hold no function"), "{err}");
}

#[test]
fn test_bug340_a_program_linked_from_objects_moves_and_takes_gui_and_stack() {
    // BUG 340: `strata link` wrote absolute addresses as final, made no `.reloc` and left
    // DYNAMIC_BASE off, so the same source moved when built directly and not when linked from
    // its object; and the result was always a console program with a 1 MiB stack.
    let dir = write_project("bug340", &[("a.str", r#"use std.io

fn one(x: i64) -> i64 {
    return x + 1
}

fn two(x: i64) -> i64 {
    return x * 2
}

let FIRST: str = "alpha"
let TABLE: [2]fn(i64) -> i64 = [one, two]
var greeting: str = "hello"
threadlocal var mine: i64 = 7

fn main() -> i64 {
    io.println(FIRST)
    io.println(greeting)
    io.println_i64(TABLE[0](1) + TABLE[1](4))
    mine += 10
    io.println_i64(mine)
    let at = (&greeting) as u64
    // Where the image is: it moves from run to run.
    io.println_i64(((at >> 16) & 0xFFFF) as i64)
    return 0
}
"#)]);
    let home = repo_root();
    let (code, _, stderr) = strata_in(&dir, Some(&home), &["build", "a.str", "--obj", "-o", "a.obj"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = strata_in(&dir, Some(&home), &["link", "a.obj", "-o", "a.exe"]);
    assert_eq!(code, 0, "{stderr}");
    let (_, report, _) = strata_in(&dir, Some(&home), &["inspect", "a.exe"]);
    assert!(report.contains("0x8160") && report.contains("DYNAMIC_BASE") && report.contains("Windows Console (3)"), "{report}");
    assert!(report.contains(".reloc") && !report.contains(" 0 base relocation entries"), "{report}");
    // Every address stored in data is right where Windows put the image: a string's, a
    // function's in a table, the thread-local template's.
    let run = Command::new(dir.join("a.exe")).output().expect("run");
    let out = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(out.starts_with("alpha\nhello\n10\n17\n"), "{out}");
    // 0x4001 is the preferred base, 0x1_4000_0000, and `.data` in its first megabyte.
    let moved: i64 = out.lines().nth(4).and_then(|l| l.trim().parse().ok()).unwrap_or(0x4001);
    assert_ne!(moved, 0x4001, "the image was loaded at its preferred base: {out}");
    // `--gui` and `--stack`, and the default stack a direct build of one file gives.
    let stack_of = |exe: &str| {
        let bytes = fs::read(dir.join(exe)).unwrap();
        let pe = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
        u64::from_le_bytes(bytes[pe + 24 + 72..pe + 24 + 80].try_into().unwrap())
    };
    assert_eq!(stack_of("a.exe"), 2 << 20);
    let (code, _, stderr) = strata_in(&dir, Some(&home), &["link", "a.obj", "-o", "g.exe", "--gui", "--stack", "8MiB"]);
    assert_eq!(code, 0, "{stderr}");
    let (_, report, _) = strata_in(&dir, Some(&home), &["inspect", "g.exe"]);
    assert!(report.contains("Windows GUI (2)"), "{report}");
    assert_eq!(stack_of("g.exe"), 8 << 20);
    // A manifest in the folder changes nothing: object files belong to no project, and the
    // command line says what the program is, as it does for `strata build file.str`.
    fs::write(dir.join("strata.toml"), "[package]\nname = \"moved\"\nversion = \"0.1.0\"\nkind = \"gui\"\nentry = \"a.str\"\nstack = \"4MiB\"\n").unwrap();
    let (code, _, stderr) = strata_in(&dir, Some(&home), &["link", "a.obj", "-o", "p.exe"]);
    assert_eq!(code, 0, "{stderr}");
    let (_, report, _) = strata_in(&dir, Some(&home), &["inspect", "p.exe"]);
    let stack = stack_of("p.exe");
    let _ = fs::remove_dir_all(&dir);
    assert!(report.contains("Windows Console (3)"), "{report}");
    assert_eq!(stack, 2 << 20);
}

#[test]
fn test_bug346_the_formatter_breaks_a_list_that_does_not_fit_its_line() {
    // BUG 346: every call, record, array and parameter list went on one line whatever its
    // length, and a comment inside one moved to before the next statement. A list that
    // would end past 100 columns (the width the comments of `std` are wrapped to) now goes
    // one item to a line (an array of short values as many to a line as fit), a comment among
    // the items keeps its place, and what the formatter writes it leaves alone.
    let src = r#"use std.io

type P = {
    x: i64,
    y: i64,
}

extern "kernel32.dll" fn CreateProcessW(app: ?*u16, cmd: *u16, pattrs: ?*u8, tattrs: ?*u8, inherit: i32, flags: u32, env: ?*u8, dir: ?*u16, startup: *u8, info: *u8) -> i32
extern "msvcrt.dll" fn printf(fmt: *u8, a_rather_long_parameter_name: i64, another_rather_long_parameter_name: i64, yet_another_long_one: i64, ...) -> i32

fn add(a: i64, b: i64) -> i64 {
    return a + b
}

fn add_many(first_number_to_add: i64, second_number_to_add: i64, third_number_to_add: i64, fourth_number_to_add: i64, fifth: i64) -> i64 {
    let front = first_number_to_add + second_number_to_add + third_number_to_add
    return front + fourth_number_to_add + fifth
}

let TABLE: [40]i64 = [1000000, 2000000, 3000000, 4000000, 5000000, 6000000, 7000000, 8000000, 9000000, 10000000, 11000000, 12000000, 13000000, 14000000, 15000000, 16000000, 17000000, 18000000, 19000000, 20000000, 21000000, 22000000, 23000000, 24000000, 25000000, 26000000, 27000000, 28000000, 29000000, 30000000, 31000000, 32000000, 33000000, 34000000, 35000000, 36000000, 37000000, 38000000, 39000000, 40000000]

fn main() -> i64 {
    let p = P { x: 1, y: 2 }
    let s = add(
        p.x,
        // the second
        p.y, // after it
    )
    let ps = [P { x: 100000000, y: 200000000 }, P { x: 300000000, y: 400000000 }, P { x: 500000000, y: 600000000 }, P { x: 700000000, y: 800000000 }]
    let total = add_many(add(p.x, p.y), add(ps[0].x, ps[1].y), add(ps[2].x, ps[3].y), add(TABLE[0], TABLE[39]), add(s, s))
    io.println_i64(add_many(P { x: 100000000, y: 200000000 }.x, P { x: 100000000, y: 200000000 }.y, 3, 4, add(add(add(1, 2), 3), 4)))
    io.println_i64(total)
    return 0
}
"#;
    let want = r#"use std.io

type P = {
    x: i64,
    y: i64,
}

extern "kernel32.dll" fn CreateProcessW(
    app: ?*u16,
    cmd: *u16,
    pattrs: ?*u8,
    tattrs: ?*u8,
    inherit: i32,
    flags: u32,
    env: ?*u8,
    dir: ?*u16,
    startup: *u8,
    info: *u8,
) -> i32
extern "msvcrt.dll" fn printf(
    fmt: *u8,
    a_rather_long_parameter_name: i64,
    another_rather_long_parameter_name: i64,
    yet_another_long_one: i64,
    ...
) -> i32

fn add(a: i64, b: i64) -> i64 {
    return a + b
}

fn add_many(
    first_number_to_add: i64,
    second_number_to_add: i64,
    third_number_to_add: i64,
    fourth_number_to_add: i64,
    fifth: i64,
) -> i64 {
    let front = first_number_to_add + second_number_to_add + third_number_to_add
    return front + fourth_number_to_add + fifth
}

let TABLE: [40]i64 = [
    1000000, 2000000, 3000000, 4000000, 5000000, 6000000, 7000000, 8000000, 9000000, 10000000,
    11000000, 12000000, 13000000, 14000000, 15000000, 16000000, 17000000, 18000000, 19000000,
    20000000, 21000000, 22000000, 23000000, 24000000, 25000000, 26000000, 27000000, 28000000,
    29000000, 30000000, 31000000, 32000000, 33000000, 34000000, 35000000, 36000000, 37000000,
    38000000, 39000000, 40000000,
]

fn main() -> i64 {
    let p = P { x: 1, y: 2 }
    let s = add(
        p.x,
        // the second
        p.y, // after it
    )
    let ps = [
        P { x: 100000000, y: 200000000 },
        P { x: 300000000, y: 400000000 },
        P { x: 500000000, y: 600000000 },
        P { x: 700000000, y: 800000000 },
    ]
    let total = add_many(
        add(p.x, p.y),
        add(ps[0].x, ps[1].y),
        add(ps[2].x, ps[3].y),
        add(TABLE[0], TABLE[39]),
        add(s, s),
    )
    io.println_i64(add_many(
        P { x: 100000000, y: 200000000 }.x,
        P { x: 100000000, y: 200000000 }.y,
        3,
        4,
        add(add(add(1, 2), 3), 4),
    ))
    io.println_i64(total)
    return 0
}
"#;
    let once = strata::fmt::format_source(src, "h.str").expect("format");
    assert_eq!(once, want);
    assert_eq!(strata::fmt::format_source(&once, "h.str").expect("format again"), once);
    assert!(once.lines().all(|l| l.chars().count() <= 100), "a line is past 100 columns");
    // It is the same program.
    let (code, stdout) = compile_and_run_snippet("bug346_formatted", &once);
    assert_eq!(code, 0);
    assert_eq!(stdout, "300000017\n1841000009\n");
    // A few short items after something long stay where they are, and a comment after the
    // statement stays the statement's.
    let tail = "fn f(a: i64) -> i64 {\n    return a\n}\n\nfn main() -> i64 {\n    let long = 1000000000 + 2000000000 + 3000000000 + 4000000000 + 5000000000 + 6000000000 + 7000000000 + 8000000000 + 9000000000 + f(1)\n    return long // done\n}\n";
    assert_eq!(strata::fmt::format_source(tail, "t.str").expect("format"), tail);
}

#[test]
fn test_bug352_353_the_language_server_answers_from_the_checked_program() {
    // Driven as an editor drives `strata lsp`, a message at a time. BUG 352: hover,
    // definition and completion went by the open file's syntax alone, so a local had no
    // hover, `v.push` and `io.println_i64` no definition, and `v.` was completed with the
    // fields of an unrelated record. BUG 353: every open document was checked again after
    // every edit, whatever the edit touched.
    use std::io::Write as _;
    let dir = locate_test_dir("bug352_lsp_semantic");
    let uri = |name: &str| format!("file:///{}", dir.join(name).display().to_string().replace('\\', "/"));
    // `lib.str` is not open: it is read where the build would read it.
    fs::write(dir.join("lib.str"), "up type Point = {\n    x: i64,\n    y: i64,\n}\n\nup fn Point.sum(p: *Point) -> i64 {\n    return p.x + p.y\n}\n\nup fn first(n: i64) -> i64 {\n    return n + 1\n}\n").unwrap();
    let main = "use std.io\nuse std.mem\nuse std.vec\nuse lib\n\ntype Unrelated = {\n    red: i64,\n}\n\nfn second(n: i64, scale: f64) -> i64 {\n    return n * 2\n}\n\nfn main() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    v.push(second(3, 1.5))\n    let p = lib.Point { x: 1, y: 2 }\n    let total = p.sum() + lib.first(v.len)\n    io.println_i64(total + p.x)\n    let at = [1.0, 2.0, 3.0]\n    let near = &at\n    if near.y > 5.0 { return 1 }\n    return 0\n}\n";
    let other = "up fn main() -> i64 {\n    return 0\n}\n";
    fs::write(dir.join("main.str"), main).unwrap();
    fs::write(dir.join("other.str"), other).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_strata"))
        .arg("lsp")
        .current_dir(&dir)
        .env("STRATA_HOME", repo_root())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("start strata lsp");
    let stdin = std::cell::RefCell::new(Some(child.stdin.take().unwrap()));
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let mut frames = std::io::BufReader::new(stdout);
        while let Ok(Some(m)) = strata::lsp::read_lsp_message(&mut frames) {
            if tx.send(m).is_err() {
                break;
            }
        }
    });
    let say = |body: &str| {
        let mut held = stdin.borrow_mut();
        let to = held.as_mut().expect("the input is open");
        to.write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).and_then(|()| to.flush()).unwrap();
    };
    let mut all: Vec<String> = Vec::new();
    let wait = |all: &mut Vec<String>, what: &str| -> String {
        loop {
            let m = rx.recv_timeout(std::time::Duration::from_secs(120)).unwrap_or_else(|_| panic!("no message with {what}: {all:?}"));
            all.push(m.clone());
            if m.contains(what) {
                return m;
            }
        }
    };
    let shown = |name: &str| format!("{name}\",\"diagnostics\"");
    say(TOOLS_LSP_INIT);
    say(&tools_lsp_open(&uri("main.str"), main));
    let first = wait(&mut all, &shown("main.str"));
    assert!(first.contains("\"diagnostics\":[]"), "{first}");
    let line_of = |text: &str, needle: &str| text[..text.find(needle).unwrap()].matches('\n').count();
    let col_of = |text: &str, needle: &str| {
        let at = text.find(needle).unwrap();
        at - text[..at].rfind('\n').map_or(0, |i| i + 1)
    };
    let next_id = std::cell::Cell::new(1usize);
    let ask = |all: &mut Vec<String>, method: &str, text: &str, needle: &str, plus: usize| -> String {
        next_id.set(next_id.get() + 1);
        let id = next_id.get();
        say(&tools_lsp_at(id, method, &uri("main.str"), line_of(text, needle), col_of(text, needle) + plus, ""));
        wait(all, &format!("\"id\":{id},"))
    };
    // Hover: a function's whole signature, a local's type, a method and a field by what
    // their receiver is.
    let hover = ask(&mut all, "hover", main, "second(3", 0);
    assert!(hover.contains("fn second(n: i64, scale: f64) -> i64"), "{hover}");
    let hover = ask(&mut all, "hover", main, "v.push", 0);
    assert!(hover.contains("v: Vec[i64]"), "{hover}");
    let hover = ask(&mut all, "hover", main, "var v", 4);
    assert!(hover.contains("v: Vec[i64]"), "{hover}");
    let hover = ask(&mut all, "hover", main, "v.push", 2);
    assert!(hover.contains("up fn Vec.push[T](v: *Vec[T], item: T)"), "{hover}");
    let hover = ask(&mut all, "hover", main, "p.x)", 2);
    assert!(hover.contains("x: i64"), "{hover}");
    // Definition: in a library's file, in a file that is not open, and of a local.
    let def = ask(&mut all, "definition", main, "io.println_i64", 3);
    assert!(def.contains("/std/io.str\"") && def.contains("\"range\""), "{def}");
    let def = ask(&mut all, "definition", main, "v.push", 2);
    assert!(def.contains("/std/vec.str\""), "{def}");
    let def = ask(&mut all, "definition", main, "p.sum", 2);
    assert!(def.contains("/lib.str\"") && def.contains("\"start\":{\"line\":5,\"character\":12}"), "{def}");
    let def = ask(&mut all, "definition", main, "total + p.x", 0);
    assert!(def.contains("/main.str\"") && def.contains(&format!("\"start\":{{\"line\":{},\"character\":8}}", line_of(main, "let total"))), "{def}");
    // Completion in a line being typed, which does not check: from the last check that did.
    let typing = main.replace("    return 0\n}\n", "    v.\n    p.\n    lib.\n    at.\n    near.\n    return 0\n}\n");
    say(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{}","version":2}},"contentChanges":[{{"text":"{}"}}]}}}}"#,
        uri("main.str"),
        strata::ide::escape_json(&typing)
    ));
    let items = ask(&mut all, "completion", &typing, "    v.\n", 6);
    assert!(items.contains("\"label\":\"push\"") && items.contains("\"label\":\"len\"") && items.contains("\"detail\":\"i64\""), "{items}");
    assert!(!items.contains("\"label\":\"red\"") && !items.contains("\"label\":\"second\""), "{items}");
    let items = ask(&mut all, "completion", &typing, "    p.\n", 6);
    assert!(items.contains("\"label\":\"x\"") && items.contains("\"label\":\"sum\"") && !items.contains("\"label\":\"red\""), "{items}");
    let items = ask(&mut all, "completion", &typing, "    lib.\n", 8);
    assert!(items.contains("\"label\":\"first\"") && items.contains("\"label\":\"Point\"") && !items.contains("\"label\":\"second\""), "{items}");
    // The letters of an array of three numbers, and no fourth.
    let items = ask(&mut all, "completion", &typing, "    at.\n", 7);
    assert!(["len", "x", "z", "r", "b"].iter().all(|l| items.contains(&format!("\"label\":\"{l}\""))) && !items.contains("\"label\":\"w\""), "{items}");
    // The same through a pointer to it.
    let items = ask(&mut all, "completion", &typing, "    near.\n", 9);
    assert!(["len", "x", "z", "r", "b"].iter().all(|l| items.contains(&format!("\"label\":\"{l}\""))) && !items.contains("\"label\":\"w\""), "{items}");
    // BUG 353: a second document that imports nothing of the first is checked once, when it
    // is opened, and not again when the first is edited.
    say(&tools_lsp_open(&uri("other.str"), other));
    wait(&mut all, &shown("other.str"));
    let before = all.len();
    say(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{}","version":3}},"contentChanges":[{{"text":"{}"}}]}}}}"#,
        uri("main.str"),
        strata::ide::escape_json(&format!("{main}// edited\n"))
    ));
    wait(&mut all, &shown("main.str"));
    // Time for the checker to go on to the other document, were it going to.
    std::thread::sleep(std::time::Duration::from_millis(1000));
    say(TOOLS_LSP_SHUTDOWN);
    say(TOOLS_LSP_EXIT);
    stdin.borrow_mut().take();
    while let Ok(m) = rx.recv_timeout(std::time::Duration::from_secs(60)) {
        all.push(m);
    }
    let _ = child.wait();
    let _ = reader.join();
    let again = all[before..].iter().filter(|m| m.contains(&shown("other.str"))).count();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(again, 0, "a document nothing of whose program changed was checked again: {:?}", &all[before..]);
}

#[test]
fn test_bug370_a_module_level_let_or_var_holds_strings_in_arrays_and_records() {
    // BUG 370: `let NAMES: [3]str = ["alpha", "beta", "gamma"]` and a record constant with a
    // `str` field were refused as holding "an address into compile-time memory". Each such
    // string is now kept by its text, and its pointer is a word the linker fills in.
    let src = r#"use std.io
use std.str

type Entry = {
    name: str,
    id: i64,
    note: ?str,
}

fn upper_first(s: str) -> str {
    return s[0..1]
}

let NAMES: [3]str = ["alpha", "beta", "gamma"]
let HELP = Entry { name: "help", id: 1, note: null }
let TABLE = [Entry { name: "one", id: 1, note: "first" }, Entry { name: "two", id: 2, note: null }]
let SECOND = NAMES[1]
let INITIAL = upper_first(NAMES[2])
let COUNT = NAMES[0].len + TABLE[1].name.len
var current: [2]str = ["x", "yz"]
threadlocal var mine: Entry = Entry { name: "thread", id: 9, note: null }

fn main() -> i64 {
    loop i in 0..3 {
        io.println(NAMES[i])
    }
    io.println(HELP.name)
    loop i in 0..2 {
        io.println(TABLE[i].name)
        let note = TABLE[i].note
        if note != null { io.println(note) }
    }
    io.println(SECOND)
    io.println(INITIAL)
    io.println_i64(COUNT)
    current[0] = "changed"
    io.println(current[0])
    io.println(current[1])
    io.println(mine.name)
    if str.eq(NAMES[0], "alpha") { io.println("same") }
    return 0
}
"#;
    let want = "alpha\nbeta\ngamma\nhelp\none\nfirst\ntwo\nbeta\ng\n8\nchanged\nyz\nthread\nsame\n";
    let (code, stdout) = compile_and_run_snippet("bug370_string_constants", src);
    assert_eq!(code, 0);
    assert_eq!(stdout, want);
    // The same through an object file and `strata link`, where the pointers are relocations.
    let dir = write_project("bug370", &[("a.str", src)]);
    let home = repo_root();
    let (code, _, stderr) = strata_in(&dir, Some(&home), &["build", "a.str", "--obj", "-o", "a.obj"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = strata_in(&dir, Some(&home), &["link", "a.obj", "-o", "a.exe"]);
    assert_eq!(code, 0, "{stderr}");
    let run = Command::new(dir.join("a.exe")).output().expect("run");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"), want);
}

#[test]
fn test_bug353_a_check_an_edit_overtakes_is_made_again() {
    // The language server passes over a document none of whose program's files changed since
    // its last check. A check that a newer edit overtook shows nothing; it was remembered as
    // made all the same, so a document opened while another was being checked left the first
    // with no diagnostics at all. Driven as an editor drives it: the second document opens
    // while the first is being checked (the check starts 150 ms after the edits pause).
    use std::io::Write as _;
    let dir = locate_test_dir("bug353_lsp_overtaken");
    let uri = |name: &str| format!("file:///{}", dir.join(name).display().to_string().replace('\\', "/"));
    let first = "use std.io\nuse std.mem\nuse std.vec\n\nfn main() -> i64 {\n    var v = vec.Vec.new[i64](&mem.heap)\n    defer v.free()\n    v.push(1)\n    io.println_i64(v.len)\n    let s: i64 = \"text\"\n    return s\n}\n";
    let second = "up fn main() -> i64 {\n    return 0\n}\n";
    fs::write(dir.join("first.str"), first).unwrap();
    fs::write(dir.join("second.str"), second).unwrap();
    for wait_ms in [170u64, 200, 240] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_strata"))
            .arg("lsp")
            .current_dir(&dir)
            .env("STRATA_HOME", repo_root())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("start strata lsp");
        let mut stdin = child.stdin.take().unwrap();
        let mut say = |body: &str| stdin.write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).and_then(|()| stdin.flush()).unwrap();
        say(TOOLS_LSP_INIT);
        say(&tools_lsp_open(&uri("first.str"), first));
        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        say(&tools_lsp_open(&uri("second.str"), second));
        // Closing the input ends the session once the last check is shown.
        drop(say);
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        let mut frames = std::io::Cursor::new(output.stdout);
        let mut shown = Vec::new();
        while let Some(m) = strata::lsp::read_lsp_message(&mut frames).unwrap() {
            if m.contains("publishDiagnostics") {
                shown.push(m);
            }
        }
        let of_first: Vec<&String> = shown.iter().filter(|m| m.contains("first.str\",\"diagnostics\"")).collect();
        assert!(of_first.last().is_some_and(|m| m.contains("type mismatch in binding 's'")), "after {wait_ms} ms: the first document's error was never shown: {shown:?}");
        assert!(shown.iter().any(|m| m.contains("second.str\",\"diagnostics\":[]")), "after {wait_ms} ms: {shown:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

// --- what the compiler writes (M364) ------------------------------------------------------
//
// The files of `tests/codegen/` say in comments which instructions a line or a function must
// and must not become, as Go's `test/codegen` does; `whole_numbers.str` says how to write one.

/// Whether `text` is what `pattern` describes: `*` stands for anything, `\*` for itself, and a
/// pattern that does not end in `*` stops at the end of a word.
fn codegen_matches(pattern: &str, text: &str) -> bool {
    fn at(p: &[u8], t: &[u8]) -> bool {
        match p {
            [] => t.first().is_none_or(|c| !c.is_ascii_alphanumeric()),
            [b'*'] => true,
            [b'*', rest @ ..] => (0..=t.len()).any(|i| at(rest, &t[i..])),
            [b'\\', c, rest @ ..] | [c, rest @ ..] => t.first() == Some(c) && at(rest, &t[1..]),
        }
    }
    at(pattern.as_bytes(), text.as_bytes())
}

/// One function's instructions, each with the line of this file it is for: its own, or the line
/// that called for the code when that was written in line. Line 0 before the first statement.
type CodegenListing = std::collections::HashMap<String, Vec<(usize, String)>>;

fn codegen_listing(file: &str, disasm: &str) -> CodegenListing {
    let mut functions = CodegenListing::new();
    let mut name = String::new();
    let mut line = 0;
    let line_in = |at: &str| at.strip_prefix(file)?.strip_prefix(':')?.split(':').next()?.trim().parse::<usize>().ok();
    for text in disasm.lines() {
        if let Some((_, symbol)) = text.strip_suffix(">:").and_then(|t| t.split_once(" <")) {
            // `m7_add` is `add` of the seventh module.
            name = symbol.split_once('_').filter(|(m, _)| m.starts_with('m')).map_or(symbol, |(_, n)| n).to_string();
            line = 0;
        } else if let Some(mark) = text.strip_prefix("  ; ") {
            let (own, caller) = mark.split_once(", in line at ").unwrap_or((mark, ""));
            line = line_in(caller).or_else(|| line_in(own)).unwrap_or(0);
        } else if let Some((_, bytes)) = text.split_once(": ") {
            // The bytes in upper case, then the instruction, then what it refers to.
            let words = bytes.split(';').next().unwrap_or("").split_whitespace();
            let instr: Vec<&str> = words.skip_while(|w| w.len() == 2 && w.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))).collect();
            functions.entry(name.clone()).or_default().push((line, instr.join(" ")));
        }
    }
    functions
}

/// What `source`'s `// asm:` comments ask for that its code is not: one message each.
fn codegen_complaints(file: &str, source: &str) -> Vec<String> {
    use strata::driver::{BuildRequest, Output, Product, build};
    let built = |lines: bool| {
        let request = BuildRequest { lines, source: Some(source.to_string()), ..BuildRequest::new(Path::new(file), Product::Program) };
        let result = build(&request).unwrap_or_else(|e| panic!("{file} does not build: {e}"));
        let Output::Linked { obj, link } = result.output else { panic!("{file}: no program") };
        (link.exe_bytes, strata::codegen::disassemble_object(&obj, link.text_rva))
    };
    let (marked, listing) = built(true);
    let mut complaints = Vec::new();
    // What is read is what a program gets: keeping the lines changes no byte of it.
    if marked != built(false).0 {
        complaints.push(format!("{file}: the program built with its lines kept is not the one built without"));
    }
    let functions = codegen_listing(file, &listing);
    let lines: Vec<&str> = source.lines().collect();
    let mut function = None;
    let mut asked = 0;
    for (i, text) in lines.iter().enumerate() {
        let named = |l: &str| l.trim_start_matches("up ").strip_prefix("fn ").and_then(|r| r.split(['(', '[']).next()).map(str::to_string);
        if let Some(name) = named(text) {
            function = Some(name);
        }
        let Some(patterns) = text.trim_start().strip_prefix("// asm:") else { continue };
        let below = (i + 1..lines.len()).find(|&k| !lines[k].trim_start().starts_with("//")).expect("a comment is about the line below it");
        let (what, name, at) = match named(lines[below]) {
            Some(name) => (format!("{file}: `{name}`"), Some(name), None),
            None => (format!("{file}:{}: `{}`", below + 1, lines[below].trim()), function.clone(), Some(below + 1)),
        };
        let Some(code) = name.as_ref().and_then(|n| functions.get(n)) else {
            complaints.push(format!("{what}: no such function in the program: call it through a `var`"));
            continue;
        };
        let code: Vec<&String> = code.iter().filter(|(line, _)| at.is_none_or(|a| a == *line)).map(|(_, t)| t).collect();
        for pattern in patterns.split(',').map(str::trim) {
            asked += 1;
            let (pattern, wanted) = match pattern.strip_prefix('!') {
                Some(p) => (p, Some(0)),
                None => match pattern.rsplit_once('=').and_then(|(p, n)| Some((p, n.parse().ok()?))) {
                    Some((p, n)) => (p, Some(n)),
                    None => (pattern, None),
                },
            };
            let found = code.iter().filter(|t| codegen_matches(pattern, t)).count();
            if wanted.map_or(found == 0, |n| found != n) {
                let want = wanted.map_or("at least one".to_string(), |n| n.to_string());
                let shown: Vec<&str> = code.iter().map(|t| t.as_str()).collect();
                complaints.push(format!("{what}: {want} `{pattern}` wanted, {found} written, in:\n    {}", shown.join("\n    ")));
            }
        }
    }
    if asked == 0 {
        complaints.push(format!("{file} asks for nothing"));
    }
    complaints
}

#[test]
fn test_codegen_files_write_what_their_comments_say() {
    let mut files: Vec<PathBuf> = fs::read_dir(repo_root().join("tests/codegen")).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    assert!(files.len() >= 2, "{files:?}");
    let complaints: Vec<String> = files
        .iter()
        .flat_map(|f| codegen_complaints(f.file_name().unwrap().to_str().unwrap(), &fs::read_to_string(f).unwrap()))
        .collect();
    assert!(complaints.is_empty(), "\n{}", complaints.join("\n"));
}

#[test]
fn test_codegen_comments_that_are_not_so_are_told() {
    let source = "use std.io\n\n// asm: !ret, imul=2\nfn f(a: i64) -> i64 {\n    // asm: add, !imul*, xor*\n    return a * 3\n}\n\n// asm: ret\nfn gone(a: i64) -> i64 { return a }\n\nvar g: fn(i64) -> i64 = f\n\nup fn main() -> i64 {\n    io.println_i64(g(2) + gone(1))\n    return 0\n}\n";
    let told = codegen_complaints("told.str", source);
    let has = |what: &str| assert!(told.iter().any(|t| t.contains(what)), "`{what}` is not in:\n{}", told.join("\n"));
    has("told.str: `f`: 0 `ret` wanted, 1 written");
    has("told.str: `f`: 2 `imul` wanted, 1 written");
    has("told.str:6: `return a * 3`: at least one `add` wanted, 0 written");
    has("told.str:6: `return a * 3`: 0 `imul*` wanted, 1 written");
    has("told.str:6: `return a * 3`: at least one `xor*` wanted, 0 written");
    has("told.str: `gone`: no such function in the program");
    assert_eq!(told.len(), 6, "{}", told.join("\n"));

    assert!(codegen_matches("add", "add rax, rcx") && !codegen_matches("add", "addsd xmm0, xmm1"));
    assert!(codegen_matches("mov*[* + r*\\*8]", "mov rax, [rcx + rdx*8]") && !codegen_matches("mov*[* + r*\\*8]", "mov rax, [rcx + 8]"));
    assert!(codegen_matches("ret", "ret") && codegen_matches("set*", "setl al") && !codegen_matches("cmp rcx", "cmp rcx2, 1"));
}
