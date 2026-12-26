//! `mutate` (REFERENCE.md §12; M322): the mutants no test notices, reported by file, line and change.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RAILS: &str = env!("CARGO_BIN_EXE_strata-rails");

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn rails(name: &str, source: &str, args: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("strata_rails_mutate_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("m.str"), source).unwrap();
    let out = Command::new(RAILS)
        .args(args)
        .current_dir(&dir)
        .env("STRATA_HOME", home())
        .env("STRATA_RAILS_COMPILER_BUILD", strata::BUILD)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

const WEAK: &str = "fn max(a: i64, b: i64) -> i64 {\n    if a > b { return a }\n    return b\n}\n\n\
    fn clamp(x: i64, lo: i64, hi: i64) -> i64 {\n    if x < lo { return lo }\n    if x > hi { return hi }\n    return x\n}\n\n\
    fn add(a: i64, b: i64) -> i64 {\n    return a + b\n}\n\n\
    fn unused(a: i64) -> i64 {\n    return a * 2\n}\n\n\
    test \"max picks the larger\" {\n    assert(max(3, 5) == 5)\n    assert(max(9, 2) == 9)\n}\n\n\
    test \"clamp inside the range\" {\n    assert(clamp(5, 0, 10) == 5)\n    assert(clamp(-3, 0, 10) == 0)\n}\n\n\
    test \"add adds\" {\n    assert(add(2, 3) == 5)\n    assert(add(-1, 1) == 0)\n}\n";

#[test]
fn the_mutants_no_test_notices_are_named_by_line_and_change() {
    let (code, _, err) = rails("weak", WEAK, &["--mutate", "m.str"]);
    assert_eq!(code, 0, "{err}");
    // Equal values are never tested, nor the ends of the range.
    assert!(err.contains("rails mutate: not noticed: m.str:2, in max: `>` became `>=`; the test reaching it passed: max picks the larger"), "{err}");
    assert!(err.contains("rails mutate: not noticed: m.str:7, in clamp: `<` became `<=`; the test reaching it passed: clamp inside the range"), "{err}");
    assert!(err.contains("rails mutate: not noticed: m.str:8, in clamp: `>` became `>=`"), "{err}");
    // `+` becoming `-` is noticed; the overflow check `--debug` puts after it is the compiler's,
    // and is not changed.
    assert!(!err.contains("m.str:13"), "{err}");
    // Code no test calls cannot be noticed: it is said so.
    assert!(err.contains("rails mutate: reached by no test: m.str:17, in unused: `*` became `+`"), "{err}");
    assert!(err.contains("rails mutate: reached by no test: m.str:17, in unused: `2` became `3`"), "{err}");
    assert!(err.contains("rails mutate: 9 mutants: 4 noticed by the tests, 3 not noticed, 2 reached by no test"), "{err}");
    let (code, out, _) = rails("weakjson", WEAK, &["--mutate", "--json", "m.str"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("{\"file\":\"m.str\",\"checks\":[\"mutate\"],\"mutants\":9,\"noticed\":4,\"survived\":[{\"file\":\"m.str\",\"line\":2,\"function\":\"max\",\"change\":\"`>` became `>=`\",\"tests\":[\"max picks the larger\"]}"), "{out}");
}

#[test]
fn a_test_failing_as_written_is_left_out_and_an_endless_mutant_is_noticed() {
    // `i < n` becoming `i <= n` only reads one more; `i += 1` becoming `i -= 1` never ends, which the
    // time limit notices.
    let src = "fn count(n: i64) -> i64 {\n    var i: i64 = 0\n    var c: i64 = 0\n    loop i < n {\n        c += 1\n        i += 1\n    }\n    return c\n}\n\n\
               test \"counts\" {\n    assert(count(4) == 4)\n}\n\n\
               test \"wrong on purpose\" {\n    assert(count(2) == 3)\n}\n";
    let (code, _, err) = rails("loops", src, &["--mutate", "m.str"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails mutate: left out, failing as the file is written: wrong on purpose"), "{err}");
    assert!(!err.contains("not noticed: m.str:6"), "{err}");
    assert!(err.contains(" noticed by the tests, 0 not noticed, 0 reached by no test"), "{err}");
}

#[test]
fn a_number_no_test_pins_survives_and_one_a_test_pins_is_noticed() {
    let src = "fn limit() -> i64 {\n    return 100\n}\n\nfn width() -> i64 {\n    return 64\n}\n\n\
               test \"the limit is large\" {\n    assert(limit() > 50)\n}\n\n\
               test \"the width is 64\" {\n    assert(width() == 64)\n}\n";
    let (code, _, err) = rails("numbers", src, &["--mutate", "m.str"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("rails mutate: not noticed: m.str:2, in limit: `100` became `101`; the test reaching it passed: the limit is large"), "{err}");
    assert!(!err.contains("m.str:6"), "{err}");
    assert!(err.contains("rails mutate: 2 mutants: 1 noticed by the tests, 1 not noticed, 0 reached by no test"), "{err}");
}

#[test]
fn a_generic_functions_instances_share_each_mutant_and_its_name() {
    // `bigger` is built for i64 and for u8: each change is one mutant, named once, by the function
    // as written, and reached through either instance.
    let src = "fn bigger[T](a: T, b: T) -> bool {\n    return a > b\n}\n\n\
               test \"wide\" {\n    assert(bigger[i64](5, 2))\n}\n\n\
               test \"narrow\" {\n    assert(!bigger[u8](1, 3))\n}\n";
    let (code, _, err) = rails("generic", src, &["--mutate", "m.str"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(err.matches("m.str:2").count(), 1, "{err}");
    assert!(err.contains("rails mutate: not noticed: m.str:2, in bigger: `>` became `>=`; the tests reaching it passed: wide, narrow"), "{err}");
}

#[test]
fn the_compilers_own_arithmetic_for_an_index_or_a_slice_is_not_changed() {
    // BUG 260: `t[i + 1]` and `t[i..i + 2]` on `u16` are `base + (i + 1) * 2` and a slice's
    // `start * 2`, `base + that` and `end - start`: only the `+` and the `1` and `2` written are
    // changed, and the tests notice each, so nothing is reported.
    let src = "fn next(t: []u16, i: i64) -> u16 {\n    return t[i + 1]\n}\n\nfn pair(t: []u16, i: i64) -> []u16 {\n    return t[i..i + 2]\n}\n\n\
        test \"next and pair\" {\n    var t: [4]u16 = [10, 20, 30, 40]\n    let s = t[0..4]\n    assert(next(s, 0) == 20 && next(s, 2) == 40)\n    let p = pair(s, 1)\n    assert(p.len == 2 && p[0] == 20 && p[1] == 30)\n}\n";
    let (code, _, err) = rails("arith", src, &["--mutate", "m.str"]);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("not noticed:") && !err.contains("reached by no test:"), "{err}");
    assert!(err.contains(" 0 not noticed, 0 reached by no test"), "{err}");
}

#[test]
fn a_condition_of_several_tests_is_said_as_written_and_at_its_own_line() {
    // BUG 428: a branch of `||` or `&&` turned round is the other of the two; and what comes after
    // the first test, in blocks that state no line, was given the line of the statement before.
    let src = "fn odd(rows: []i64) -> i64 {\n    var line: i64 = 0\n    loop n in rows {\n        line += 1\n\n        if n == 0 || n > 4 {\n            return line\n        }\n    }\n    return 0\n}\n\n\
        fn both(a: bool, b: bool) -> i64 {\n    var n: i64 = 3\n\n    if a && b { n = 5 }\n    return n\n}\n\n\
        test \"rows of two and three\" {\n    let rows: [2]i64 = [2, 3]\n    assert(odd(rows[..]) == 0)\n}\n\n\
        test \"both or neither\" {\n    assert(both(true, true) == 5 && both(false, false) == 3)\n}\n";
    let (code, _, err) = rails("several", src, &["--mutate", "m.str"]);
    assert_eq!(code, 0, "{err}");
    for said in ["m.str:6, in odd: `||` became `&&`", "m.str:6, in odd: `4` became `5`", "m.str:6, in odd: `>` became `>=`", "m.str:16, in both: `&&` became `||`"] {
        assert!(err.contains(&format!("rails mutate: not noticed: {said}; the test")), "{said}: {err}");
    }
    // The whole of either condition turned round is noticed.
    assert!(!err.contains("m.str:6, in odd: the condition") && !err.contains("m.str:16, in both: the condition"), "{err}");
}

#[test]
fn a_change_is_noticed_by_a_test_and_not_by_the_check_of_what_was_there() {
    // BUG 541: `n * 5` changed to `n + 5` is no overflow, but the check `--debug` makes of `n * 5` took it
    // for one and stopped the test, which looks at nothing. BUG 542: the numbers were left as they were.
    let src = "fn add(n: i64) -> i64 {\n    return n + 3\n}\n\nfn less(n: u64) -> u64 {\n    return n + 4\n}\n\nfn times(n: i64) -> i64 {\n    return n * 5\n}\n\n\
               fn thin(n: i32) -> i32 {\n    return n * 6\n}\n\ntest \"looks at nothing\" {\n    let _ = add(1)\n    let _ = less(9)\n    let _ = times(2)\n    let _ = thin(2)\n}\n";
    let (code, _, err) = rails("own_check", src, &["--mutate", "m.str"]);
    assert_eq!(code, 0, "{err}");
    for (line, change) in [(2, "`+` became `-`"), (2, "`3` became `4`"), (6, "`+` became `-`"), (6, "`4` became `5`"), (10, "`*` became `+`"), (10, "`5` became `6`"), (14, "`*` became `+`"), (14, "`6` became `7`")] {
        assert!(err.lines().any(|l| l.contains(&format!("not noticed: m.str:{line}, ")) && l.contains(change)), "{line} {change}: {err}");
    }
    assert!(err.contains("rails mutate: 8 mutants: 0 noticed by the tests, 8 not noticed, 0 reached by no test"), "{err}");
    // An overflow of its own still stops it.
    let src = "fn twice(n: i64) -> i64 {\n    return n * 2\n}\n\ntest \"near the end\" {\n    let _ = twice(4611686018427387903)\n}\n";
    let (_, _, err) = rails("own_overflow", src, &["--mutate", "m.str"]);
    assert!(!err.contains("`2` became `3`") && err.contains("2 mutants: 1 noticed by the tests, 1 not noticed"), "{err}");
}

#[test]
fn a_test_that_ends_no_line_is_told_what_it_reached() {
    // BUG 539: the marks came after what the test had written, on the same line, and were not found.
    let src = "use std.io\n\nfn half(n: i64) -> i64 {\n    return n + 1\n}\n\ntest \"one\" {\n    io.print(\"no end\")\n    assert(half(4) == 5)\n}\n\ntest \"two\" {\n    io.print(\"nor here\")\n    assert(half(6) == 7)\n}\n";
    let (_, _, err) = rails("no_line", src, &["--mutate", "m.str"]);
    assert!(err.contains("2 mutants: 2 noticed by the tests, 0 not noticed, 0 reached by no test"), "{err}");
    let (_, _, err) = rails("no_line_audit", src, &["--audit", "m.str"]);
    assert!(err.contains("coverage: m.str: every line of code reached"), "{err}");
}

/// BUG 726: a generic function no test uses is not compiled, so nothing in it was changed, and nothing said so.
#[test]
fn a_generic_function_no_test_uses_is_named() {
    let source = "fn most[T](a: T, b: T) -> T {\n    if a > b { return a }\n    return b\n}\n\nfn less(n: i64) -> i64 {\n    return n - 1\n}\n\ntest \"less\" {\n    assert(less(3) == 2)\n}\n";
    let (_, _, err) = rails("unused", source, &["--mutate", "m.str"]);
    assert!(err.contains("rails mutate: used by no test, and not changed: most (line 1)\n") && err.contains("2 mutants: 2 noticed"), "{err}");
    let (_, out, _) = rails("unused_json", source, &["--mutate", "--json", "m.str"]);
    assert!(out.contains("\"unused\":[\"most (line 1)\"]"), "{out}");
}

/// BUG 724: what a test reached was told only once it had run to its end, so `--audit` called the lines
/// of one that expects a panic, crashes or skips itself reached by no test; and `--mutate` left out
/// every test that expects the program to stop.
#[test]
fn a_test_that_stops_the_program_reaches_what_it_ran() {
    let source = "use std.testing\n\nfn twice(n: i64) -> i64 {\n    let m = n * 2\n    assert(m < 8)\n    return m\n}\n\nfn down(n: i64) -> i64 {\n    if n == 0 {\n        return 0\n    }\n    return down(n - 1) + n\n}\n\nfn five(n: i64) -> i64 {\n    return n + 5\n}\n\nfn nothing() -> i64 {\n    return 0\n}\n\nfn main() {}\n\ntest \"stops\" expects panic(\"m < 8\") {\n    let _ = twice(4)\n}\n\ntest \"too deep\" expects panic(\"ran out of stack\") {\n    let _ = down(100000000)\n}\n\ntest \"skips\" {\n    let _ = five(1)\n    testing.skip(\"no\")\n}\n\ntest \"fine\" {\n    assert(twice(3) == 6)\n}\n";
    let (_, _, err) = rails("stops_audit", source, &["--audit", "m.str"]);
    assert!(err.contains("coverage: m.str: 6 of 8 lines of code reached (75%); not reached: lines 11, 21"), "{err}");
    let (_, _, err) = rails("stops", source, &["--mutate", "m.str"]);
    // `twice(3)` is 5 with a `+`, and `twice(4)` 6, which stops nothing.
    assert!(!err.contains("m.str:4"), "{err}");
    assert!(err.contains("rails mutate: not noticed: m.str:13, in down: `1` became `2`; the test reaching it passed: too deep"), "{err}");
    assert!(err.contains("rails mutate: reached by no test: m.str:21, in nothing: `0` became `1`"), "{err}");
}
