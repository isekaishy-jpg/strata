"""How fast what Strata makes runs, how large it is, and how long it takes to make: one command.

    python -I tools/measure.py                        # everything
    python -I tools/measure.py kernels layouts        # some of it
    python -I tools/measure.py --record "M372 after"  # and keep the results

What is measured (`tests/measure/`):

  kernels   Nine loops, a few small shapes and four loops that work a word at a time (TEXT.md),
            beside `rustc -C opt-level=3`, both for a plain
            x86-64 (`rust`) and for x86-64-v3 (`rust v3`). Milliseconds, nanoseconds for the shapes.
  layouts   A step of particles in four layouts and spheres culled against a frustum, beside the
            processor's wide instructions written by hand. Nanoseconds a particle or a sphere.
  math      Every function of `std.math` beside the C runtime's (`ucrtbase.dll`). Nanoseconds a call.
  size      The bytes of code in a fixed set of programs, and the milliseconds each takes to build.
  build     A whole program of a million lines: seconds to check and to build, and peak memory.

Each value is the best of several runs, and is set beside the last one recorded on the same
machine (`tests/measure/results.jsonl`); a change of 3% or more is marked. To compare two
compilers on the same sources, build the first one's copy aside and name it with `--strata`:
programs and `std` change between recordings too.

A loop may run faster or slower for nothing but where in the program it came to be, which any change
before it moves (PERFORMANCE.md, entry 64). So `kernels` and `layouts` are timed at four places in a
line of 64 bytes, and the time given is the best of them; `placed` is how much longer the worst took,
marked from 5%. Each row's instructions are kept as well, by a number made from them without their
addresses: a time that changed where they did not is marked `same code`.

Nothing here passes or fails by how long something took, and `cargo test` runs none of it.
"""

import argparse
import ctypes
import ctypes.wintypes
import datetime
import hashlib
import json
import os
import platform
import random
import re
import shutil
import struct
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HERE = os.path.join(ROOT, "tests", "measure")
OUT = os.path.join(ROOT, "target", "measure")
RESULTS = os.path.join(HERE, "results.jsonl")
MARK = 0.03
PLACED = 0.05

# The programs whose size is kept: `std` alone, then each kit that makes a large one.
PROGRAMS = ["hello", "hashmap", "vec_and_sort", "self_full_compiler", "http_server", "physics_bench", "text_layout_bench", "openpbr_bench", "ui_showcase", "instrument_bench"]


class ProcessMemoryCounters(ctypes.Structure):
    _fields_ = [("cb", ctypes.wintypes.DWORD), ("PageFaultCount", ctypes.wintypes.DWORD)] + [
        (n, ctypes.c_size_t)
        for n in ("PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage",
                  "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage")
    ]


def run(args, env=None, cwd=None):
    """Run to its end: what it wrote, the seconds it took and the most memory it held."""
    start = time.perf_counter()
    p = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env, cwd=cwd)
    out = p.communicate()[0].decode("utf-8", "replace")
    took = time.perf_counter() - start
    if p.returncode != 0:
        sys.exit(f"{args[0]} failed ({p.returncode}):\n{out}")
    mem = ProcessMemoryCounters()
    mem.cb = ctypes.sizeof(mem)
    ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.wintypes.HANDLE(int(p._handle)), ctypes.byref(mem), mem.cb)
    return out, took, mem.PeakWorkingSetSize


class Strata:
    def __init__(self, exe, home):
        self.exe = exe
        self.env = dict(os.environ, STRATA_HOME=home)

    def build(self, source, exe):
        return run([self.exe, "build", source, "-o", exe], self.env)

    def check(self, source):
        return run([self.exe, "check", source], self.env)

    def disasm(self, source):
        return run([self.exe, "disasm", source], self.env)[0]


def rows(exe, runs):
    """The program's `name|time|result` lines, each time the best of `runs`."""
    best, results = {}, {}
    for _ in range(runs):
        for line in run([exe])[0].splitlines():
            if line.count("|") != 2:
                continue
            name, t, result = line.split("|")
            best[name] = min(best.get(name, float("inf")), float(t))
            results.setdefault(name, result)
    return best, results


