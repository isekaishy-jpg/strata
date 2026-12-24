"""Compare equivalent lookups with Strata's own release compiler on Windows.
Run from the repo root with python docs/failure-measure.py.
Generated inputs, binaries and raw timings stay under target/failure-measure.
"""
import csv
import ctypes
import hashlib
import re
import statistics
import struct
import subprocess
import time
from pathlib import Path

compiler = Path("target/release/strata.exe").resolve()
out = Path("target/failure-measure")
out.mkdir(parents=True, exist_ok=True)
count = 256
cases = ["guard", "one_return", "match_try", "nested", "choice"]
base = """type E = | WrongType | Denied
fn lookup(x: i64) -> ?i64 ! E {
    if x == 0 { return ok(null) }
    if x == 1 { return err(E.WrongType) }
    if x == 2 { return err(E.Denied) }
    return ok(x)
}
"""
flat = """type Answer = | Found(i64) | Missing | Failed(E)
fn lookup(x: i64) -> Answer {
    if x == 0 { return Answer.Missing }
    if x == 1 { return Answer.Failed(E.WrongType) }
    if x == 2 { return Answer.Failed(E.Denied) }
    return Answer.Found(x)
}
"""
bodies = {
    "guard": """let n = try lookup(x)
    if n == null { return ok(DEFAULT) }
    return ok(n)""",
    "one_return": """let n = try lookup(x)
    return ok(if n == null { DEFAULT } else { n })""",
    "match_try": """return ok(match try lookup(x) { null => DEFAULT, n => n })""",
    "nested": """return match lookup(x) {
        ok(v) => ok(match v { null => DEFAULT, n => n })
        err(e) => err(e)
    }""",
    "choice": """return match lookup(x) {
        Found(n) => ok(n)
        Missing => ok(DEFAULT)
        Failed(e) => err(e)
    }""",
}


def program(case, n):
    result = "use std.time\ntest use std.testing\n" + base
    if case == "choice":
        result = result.split("fn lookup")[0] + flat
    for i in range(n):
        body = bodies[case].replace("DEFAULT", str(64 + i))
        result += f"fn read_{i}(x: i64) -> i64 ! E {{\n    {body}\n}}\n"
    result += "fn code(e: E) -> i64 { return if e == E.Denied { -2 } else { -1 } }\n"
    result += "fn main() -> i64 {\n    let x = time.now_ns() & 255\n    var total: i64 = 0\n"
    for i in range(n):
        result += f"    total += read_{i}((x + {i}) & 255) catch |e| code(e)\n"
    return result + "    return total & 127\n}\n"


def run(*args):
    result = subprocess.run([str(compiler), *args], capture_output=True, text=True)
    if result.returncode:
        raise SystemExit(result.stderr + result.stdout)
    return result.stdout + result.stderr


def build(src, exe):
    # GetProcessTimes includes user and kernel time for the compiler process.
    start = time.perf_counter()
    with subprocess.Popen([str(compiler), "build", src, "-o", exe],
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        stdout, stderr = child.communicate()
        wall = (time.perf_counter() - start) * 1000
        if child.returncode:
            raise SystemExit(stderr + stdout)
        fields = [ctypes.c_uint64() for _ in range(4)]
        if not ctypes.windll.kernel32.GetProcessTimes(
                ctypes.c_void_p(int(child._handle)), *(ctypes.byref(f) for f in fields)):
            raise ctypes.WinError()
        cpu = sum(t.value for t in fields[2:]) / 10000
        return wall, cpu


def section(exe):
    data = exe.read_bytes()
    start = struct.unpack_from("<I", data, 60)[0]
    sections = struct.unpack_from("<H", data, start + 6)[0]
    header = start + 24 + struct.unpack_from("<H", data, start + 20)[0]
    for i in range(sections):
        at = header + i * 40
        if data[at:at + 6] == b".text\0":
            size, _, _, offset = struct.unpack_from("<IIII", data, at + 8)
            return size, hashlib.sha256(data[offset:offset+size]).hexdigest()[:12]
    raise ValueError("No .text section")


def identity():
    return hashlib.sha256(compiler.read_bytes()).hexdigest()


if __name__ == "__main__":
    stamp = identity()
    print(run("--version").strip(), stamp[:12], flush=True)
    for case in cases:
        source = out / f"{case}.str"
        source.write_text(program(case, count), encoding="utf8")
        small = out / f"one_{case}.str"
        small.write_text(program(case, 1) + """
test "all four outcomes" {
    assert(try read_0(0) == 64)
    assert(try read_0(42) == 42)
    match read_0(1) { err(WrongType) => {}, _ => assert(false) }
    match read_0(2) { err(Denied) => {}, _ => assert(false) }
}
bench "one lookup" {
    loop i in testing.rounds() {
        let value = read_0(i & 255) catch |e| code(e)
    }
}
""", encoding="utf8")
        run("test", small, "--both", "--no-cache")

    timings = {c: [] for c in cases}
    for r in range(len(cases)):
        for case in cases[r:] + cases[:r]:
            line = run("bench", out / f"one_{case}.str")
            middle = re.search(r"middle\s+([.\d]+)\s*ns", line)
            if not middle:
                raise SystemExit(line)
            timings[case].append(float(middle[1]))
    for case, ns in timings.items():
        print(case, "median ns", statistics.median(ns), ns, flush=True)

    rows = []
    for r in range(-1, 2 * len(cases)):
        k = r % len(cases)
        for case in cases[k:] + cases[:k]:
            exe = out / f"{case}.exe"
            src = out / f"{case}.str"
            ms, cpu = build(src, exe)
            if r >= 0:
                rows.append((case, r, ms, cpu, *section(exe), exe.stat().st_size))
    with (out / "timings.csv").open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["case", "round", "build_ms", "cpu_ms", "text_bytes", "text_hash", "exe_bytes"])
        w.writerows(rows)
    for case in cases:
        print(case, set(row[4:] for row in rows if row[0] == case))
        for col in (2, 3):
            samples = [row[col] for row in rows if row[0] == case]
            print("wall" if col == 2 else "cpu", "median, min, max ms", *(round(v, 2) for v in
                  (statistics.median(samples), min(samples), max(samples))))
    assert stamp == identity(), "Compiler changed during the run. Rerun."
