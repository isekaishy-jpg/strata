"""Check the 1.10.2 baseline or a candidate compiler. Run from the repo root.

    python docs/failure-checks.py
    python docs/failure-checks.py --candidate --compiler target/debug/strata.exe

The candidate column describes the language rules in failure-design.md, all of them.
Changes to the library are separate and are not checked here.
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

PREFIX = """type E = | Busy | Failed
type Other = | Bad(E)
fn read() -> i64 ! E { return err(E.Busy) }
fn seek() -> ?i64 { return null }
fn maybe() -> ?i64 ! E { return ok(null) }
fn write() -> void ! E { return err(E.Failed) }
fn address() -> *i64 ! E { return err(E.Failed) }
fn both() -> (i64, void ! E) { return (1, write()) }
type Held = { result: void ! E }
fn held() -> Held { return Held { result: write() } }
type Items = { at: i64 }
fn Items.next(self: *Items) -> ?i64 ! E { return ok(null) }
type Plain = { at: i64 }
fn Plain.next(self: *Plain) -> ?i64 { return null }
"""

# Today, proposed, purpose, source. An error is meaningful only at the example.
CASES = [
    ("error", "ok", "return from arm",
     "fn f() -> i64 ! E { let v = match read() { ok(n) => n, err(e) => return err(e) }\nreturn ok(v) }"),
    ("error", "ok", "return from block",
     "fn f() -> i64 ! E { let v = match read() { ok(n) => n, err(e) => { return err(e) } }\nreturn ok(v) }"),
    ("error", "ok", "first arm exits",
     "fn f() -> i64 ! E { let v = match read() { err(e) => return err(e), ok(n) => n }\nreturn ok(v) }"),
    ("error", "ok", "break from arm",
     "fn f() { loop { let _ = match read() { err(_) => break, ok(n) => n } } }"),
    ("error", "ok", "continue from arm",
     "fn f() { loop { let _ = match read() { err(_) => continue, ok(n) => n }\nbreak } }"),
    ("error", "ok", "panic in arm",
     'fn f() -> i64 { return match read() { ok(n) => n, err(_) => panic("broken invariant") } }'),
    ("error", "ok", "exiting if branch",
     "fn f(x: bool) -> i64 { let n = if x { return 42 } else { 1 }\nreturn n }"),
    ("error", "ok", "catch block ends in if",
     "fn f() -> i64 { return read() catch |e| { if e == E.Busy { 64 } else { 32 } } }"),
    ("error", "ok", "catch block ends in match",
     "fn f() -> i64 { return read() catch |e| { match e { Busy => 64, Failed => 32 } } }"),
    ("ok", "ok", "bare if fallback",
     "fn f() -> i64 { return read() catch |e| if e == E.Busy { 64 } else { 32 } }"),
    ("ok", "ok", "bare match fallback",
     "fn f() -> i64 { return read() catch |e| match e { Busy => 64, Failed => 32 } }"),
    ("error", "ok", "scalar to optional",
     "fn f() -> ?i64 { return read() catch null }"),
    ("ok", "ok", "pointer to optional",
     "fn f() -> ?*i64 { return address() catch null }"),
    ("ok", "ok", "success already optional",
     "fn f() -> ?i64 { return maybe() catch null }"),
    ("error", "error", "no optional context",
     "fn f() -> i64 { return read() catch null }"),
    ("ok", "error", "empty void handler",
     "fn f() { write() catch {} }"),
    ("error", "error", "unhandled result",
     "fn f() { write() }"),
    ("warning", "error", "unread result",
     "fn f() { let ignored = write() }"),
    ("ok", "error", "underscore name",
     "fn f() { let _ignored = write() }"),
    ("ok", "ok", "deliberate discard",
     "fn f() { _ = write() }"),
    ("ok", "error", "overwritten result",
     "fn f() -> void ! E { var r = write()\nr = write()\nreturn r }"),
    ("error", "error", "different error types",
     "fn f() -> i64 ! Other { return ok(try read()) }"),
    ("error", "error", "optional try deferred",
     "fn f() -> ?i64 { return try seek() }"),
    ("error", "error", "absence needs policy",
     "fn f() -> ?i64 ! E { return ok(try seek()) }"),
    ("error", "error", "nonexhaustive match",
     "fn f() -> i64 { return match read() { ok(n) => n } }"),
    ("ok", "ok", "nested lifting",
     "fn f() -> ??i64 { return 1 }"),
    ("error", "error", "unhandled in void catch",
     "fn f() { write() catch { write() } }"),
    ("error", "error", "no escape from defer",
     "fn f() -> void ! E { defer try write()\nreturn ok() }"),
    ("ok", "ok", "statement match",
     "fn f() -> i64 ! E { match read() { ok(n) => return ok(n), err(e) => return err(e) } }"),
    ("error", "error", "break outside loop",
     "fn f() -> i64 { return match read() { err(_) => break, ok(n) => n } }"),
    ("error", "error", "all arms leave a binding",
     "fn f() -> i64 { let _ = match read() { err(_) => return 0, ok(n) => return n } }"),
    ("error", "error", "value types disagree",
     "fn f() -> i64 { return match read() { ok(n) => n, err(Busy) => true, err(Failed) => 0 } }"),
    # A branch that leaves may stand after `catch` without braces, as after `=>`.
    ("error", "ok", "catch leaves without braces",
     "fn f() -> i64 ! Other { let n = read() catch |e| return err(Other.Bad(e))\nreturn ok(n) }"),
    ("error", "ok", "catch panic without braces",
     'fn f() -> i64 { return read() catch panic("no") }'),
    # Three outcomes in one match.
    ("error", "ok", "three outcomes",
     "fn f() -> i64 { return match maybe() { ok(null) => 64, ok(n) => n, err(_) => 0 } }"),
    ("ok", "ok", "whole optional kept",
     "fn f() -> ?i64 { return match maybe() { ok(n) => n, err(_) => null } }"),
    ("error", "error", "null after a name",
     "fn f() -> i64 { return match maybe() { ok(_) => 1, ok(null) => 64, err(_) => 0 } }"),
    ("error", "error", "null under a guard is not taken",
     "fn f(b: bool) -> i64 { return match maybe() { ok(null) if b => 64, ok(n) => n, err(_) => 0 } }"),
    # A loop over what may fail.
    ("error", "ok", "loop try",
     "fn f() -> i64 ! E { var it = Items { at: 0 }\nvar s = 0\nloop try x in it { s += x }\nreturn ok(s) }"),
    ("error", "ok", "loop try with a count",
     "fn f() -> i64 ! E { var it = Items { at: 0 }\nvar s = 0\nloop try i, x in it { s += i * x }\nreturn ok(s) }"),
    ("error", "error", "loop over what may fail, without try",
     "fn f() -> void ! E { var it = Items { at: 0 }\nloop _ in it { }\nreturn ok() }"),
    ("error", "error", "loop try over what cannot fail",
     "fn f() -> void ! E { var it = Plain { at: 0 }\nloop try _ in it { }\nreturn ok() }"),
    ("error", "error", "loop try where nothing can be passed on",
     "fn f() { var it = Items { at: 0 }\nloop try _ in it { } }"),
    # A failure is not lost.
    ("ok", "error", "let _ is not the discard",
     "fn f() { let _ = write() }"),
    ("ok", "error", "lost in a tuple",
     "fn f() { both() }"),
    ("ok", "error", "lost in a record",
     "fn f() { held() }"),
    ("ok", "ok", "deliberate discard of a tuple",
     "fn f() { _ = both() }"),
    ("ok", "ok", "deliberate discard of a part",
     "fn f() -> i64 { let (n, _) = both()\nreturn n }"),
    ("ok", "ok", "last failure of several tries",
     "fn f() -> void ! E { var last = write()\nloop _ in 0..3 { last = write() }\nreturn last }"),
    ("ok", "error", "a plain value over a missing one",
     "fn f() -> ?i64 { return maybe() catch 64 }"),
    ("ok", "ok", "default for a failure",
     "fn f() -> i64 { return read() catch 64 }"),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, default=Path("target/release/strata.exe"))
    parser.add_argument("--candidate", action="store_true")
    args = parser.parse_args()
    failed = 0
    Path("target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="target") as tmp:
        for i, (baseline, proposed, label, body) in enumerate(CASES):
            source = Path(tmp) / f"case_{i}.str"
            source.write_text(PREFIX + body + "\nfn main() {}\n", encoding="utf8")
            run = subprocess.run([args.compiler, "check", source, "--json"],
                                 capture_output=True, text=True, encoding="utf8")
            result = json.loads(run.stdout)
            notes = result["diagnostics"]
            actual = ("error" if not result["ok"] else "warning" if notes else "ok")
            expected = proposed if args.candidate else baseline
            if (actual != expected or run.returncode != int(actual == "error")
                    or actual != "ok" and not any(
                        d["severity"] == actual and d["line"] > PREFIX.count("\n")
                        and Path(d["file"]).name == source.name for d in notes)):
                failed += 1
                print(f"{label}: expected {expected}, got {actual}", notes)
    print(f"{len(CASES) - failed}/{len(CASES)} checks matched")
    return int(failed > 0)


if __name__ == "__main__":
    raise SystemExit(main())