def rust(source, name, flags):
    exe = os.path.join(OUT, name + ".exe")
    if not os.path.exists(exe) or os.path.getmtime(exe) < os.path.getmtime(source):
        run(["rustc", "-C", "opt-level=3", "-C", "codegen-units=1", *flags, source, "-o", exe])
    return exe


def placed_at(strata, source, at, path):
    """The program `source` written to `path`, with every function of it beginning `at` bytes into a line
    of 64: before each goes one that does nothing of use, as long as that takes. (One before them all
    would not do: the next loop the compiler places takes up what it moved.)"""
    starts = list(re.finditer(r"^(?:up )?fn (\w+)", source, re.M))
    names = [m[1] for m in starts]
    longer = [0] * len(starts)
    for _ in range(20):
        text, end = [], 0
        for k, m in enumerate(starts):
            # Each store takes four bytes; so many are not written into the caller.
            stores = "".join(f"    p[{i}] = a\n" for i in range(32 + 4 * longer[k]))
            text += [source[end:m.start()], f"fn before_{names[k]}(a: u8, p: ^u8) {{\n{stores}}}\n\n"]
            end = m.start()
        body = source.index("\n", starts[names.index("main")].start()) + 1
        calls = "".join(f"    before_{n}({i}, ^before[0])\n" for n in names for i in (1, 2))
        text += [source[end:body], "    var before: [128]u8 = [0; 128]\n", calls, source[body:]]
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write("".join(text))
        begins = {n: int(p, 16) for p, n in re.findall(r"^0x(\w+) <(?:m\d+_)?(\w+)>:", strata.disasm(path), re.M)}
        # One written into its callers has no place. What moves one moves those after it as well.
        off, moved = False, 0
        for k, n in enumerate(names):
            if n in begins and (by := (at - begins[n] - moved) // 16 % 4):
                was, longer[k] = longer[k], (longer[k] + by) % 4
                moved += 16 * (longer[k] - was)
                off = True
        if not off:
            return
    print(f"  (not every function of {os.path.basename(path)} could be put {at} bytes into a line)")


def functions_of(listing):
    """Each function's instructions in a disassembly, as `(address, text)`, without those that do
    nothing: how many of them there are is where the function is, not what it does."""
    out, here = {}, None
    for line in listing.splitlines():
        if m := re.match(r"0x\w+ <(?:m\d+_)?(\w+)>:", line):
            here = out.setdefault(m[1], [])
        elif here is not None and (m := re.match(r"\s+(\w{8}): (?:[0-9A-F]{2} )+\s*(.+)", line)):
            text = m[2].split(";")[0].strip()
            if not text.startswith("nop"):
                here.append((int(m[1], 16), text))
    return out


def fingerprints(source, listing):
    """For each row a program writes (by what its name begins with), a number made from the instructions of the functions it times, or
    from `main`'s where those are written into it."""
    functions = functions_of(listing)
    texts = {}
    for name, body in functions.items():
        at = {a: k for k, (a, _) in enumerate(body)}
        near = lambda m: f"@{at[int(m[0], 16)]}" if int(m[0], 16) in at else "@"
        # Where a constant or another function is depends on what else there is.
        texts[name] = "\n".join(re.sub(r"\[rip [+-] \d+\]", "[rip]", re.sub(r"0x\w{8}\b", near, t)) for _, t in body)
    found, start = {}, 0
    for m in re.finditer(r'\brow\("(\w+)"', source):
        # From the row before it, or where the function it is in begins.
        start = max(start, source.rfind("\nfn ", 0, m.start()), source.rfind("\nup fn ", 0, m.start()))
        called = sorted({n for n in re.findall(r"(?<!fn )\b(\w+)\(", source[start:m.start()]) if n in texts and n != "row"})
        start = m.end()
        found[m[1]] = hashlib.sha256("\n\n".join(texts[n] for n in called or ["main"]).encode()).hexdigest()[:12]
    return found


def twins(strata, runs, name, references):
    """A Strata program of `tests/measure` beside its twins: {row: {"strata": t, reference: t}}, with how
    much longer it takes at the worst of four places and what its instructions are."""
    source = open(os.path.join(HERE, name + ".str"), encoding="utf-8").read()
    exes, code = [], {}
    for at in range(0, 64, 16):
        path = os.path.join(OUT, f"{name}_strata_{at}")
        placed_at(strata, source, at, path + ".str")
        strata.build(path + ".str", path + ".exe")
        exes.append(path + ".exe")
        code = code or fingerprints(source, strata.disasm(path + ".str"))
    # In turn, so that what else the machine does falls on all alike.
    places, results = [{} for _ in exes], {}
    for _ in range(runs):
        for best, exe in zip(places, exes):
            ours, results = rows(exe, 1)
            for k, v in ours.items():
                best[k] = min(best.get(k, float("inf")), v)
    table = {}
    for k in places[0]:
        times = [best[k] for best in places]
        table[k] = {"strata": min(times), "placed": round(max(times) / min(times) - 1, 4), "code": code.get(k, code.get(k.rsplit("_", 1)[0]))}
    for label, flags in references:
        theirs, their_results = rows(rust(os.path.join(HERE, name + ".rs"), f"{name}_{label.replace(' ', '_')}", flags), runs)
        for k, v in theirs.items():
            if k not in table:
                sys.exit(f"{name}: the twin has a row `{k}` that Strata's does not")
            if abs(float(results[k]) - float(their_results[k])) > 1e-6 * abs(float(their_results[k])):
                sys.exit(f"{name}: `{k}` gives {results[k]} in Strata and {their_results[k]} in its twin: not the same work")
            table[k][label] = v
    return table


def measure_kernels(strata, runs):
    return twins(strata, runs, "kernels", [("rust", []), ("rust v3", ["-C", "target-cpu=x86-64-v3"])])


def measure_layouts(strata, runs):
    return twins(strata, runs, "layouts", [("by hand", ["-C", "no-vectorize-loops", "-C", "no-vectorize-slp"])])


# std.math: what to call it, the expression over x (and y), C's function, and where the
# arguments lie: `u` 0.05 to 19.95, `s` -0.99 to 0.99.
ONE_F64 = [
    ("sqrt", "math.sqrt(x)", "sqrt", "u"), ("abs", "math.abs_f64(x - 5.0)", "fabs", "u"), ("floor", "math.floor(x)", "floor", "u"),
    ("ceil", "math.ceil(x)", "ceil", "u"), ("round", "math.round(x)", "round", "u"), ("trunc", "math.trunc(x)", "trunc", "u"),
    ("sin", "math.sin(x)", "sin", "u"), ("cos", "math.cos(x)", "cos", "u"), ("tan", "math.tan(x)", "tan", "u"),
    ("exp", "math.exp(x)", "exp", "u"), ("exp2", "math.exp2(x)", "exp2", "u"), ("expm1", "math.expm1(x)", "expm1", "u"),
    ("ln", "math.ln(x)", "log", "u"), ("log2", "math.log2(x)", "log2", "u"), ("log10", "math.log10(x)", "log10", "u"),
    ("log1p", "math.log1p(x)", "log1p", "u"), ("atan", "math.atan(x)", "atan", "u"), ("asin", "math.asin(x)", "asin", "s"),
    ("acos", "math.acos(x)", "acos", "s"), ("sinh", "math.sinh(x)", "sinh", "s"), ("cosh", "math.cosh(x)", "cosh", "s"),
    ("tanh", "math.tanh(x)", "tanh", "s"), ("cbrt", "math.cbrt(x)", "cbrt", "u"),
    ("fast_sin", "math.fast_sin(x)", "sin", "u"), ("fast_cos", "math.fast_cos(x)", "cos", "u"), ("fast_exp", "math.fast_exp(x)", "exp", "u"),
    ("fast_ln", "math.fast_ln(x)", "log", "u"), ("fast_atan", "math.fast_atan(x)", "atan", "u"),
]
TWO_F64 = [
    ("pow", "math.pow_f64(x, y)", "pow"), ("atan2", "math.atan2(x, y)", "atan2"), ("hypot", "math.hypot(x, y)", "hypot"), ("fmod", "math.fmod(x, y)", "fmod"),
    ("min", "math.min_f64(x, y)", "fmin"), ("max", "math.max_f64(x, y)", "fmax"), ("fast_pow", "math.fast_pow(x, y)", "pow"), ("fast_atan2", "math.fast_atan2(x, y)", "atan2"),
]
ONE_F32 = [
    ("sqrt_f32", "math.sqrt_f32(x)", "sqrtf"), ("floor_f32", "math.floor_f32(x)", "floorf"), ("sin_f32", "math.sin_f32(x)", "sinf"), ("cos_f32", "math.cos_f32(x)", "cosf"),
    ("exp_f32", "math.exp_f32(x)", "expf"), ("ln_f32", "math.ln_f32(x)", "logf"), ("tanh_f32", "math.tanh_f32(x)", "tanhf"), ("atan_f32", "math.atan_f32(x)", "atanf"),
    ("fast_sin_f32", "math.fast_sin_f32(x)", "sinf"), ("fast_cos_f32", "math.fast_cos_f32(x)", "cosf"), ("fast_exp_f32", "math.fast_exp_f32(x)", "expf"), ("fast_ln_f32", "math.fast_ln_f32(x)", "logf"),
]
TWO_F32 = [
    ("pow_f32", "math.pow_f32(x, y)", "powf"), ("atan2_f32", "math.atan2_f32(x, y)", "atan2f"),
    ("fast_pow_f32", "math.fast_pow_f32(x, y)", "powf"), ("fast_atan2_f32", "math.fast_atan2_f32(x, y)", "atan2f"),
]


def math_program():
    """Every function in a loop of its own over 4,096 arguments, the loop's own cost taken off."""
    src = ["use std.fmt", "use std.math", "use std.time", ""]
    declared = {}
    for ty, one, two in (("f64", ONE_F64, TWO_F64), ("f32", ONE_F32, TWO_F32)):
        for entry in one:
            declared[entry[2]] = f"(x: {ty}) -> {ty}"
        for entry in two:
            declared[entry[2]] = f"(x: {ty}, y: {ty}) -> {ty}"
    declared["fma"] = "(x: f64, y: f64, z: f64) -> f64"
    src += [f'extern "ucrtbase.dll" fn {c}{sig}' for c, sig in sorted(declared.items())]
    src += ["", "let N: i64 = 2000000", "var u: [4096]f64 = [0.0; 4096]", "var s: [4096]f64 = [0.0; 4096]", "var uf: [4096]f32 = [0.0; 4096]", "var sink: f64 = 0.0", ""]

    def loop(name, ty, body, two=False):
        src.extend([f"fn {name}(xs: ^{ty}) -> {ty} {{", f"    var t: {ty} = 0.0", "    loop i in 0..N {", "        let x = xs[i & 4095]"]
                   + (["        let y = xs[(i + 1777) & 4095]"] if two else []) + [f"        t += {body}", "    }", "    return t", "}", ""])

    for ty in ("f64", "f32"):
        loop(f"base_{ty}", ty, "x")
        src.extend([f"fn best_{ty}(f: fn(^{ty}) -> {ty}, xs: ^{ty}) -> i64 {{", "    var best: i64 = 0x7FFFFFFFFFFFFFFF", "    loop k in 0..3 {", "        let t0 = time.now_ns()",
                    "        sink += f(xs) as f64", "        let d = time.now_ns() - t0", "        if d < best { best = d }", "    }", "    return best", "}", ""])
    calls = []

    def both(name, ty, expr, c_expr, args, two=False):
        loop(f"s_{name}", ty, expr, two)
        loop(f"c_{name}", ty, c_expr, two)
        calls.append((name, ty, args))

    for name, expr, c, args in ONE_F64:
        both(name, "f64", expr, f"{c}({'x - 5.0' if name == 'abs' else 'x'})", args)
    for name, expr, c in TWO_F64:
        both(name, "f64", expr, f"{c}(x, y)", "u", True)
    both("fma", "f64", "math.fma(x, x, x)", "fma(x, x, x)", "u")
    both("lerp", "f64", "math.lerp(x, 2.0, 0.25)", "x + (2.0 - x) * 0.25", "u")
    for name, expr, c in ONE_F32:
        both(name, "f32", expr, f"{c}(x)", "uf")
    for name, expr, c in TWO_F32:
        both(name, "f32", expr, f"{c}(x, y)", "uf", True)
    src += ["up fn main() -> i64 {", "    var seed: u64 = 0x9E3779B97F4A7C15", "    loop i in 0..4096 {", "        seed = seed *% 6364136223846793005 +% 1442695040888963407",
            "        let r = ((seed >> 11) as f64) / 9007199254740992.0", "        u[i] = 0.05 + r * 19.9", "        s[i] = r * 1.98 - 0.99", "        uf[i] = (0.05 + r * 19.9) as f32", "    }",
            "    let b_f64 = best_f64(base_f64, ^u[0])", "    let b_f32 = best_f32(base_f32, ^uf[0])"]
    for name, ty, args in calls:
        for side in ("s", "c"):
            src.append(f'    fmt.println("{side}_{name}|{{:.3}}|0", ((best_{ty}({side}_{name}, ^{args}[0]) - b_{ty}) as f64) / (N as f64))')
    return "\n".join(src + ["    return 0", "}", ""])


def measure_math(strata, runs):
    source = os.path.join(OUT, "math.str")
    with open(source, "w", encoding="utf-8", newline="\n") as f:
        f.write(math_program())
    exe = os.path.join(OUT, "math.exe")
    strata.build(source, exe)
    best, _ = rows(exe, runs)
    return {k[2:]: {"strata": v, "ucrtbase": best["c_" + k[2:]]} for k, v in best.items() if k.startswith("s_")}


def code_bytes(exe):
    """The size of a program's `.text`, as its header gives it: not rounded up as the file is."""
    data = open(exe, "rb").read()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    sections, optional = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    for i in range(sections):
        at = pe + 24 + optional + 40 * i
        if data[at:at + 8].rstrip(b"\0") == b".text":
            return struct.unpack_from("<I", data, at + 8)[0]
    sys.exit(f"{exe} has no .text")


def measure_size(strata, runs):
    table = {}
    for name in PROGRAMS:
        exe = os.path.join(OUT, "size.exe")
        took = min(strata.build(os.path.join(ROOT, "examples", name + ".str"), exe)[1] for _ in range(runs))
        table[name + " code"] = {"strata": code_bytes(exe)}
        table[name + " build ms"] = {"strata": round(took * 1000, 1)}
    return table


def million_lines(folder, total, functions=250):
    """A whole program of about `total` lines: modules in a chain, each of `functions` functions of
    about 20 lines (locals, arithmetic, a loop, branches, a record, an array), every one reachable."""
    random.seed(7)
    shutil.rmtree(folder, ignore_errors=True)
    os.makedirs(folder)
    modules = max(1, total // (functions * 20 + 270))
    for m in range(modules):
        src = [f"use m{m - 1:04}"] if m else []
        src += ["", "type Item = {", "    key: i64,", "    weight: f64,", "    tag: u8,", "}", ""]
        for k in range(functions):
            a, b, c = random.randint(2, 97), random.randint(1, 50), random.randint(3, 30)
            src += [f"fn f{k}(x: i64, y: i64) -> i64 {{", f"    var acc: i64 = x * {a} + y", "    var table: [8]i64 = [0; 8]", "    loop i in 0..8 {",
                    f"        table[i] = (acc +% i * {b}) & 1023", "        acc = acc +% table[i]", "    }",
                    f"    let item = Item {{ key: acc, weight: (y as f64) * {c}.5, tag: (x & 255) as u8 }}", f"    if item.key > {a * 100} && item.tag != {b} {{",
                    f"        acc = acc -% item.key / {c}", f"    }} else if item.weight > {a}.0 {{", "        acc = acc +% (item.weight as i64)", "    } else {", f"        acc = acc ^ {a * b}", "    }"]
            if k >= 2:
                src.append(f"    acc = acc +% f{random.randint(0, k - 1)}(acc & 255, {b}) -% f{random.randint(0, k - 1)}(y, acc & 63)")
            else:
                src.append(f"    acc = acc +% table[{k}]")
            src += ["    return acc", "}", ""]
        src += ["up fn run(seed: i64) -> i64 {", "    var t: i64 = seed"] + ([f"    t = t +% m{m - 1:04}.run(seed +% 1)"] if m else [])
        src += [f"    t = t +% f{k}(t & 4095, {k})" for k in range(functions)] + ["    return t", "}", ""]
        with open(os.path.join(folder, f"m{m:04}.str"), "w", newline="\n") as f:
            f.write("\n".join(src))
    main = os.path.join(folder, "main.str")
    with open(main, "w", newline="\n") as f:
        f.write(f"use std.io\nuse m{modules - 1:04}\n\nup fn main() -> i64 {{\n    io.println_i64(m{modules - 1:04}.run(1))\n    return 0\n}}\n")
    return main


def measure_build(strata, runs):
    main = million_lines(os.path.join(OUT, "million"), 1000000)
    exe = os.path.join(OUT, "million.exe")
    checks = [strata.check(main) for _ in range(min(runs, 2))]
    builds = [strata.build(main, exe) for _ in range(min(runs, 2))]
    return {
        "check s": {"strata": round(min(c[1] for c in checks), 2)},
        "build s": {"strata": round(min(b[1] for b in builds), 2)},
        "build peak MB": {"strata": round(min(b[2] for b in builds) / 1048576)},
        "code": {"strata": code_bytes(exe)},
    }


GROUPS = {"kernels": (measure_kernels, 5), "layouts": (measure_layouts, 5), "math": (measure_math, 3), "size": (measure_size, 3), "build": (measure_build, 2)}


def machine():
    import winreg
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as k:
        cpu = winreg.QueryValueEx(k, "ProcessorNameString")[0].strip()
    return f"{cpu}, {os.cpu_count()} threads, Windows {platform.version()}"


def last_recorded(group, where):
    found = None
    if os.path.exists(RESULTS):
        for line in open(RESULTS, encoding="utf-8"):
            r = json.loads(line)
            if r["group"] == group and r["machine"] == where:
                found = r
    return found


def number(v):
    return f"{v:,.0f}" if v >= 1000 else f"{v:.3g}" if v < 10 else f"{v:.1f}"


def show(group, table, last):
    references = [k for k in next(iter(table.values())) if k not in ("strata", "placed", "code")]
    placed = any("placed" in r for r in table.values())
    print(f"\n{group}" + (f"   (last: {last['label']}, {last['date']})" if last else ""))
    print(f"  {'':<24}{'strata':>12}{'last':>12}{'change':>10}" + (f"{'placed':>9}" if placed else "") + "".join(f"{r:>12}{'times':>7}" for r in references))
    for name, r in table.items():
        was = last["table"].get(name, {}) if last else {}
        before, alike = was.get("strata"), was.get("code") and was.get("code") == r.get("code")
        line = f"  {name:<24}{number(r['strata']):>12}"
        if before:
            change = r["strata"] / before - 1
            line += f"{number(before):>12}{change * 100:>+8.1f}%{'*' if abs(change) >= MARK else ' '}"
        else:
            line += f"{'':>12}{'':>10}"
        if placed:
            line += f"{r['placed'] * 100:>+7.1f}%{'*' if r['placed'] >= PLACED else ' '}"
        for ref in references:
            line += f"{number(r[ref]):>12}{r['strata'] / r[ref]:>7.2f}" if r.get(ref, 0) > 0 else f"{'-':>12}{'':>7}"
        if before and abs(r["strata"] / before - 1) >= MARK and alike:
            line += "  same code"
        print(line)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("groups", nargs="*", metavar="group", help=" ".join(GROUPS))
    ap.add_argument("--strata", default=os.path.join(ROOT, "target", "release", "strata.exe"), help="the compiler to measure")
    ap.add_argument("--home", default=ROOT, help="where its std and kit are")
    ap.add_argument("--runs", type=int, help="how many runs each value is the best of")
    ap.add_argument("--record", metavar="LABEL", help="keep the results, under this name")
    a = ap.parse_args()
    for g in a.groups:
        if g not in GROUPS:
            ap.error(f"no group `{g}`: {', '.join(GROUPS)}")
    os.makedirs(OUT, exist_ok=True)
    strata, where = Strata(a.strata, a.home), machine()
    version = run([a.strata, "--version"])[0].strip()
    print(f"{version}, {where}")
    for g in a.groups or GROUPS:
        measure, runs = GROUPS[g]
        table = measure(strata, a.runs or runs)
        show(g, table, last_recorded(g, where))
        if a.record:
            with open(RESULTS, "a", encoding="utf-8", newline="\n") as f:
                f.write(json.dumps({"label": a.record, "date": datetime.date.today().isoformat(), "strata": version, "machine": where, "group": g, "table": table}) + "\n")


if __name__ == "__main__":
    main()
