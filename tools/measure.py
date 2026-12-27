"""How fast what Strata makes runs, how large it is, and how long it takes to make: one command.

    python -I tools/measure.py                        # everything
    python -I tools/measure.py kernels layouts        # some of it
    python -I tools/measure.py --record "M372 after"  # and keep the results
    python -I tools/measure.py --table                # write docs/benchmarks.md from what is kept

What is measured (`tests/measure/`):

  kernels   Nine loops, a few small shapes and four loops that work a word at a time,
            beside the same work in Rust (`rustc -C opt-level=3`), C (`clang -O3`) and Zig
            (`-O ReleaseFast`), each for a plain x86-64 and for x86-64-v3 (`rust v3`), which is what
            Strata writes for, and CPython, whose rows do a part of the work, scaled
            (`kernels.py`). Milliseconds, nanoseconds for the shapes. A compiler that is not found
            leaves its column out.
  layouts   A step of particles in four layouts and spheres culled against a frustum, beside the
            processor's wide instructions written by hand and the same loops in the other languages
            (`layouts_plain.*`, x86-64-v3; `_arr` and `_mask` where a language has arithmetic on
            whole arrays). Nanoseconds a particle or a sphere.
  std       What a program asks of `std` most, sorting, maps, numbers and text, a channel (`library.str`),
            beside Rust's own library asked for the same. Nanoseconds an item, a KB or a call.
  math      Every function of `std.math` beside the C runtime's (`ucrtbase.dll`), and the other
            languages' own, x86-64-v3. Nanoseconds a call.
  size      The bytes of code in a fixed set of programs, and the milliseconds each takes to build.
            Four small ones are written in the other languages too (`tests/measure/small`); the
            rest are of Strata's kits. Zig's own cache is emptied before each build, but for what it
            keeps of its library.
  programs  Whole programs (`examples/*_bench.str` and others): milliseconds each takes to run, from
            the repository's folder, and the bytes of its code. Built from `--home`'s sources.
  build     A whole program of a million lines: seconds to check and to build, and peak memory.
            The others get the same functions, line for line, in as many files, and may use every
            processor; C's are compiled apart, one compiler for each processor, and linked. Their
            memory is that of all their processes together.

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
    """The program's `name|time|result` lines, each time the best of `runs`. `exe` is a path, or the
    command as a list."""
    best, results = {}, {}
    for _ in range(runs):
        for line in run(exe if isinstance(exe, list) else [exe])[0].splitlines():
            if line.count("|") != 2:
                continue
            name, t, result = line.split("|")
            best[name] = min(best.get(name, float("inf")), float(t))
            results.setdefault(name, result)
    return best, results


def found(name, *places):
    """A program on the path, or at one of `places`: None where it is not."""
    return shutil.which(name) or next((p for p in places if os.path.exists(p)), None)


# How each twin is built, by its file's ending: the compiler, and the command given the source and
# the program to make. CPython's twin is run, not built.
LANGUAGES = {
    "rs": (lambda: found("rustc"), lambda cc, src, exe, flags: [cc, "-C", "opt-level=3", "-C", "codegen-units=1", *flags, src, "-o", exe]),
    "c": (lambda: found("clang", r"C:\Program Files\LLVM\bin\clang.exe"), lambda cc, src, exe, flags: [cc, "-O3", *flags, src, "-o", exe]),
    "zig": (lambda: found("zig", r"C:\zig\zig.exe"),
            lambda cc, src, exe, flags: [cc, "build-exe", src, "-O", "ReleaseFast", "-target", "x86_64-windows", "-mcpu=x86_64", *flags, f"-femit-bin={exe}"]),
    "py": (lambda: sys.executable, None),
}


# What makes each write for the processors Strata does. A sum and a product stay two operations in C, as
# they are in the others.
V3 = {"rs": ["-C", "target-cpu=x86-64-v3"], "c": ["-march=x86-64-v3", "-ffp-contract=off"], "zig": ["-mcpu=x86_64_v3"], "py": []}
CALLED = {"rs": "rust", "c": "c", "zig": "zig", "py": "python"}


def twin(source, name, flags):
    """The command that runs a twin, built first where it is older than its source; None where its
    compiler is not found."""
    cc, command = LANGUAGES[source.rsplit(".", 1)[1]]
    cc = cc()
    if cc is None:
        return None
    if command is None:
        return [cc, "-I", source]
    exe = os.path.join(OUT, name + ".exe")
    if not os.path.exists(exe) or os.path.getmtime(exe) < os.path.getmtime(source):
        run(command(cc, source, exe, flags), cwd=OUT)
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
    for label, ending, flags, *other in references:
        command = twin(os.path.join(HERE, f"{other[0] if other else name}.{ending}"), f"{name}_{label.replace(' ', '_')}", flags)
        if command is None:
            print(f"  ({label}: no compiler found, left out)")
            continue
        # CPython's rows take seconds each: once is enough.
        theirs, their_results = rows(command, 1 if ending == "py" else runs)
        for k, v in theirs.items():
            if k not in table:
                sys.exit(f"{name}: the twin has a row `{k}` that Strata's does not")
            if abs(float(results[k]) - float(their_results[k])) > 1e-6 * abs(float(their_results[k])):
                sys.exit(f"{name}: `{k}` gives {results[k]} in Strata and {their_results[k]} in its twin: not the same work")
            table[k][label] = v
    return table


def measure_kernels(strata, runs):
    return twins(strata, runs, "kernels", [("rust", "rs", []), ("rust v3", "rs", V3["rs"]), ("c", "c", []), ("c v3", "c", V3["c"]), ("zig", "zig", []), ("zig v3", "zig", V3["zig"]),
                                           ("python", "py", [])])


def measure_layouts(strata, runs):
    return twins(strata, runs, "layouts", [("by hand", "rs", ["-C", "no-vectorize-loops", "-C", "no-vectorize-slp"], "layouts"), ("rust v3", "rs", V3["rs"], "layouts_plain"),
                                           ("c v3", "c", V3["c"], "layouts_plain"), ("zig v3", "zig", V3["zig"], "layouts_plain"), ("python", "py", [], "layouts_plain")])


def measure_std(strata, runs):
    return twins(strata, runs, "library", [("rust", "rs", []), ("rust v3", "rs", V3["rs"])])


# std.math: what to call it, the expression over x (and y), C's function, and where the
# arguments lie: `u` 0.05 to 19.95, `s` -0.99 to 0.99.
ONE_F64 = [
    ("sqrt", "math.sqrt(x)", "sqrt", "u"), ("abs", "math.abs(x - 5.0)", "fabs", "u"), ("floor", "math.floor(x)", "floor", "u"),
    ("ceil", "math.ceil(x)", "ceil", "u"), ("round", "math.round(x)", "round", "u"), ("trunc", "math.trunc(x)", "trunc", "u"),
    ("sin", "math.sin(x)", "sin", "u"), ("cos", "math.cos(x)", "cos", "u"), ("tan", "math.tan(x)", "tan", "u"),
    ("exp", "math.exp(x)", "exp", "u"), ("exp2", "math.exp2(x)", "exp2", "u"), ("expm1", "math.expm1(x)", "expm1", "u"),
    ("ln", "math.ln(x)", "log", "u"), ("log2", "math.log2(x)", "log2", "u"), ("log10", "math.log10(x)", "log10", "u"),
    ("log1p", "math.log1p(x)", "log1p", "u"), ("atan", "math.atan(x)", "atan", "u"), ("asin", "math.asin(x)", "asin", "s"),
    ("acos", "math.acos(x)", "acos", "s"), ("sinh", "math.sinh(x)", "sinh", "s"), ("cosh", "math.cosh(x)", "cosh", "s"),
    ("tanh", "math.tanh(x)", "tanh", "s"), ("cbrt", "math.cbrt(x)", "cbrt", "u"),
    ("fast_atan", "math.fast_atan(x)", "atan", "u"),
]
TWO_F64 = [
    ("pow", "math.pow(x, y)", "pow"), ("atan2", "math.atan2(x, y)", "atan2"), ("hypot", "math.hypot(x, y)", "hypot"), ("fmod", "math.fmod(x, y)", "fmod"),
    ("min", "math.min(x, y)", "fmin"), ("max", "math.max(x, y)", "fmax"),
]
ONE_F32 = [
    ("sqrt_f32", "math.sqrt(x)", "sqrtf"), ("floor_f32", "math.floor(x)", "floorf"), ("sin_f32", "math.sin(x)", "sinf"), ("cos_f32", "math.cos(x)", "cosf"),
    ("exp_f32", "math.exp(x)", "expf"), ("ln_f32", "math.ln(x)", "logf"), ("tanh_f32", "math.tanh(x)", "tanhf"), ("atan_f32", "math.atan(x)", "atanf"),
]
TWO_F32 = [
    ("pow_f32", "math.pow(x, y)", "powf"), ("atan2_f32", "math.atan2(x, y)", "atan2f"),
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


# The same functions in the other languages, where they are not C's name for them: over `x` and `y`.
MATH_RS = {"abs": "(x - 5.0).abs()", "expm1": "x.exp_m1()", "log1p": "x.ln_1p()", "pow": "x.powf(y)", "atan2": "x.atan2(y)", "hypot": "x.hypot(y)", "fmod": "x % y", "min": "x.min(y)", "max": "x.max(y)",
           "fma": "x.mul_add(x, x)", "lerp": "x + (2.0 - x) * 0.25"}
MATH_ZIG = {"abs": "@abs(x - 5.0)", "ln": "@log(x)", **{f: f"std.math.{f}(x)" for f in ("expm1", "log1p", "atan", "asin", "acos", "sinh", "cosh", "tanh", "cbrt")}, "pow": "std.math.pow(T, x, y)",
            "atan2": "std.math.atan2(x, y)", "hypot": "std.math.hypot(x, y)", "fmod": "@rem(x, y)", "min": "@min(x, y)", "max": "@max(x, y)", "fma": "@mulAdd(T, x, x, x)", "lerp": "x + (2.0 - x) * 0.25"}
MATH_PY = {"abs": "abs(x - 5.0)", "round": "round(x)", "ln": "log(x)", "pow": "pow(x, y)", "atan2": "atan2(x, y)", "hypot": "hypot(x, y)", "fmod": "fmod(x, y)", "min": "min(x, y)", "max": "max(x, y)",
           "lerp": "x + (2.0 - x) * 0.25"}


def math_twin(ending):
    """`math_program` in another language: the same loops over the same arguments. CPython does a part of the
    turns and has no 32-bit floats; `fast_atan` is Strata's alone, and `fma` came to CPython later."""
    rows = [(name, "f64", c, args, False) for name, _, c, args in ONE_F64 if name != "fast_atan"] + [(name, "f64", c, "u", True) for name, _, c in TWO_F64]
    rows += [("fma", "f64", "fma", "u", False), ("lerp", "f64", "", "u", False)]
    rows += [(name, "f32", c, "uf", False) for name, _, c in ONE_F32] + [(name, "f32", c, "uf", True) for name, _, c in TWO_F32]
    out = []
    if ending == "rs":
        out += ["use std::hint::black_box;", "use std::time::Instant;", "const N: usize = 2000000;"]
        for ty in ("f64", "f32"):
            out += [f"fn best_{ty}(f: fn(&[{ty}; 4096]) -> {ty}, xs: &[{ty}; 4096]) -> f64 {{", "    let mut best = f64::MAX;",
                    "    for _ in 0..3 { let t = Instant::now(); black_box(black_box(f)(black_box(xs))); best = best.min(t.elapsed().as_nanos() as f64); }", "    best", "}"]
        loop = "#[inline(never)] fn {n}(xs: &[{ty}; 4096]) -> {ty} {{ let mut t: {ty} = 0.0; for i in 0..N {{ let x = xs[i & 4095]; {y}t += {e}; }} t }}"
        second, end = "let y = xs[(i + 1777) & 4095]; ", ["}"]
        expr = lambda name, ty, c, two: MATH_RS.get(name, f"x.{name}()")
        main = ["fn main() {", "    let (mut u, mut s, mut uf) = ([0f64; 4096], [0f64; 4096], [0f32; 4096]);", "    let mut seed = 0x9E3779B97F4A7C15u64;", "    for i in 0..4096 {",
                "        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);", "        let r = (seed >> 11) as f64 / 9007199254740992.0;",
                "        u[i] = 0.05 + r * 19.9; s[i] = r * 1.98 - 0.99; uf[i] = (0.05 + r * 19.9) as f32;", "    }", "    let (b_f64, b_f32) = (best_f64(base_f64, &u), best_f32(base_f32, &uf));"]
        call = '    println!("{name}|{{:.3}}|0", (best_{ty}({name}, &{args}) - b_{ty}) / N as f64);'
    elif ending == "c":
        out += ["#include <math.h>", "#include <stdint.h>", "#include <stdio.h>", "#include <windows.h>", "#undef min", "#undef max", "#define N 2000000", "static volatile double sink;",
                "static double now(void) { LARGE_INTEGER c, f; QueryPerformanceCounter(&c); QueryPerformanceFrequency(&f); return (double)c.QuadPart * 1e9 / (double)f.QuadPart; }"]
        for ty, c in (("f64", "double"), ("f32", "float")):
            out += [f"typedef {c} {ty};", f"static double best_{ty}({ty} (*volatile f)(const {ty} *), const {ty} *xs) {{", "    double best = 1e300;",
                    "    for (int k = 0; k < 3; k++) { double t = now(); sink = f(xs); t = now() - t; if (t < best) best = t; }", "    return best;", "}"]
        loop = "__attribute__((noinline)) static {ty} s_{n}(const {ty} *xs) {{ {ty} t = 0; for (size_t i = 0; i < N; i++) {{ {ty} x = xs[i & 4095]; {y}t += {e}; }} return t; }}"
        second, end = "{ty} y = xs[(i + 1777) & 4095]; ", ["    return 0;", "}"]
        expr = lambda name, ty, c, two: {"abs": "fabs(x - 5.0)", "fma": "fma(x, x, x)", "lerp": "x + (2.0 - x) * 0.25"}.get(name, f"{c}(x{', y' if two else ''})")
        main = ["static double u[4096], s[4096];", "static float uf[4096];", "int main(void) {", "    uint64_t seed = 0x9E3779B97F4A7C15;", "    for (int i = 0; i < 4096; i++) {",
                "        seed = seed * 6364136223846793005u + 1442695040888963407u;", "        double r = (double)(seed >> 11) / 9007199254740992.0;",
                "        u[i] = 0.05 + r * 19.9; s[i] = r * 1.98 - 0.99; uf[i] = (float)(0.05 + r * 19.9);", "    }", "    double b_f64 = best_f64(s_base_f64, u), b_f32 = best_f32(s_base_f32, uf);"]
        call = '    printf("{name}|%.3f|0\\n", (best_{ty}(s_{name}, {args}) - b_{ty}) / N);'
    elif ending == "zig":
        out += ['const std = @import("std");', 'extern "kernel32" fn QueryPerformanceCounter(count: *i64) callconv(.winapi) i32;', 'extern "kernel32" fn QueryPerformanceFrequency(freq: *i64) callconv(.winapi) i32;',
                "const N = 2000000;", "fn now() f64 { var c: i64 = 0; var f: i64 = 0; _ = QueryPerformanceCounter(&c); _ = QueryPerformanceFrequency(&f); return @as(f64, @floatFromInt(c)) * 1e9 / @as(f64, @floatFromInt(f)); }",
                "fn best(comptime T: type, f: *const fn (*const [4096]T) T, xs: *const [4096]T) f64 {", "    var least: f64 = std.math.inf(f64);", "    var g = f;", "    std.mem.doNotOptimizeAway(&g);",
                "    for (0..3) |_| { const t = now(); std.mem.doNotOptimizeAway(g(xs)); least = @min(least, now() - t); }", "    return least;", "}"]
        loop = "noinline fn s_{n}(xs: *const [4096]{ty}) {ty} {{ const T = {ty}; var t: T = 0; for (0..N) |i| {{ const x = xs[i & 4095]; {y}t += {e}; }} return t; }}"
        second, end = "const y = xs[(i + 1777) & 4095]; ", ["}"]
        expr = lambda name, ty, c, two: MATH_ZIG.get(name.replace("_f32", ""), f"@{name.replace('_f32', '')}(x)")
        main = ["pub fn main() void {", "    var u: [4096]f64 = undefined;", "    var s: [4096]f64 = undefined;", "    var uf: [4096]f32 = undefined;", "    var seed: u64 = 0x9E3779B97F4A7C15;",
                "    for (0..4096) |i| {", "        seed = seed *% 6364136223846793005 +% 1442695040888963407;", "        const r = @as(f64, @floatFromInt(seed >> 11)) / 9007199254740992.0;",
                "        u[i] = 0.05 + r * 19.9;", "        s[i] = r * 1.98 - 0.99;", "        uf[i] = @floatCast(0.05 + r * 19.9);", "    }", "    const b_f64 = best(f64, s_base_f64, &u);", "    const b_f32 = best(f32, s_base_f32, &uf);"]
        call = '    std.debug.print("{name}|{{d:.3}}|0\\n", .{{(best({ty}, s_{name}, &{args}) - b_{ty}) / N}});'
    else:
        out += ["from math import *", "from time import perf_counter_ns", "N = 40000", "", "def best_f64(f, xs):", "    least = 1e300", "    for _ in range(3):", "        t = perf_counter_ns()", "        f(xs)",
                "        least = min(least, perf_counter_ns() - t)", "    return least"]
        loop = "def s_{n}(xs):\n    t = 0.0\n    for i in range(N):\n        x = xs[i & 4095]\n        {y}t += {e}"
        second, end = "y = xs[(i + 1777) & 4095]; ", []
        expr = lambda name, ty, c, two: MATH_PY.get(name, f"{c}(x)")
        main = ["u, s, seed = [], [], 0x9E3779B97F4A7C15", "for i in range(4096):", "    seed = (seed * 6364136223846793005 + 1442695040888963407) & 0xFFFFFFFFFFFFFFFF", "    r = (seed >> 11) / 9007199254740992.0",
                "    u.append(0.05 + r * 19.9)", "    s.append(r * 1.98 - 0.99)", "b_f64 = best_f64(s_base_f64, u)"]
        call = 'print(f"{name}|{{(best_f64(s_{name}, {args}) - b_f64) / N:.3f}}|0")'
        rows = [r for r in rows if r[1] == "f64" and r[0] != "fma"]
    if ending == "rs":
        # (`min`, `max` and the rest are names of nothing in Rust, so a loop may have them.)
        MATH = {name: MATH_RS.get(name.replace("_f32", ""), f"x.{name.replace('_f32', '')}()") for name, *_ in rows}
        expr = lambda name, ty, c, two: MATH[name]
    bases = ("f64",) if ending == "py" else ("f64", "f32")
    out += [loop.format(n=f"base_{ty}", ty=ty, y="", e="x") for ty in bases]
    out += [loop.format(n=name, ty=ty, y=second.format(ty=ty) if two else "", e=expr(name, ty, c, two)) for name, ty, c, _, two in rows]
    return "\n".join(out + main + [call.format(name=name, ty=ty, args=args) for name, ty, _, args, _ in rows] + end + [""])


def measure_math(strata, runs):
    source = os.path.join(OUT, "math.str")
    with open(source, "w", encoding="utf-8", newline="\n") as f:
        f.write(math_program())
    exe = os.path.join(OUT, "math.exe")
    strata.build(source, exe)
    best, _ = rows(exe, runs)
    table = {k[2:]: {"strata": v, "ucrtbase": best["c_" + k[2:]]} for k, v in best.items() if k.startswith("s_")}
    for ending, label in CALLED.items():
        source = os.path.join(OUT, f"math_twin.{ending}")
        text = math_twin(ending)
        if not os.path.exists(source) or open(source, encoding="utf-8").read() != text:
            with open(source, "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
        command = twin(source, f"math_{label}", V3[ending])
        if command is None:
            print(f"  ({label}: no compiler found, left out)")
            continue
        for name, v in rows(command, runs)[0].items():
            table[name][label] = v
    return table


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
        took = min(strata.build(os.path.join(strata.env["STRATA_HOME"], "examples", name + ".str"), exe)[1] for _ in range(runs))
        table[name + " code"] = {"strata": code_bytes(exe)}
        table[name + " build ms"] = {"strata": round(took * 1000, 1)}
    cache = os.path.join(OUT, "zig_cache")
    for name in PROGRAMS:
        want = None
        for ending in ("rs", "c", "zig"):
            source = os.path.join(HERE, "small", f"{name}.{ending}")
            cc = LANGUAGES[ending][0]()
            if not os.path.exists(source) or cc is None:
                continue
            exe = os.path.join(OUT, f"small_{ending}.exe")
            command = LANGUAGES[ending][1](cc, source, exe, V3[ending] + (["--cache-dir", cache] if ending == "zig" else []))
            if ending == "zig":
                run(command, cwd=OUT)  # The library's own parts are made once, and kept.
            best = float("inf")
            for _ in range(runs):
                shutil.rmtree(cache, ignore_errors=True)
                best = min(best, run(command, cwd=OUT)[1])
            if want is None:
                strata.build(os.path.join(strata.env["STRATA_HOME"], "examples", name + ".str"), os.path.join(OUT, "size.exe"))
                want = run([os.path.join(OUT, "size.exe")])[0].split()
            if run([exe])[0].split() != want:
                sys.exit(f"{source} does not write what the example does")
            table[name + " code"][CALLED[ending]] = code_bytes(exe)
            table[name + " build ms"][CALLED[ending]] = round(best * 1000, 1)
    return table


# Whole programs that take long enough to time, and print what they did rather than wait for input.
BENCHES = ["synth_benchmark", "openpbr_bench", "instrument_bench", "kit_bench", "camera_bench", "text_layout_bench", "anim_bench", "physics_bench", "nav_bench", "self_full_compiler"]


def told(exe, home):
    """The environment `strata run` would give the program `exe`, built from a file alone: where the
    files of the kits it may use lie, for `env.file`."""
    kits = os.path.join(home, "kit")
    own = [f"kit/{k}={os.path.join(kits, k)}" for k in sorted(os.listdir(kits)) if os.path.isfile(os.path.join(kits, k, "strata.toml"))]
    return dict(os.environ, STRATA_FILES="|".join([exe, home, *own]))


def measure_programs(strata, runs):
    exes = {}
    home = os.path.abspath(strata.env["STRATA_HOME"])
    for name in BENCHES:
        exes[name] = os.path.join(OUT, f"program_{name}.exe")
        strata.build(os.path.join(strata.env["STRATA_HOME"], "examples", name + ".str"), exes[name])
    # In turn, so that what else the machine does falls on all alike.
    best = {}
    for _ in range(runs):
        for name, exe in exes.items():
            best[name] = min(best.get(name, float("inf")), run([exe], told(exe, home), ROOT)[1])
    table = {}
    for name in BENCHES:
        table[name + " ms"] = {"strata": round(best[name] * 1000, 1)}
        table[name + " code"] = {"strata": code_bytes(exes[name])}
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


def million_twin(folder, total, ending, functions=250):
    """`million_lines` in another language: the same functions of the same numbers in as many files, so that it
    gives the same answer. What to compile, the program's own file first."""
    random.seed(7)
    shutil.rmtree(folder, ignore_errors=True)
    os.makedirs(folder)
    modules = max(1, total // (functions * 20 + 270))
    files = []
    for m in range(modules):
        before = f"m{m - 1:04}"
        src = {"c": ["#include <stdint.h>"] + ([f"int64_t {before}_run(int64_t seed);"] if m else []) + ["", "typedef struct {", "    int64_t key;", "    double weight;", "    uint8_t tag;", "} Item;", ""],
               "rs": ([f"use crate::{before};"] if m else []) + ["", "struct Item {", "    key: i64,", "    weight: f64,", "    tag: u8,", "}", ""],
               "zig": ([f'const {before} = @import("{before}.zig");'] if m else []) + ["", "const Item = struct {", "    key: i64,", "    weight: f64,", "    tag: u8,", "};", ""]}[ending]
        for k in range(functions):
            a, b, c = random.randint(2, 97), random.randint(1, 50), random.randint(3, 30)
            more = (random.randint(0, k - 1), random.randint(0, k - 1)) if k >= 2 else None
            if ending == "c":
                src += [f"static int64_t f{k}(int64_t x, int64_t y) {{", f"    int64_t acc = x * {a} + y;", "    int64_t table[8] = {0};", "    for (int64_t i = 0; i < 8; i++) {",
                        f"        table[i] = (acc + i * {b}) & 1023;", "        acc = acc + table[i];", "    }", f"    Item item = {{acc, (double)y * {c}.5, (uint8_t)(x & 255)}};",
                        f"    if (item.key > {a * 100} && item.tag != {b}) {{", f"        acc = acc - item.key / {c};", f"    }} else if (item.weight > {a}.0) {{", "        acc = acc + (int64_t)item.weight;",
                        "    } else {", f"        acc = acc ^ {a * b};", "    }", f"    acc = acc + f{more[0]}(acc & 255, {b}) - f{more[1]}(y, acc & 63);" if more else f"    acc = acc + table[{k}];", "    return acc;", "}", ""]
            elif ending == "rs":
                src += [f"fn f{k}(x: i64, y: i64) -> i64 {{", f"    let mut acc: i64 = x * {a} + y;", "    let mut table: [i64; 8] = [0; 8];", "    for i in 0..8 {",
                        f"        table[i as usize] = acc.wrapping_add(i * {b}) & 1023;", "        acc = acc.wrapping_add(table[i as usize]);", "    }",
                        f"    let item = Item {{ key: acc, weight: (y as f64) * {c}.5, tag: (x & 255) as u8 }};", f"    if item.key > {a * 100} && item.tag != {b} {{", f"        acc = acc.wrapping_sub(item.key / {c});",
                        f"    }} else if item.weight > {a}.0 {{", "        acc = acc.wrapping_add(item.weight as i64);", "    } else {", f"        acc = acc ^ {a * b};", "    }",
                        f"    acc = acc.wrapping_add(f{more[0]}(acc & 255, {b})).wrapping_sub(f{more[1]}(y, acc & 63));" if more else f"    acc = acc.wrapping_add(table[{k}]);", "    acc", "}", ""]
            else:  # (`f32` is a type's name.)
                src += [f"fn g{k}(x: i64, y: i64) i64 {{", f"    var acc: i64 = x * {a} + y;", "    var table: [8]i64 = @splat(0);", "    for (0..8) |i| {",
                        f"        table[i] = (acc +% @as(i64, @intCast(i)) * {b}) & 1023;", "        acc = acc +% table[i];", "    }",
                        f"    const item: Item = .{{ .key = acc, .weight = @as(f64, @floatFromInt(y)) * {c}.5, .tag = @intCast(x & 255) }};", f"    if (item.key > {a * 100} and item.tag != {b}) {{",
                        f"        acc = acc -% @divTrunc(item.key, {c});", f"    }} else if (item.weight > {a}.0) {{", "        acc = acc +% @as(i64, @intFromFloat(item.weight));", "    } else {", f"        acc = acc ^ {a * b};", "    }",
                        f"    acc = acc +% g{more[0]}(acc & 255, {b}) -% g{more[1]}(y, acc & 63);" if more else f"    acc = acc +% table[{k}];", "    return acc;", "}", ""]
        name = f"m{m:04}"
        head, step, last = {
            "c": (f"int64_t {name}_run(int64_t seed) {{\n    int64_t t = seed;", lambda e: f"    t = t + {e};", "    return t;"),
            "rs": ("pub fn run(seed: i64) -> i64 {\n    let mut t: i64 = seed;", lambda e: f"    t = t.wrapping_add({e});", "    t"),
            "zig": ("pub fn run(seed: i64) i64 {\n    var t: i64 = seed;", lambda e: f"    t = t +% {e};", "    return t;"),
        }[ending]
        call = {"c": f"{before}_run(seed + 1)", "rs": f"{before}::run(seed.wrapping_add(1))", "zig": f"{before}.run(seed +% 1)"}[ending]
        src += [head] + ([step(call)] if m else []) + [step(f"{'g' if ending == 'zig' else 'f'}{k}(t & 4095, {k})") for k in range(functions)] + [last, "}", ""]
        files.append(os.path.join(folder, f"{name}.{ending}"))
        with open(files[-1], "w", newline="\n") as f:
            f.write("\n".join(src))
    top = f"m{modules - 1:04}"
    text = {
        "c": f'#include <stdint.h>\n#include <stdio.h>\n\nint64_t {top}_run(int64_t seed);\n\nint main(void) {{\n    printf("%lld\\n", {top}_run(1));\n    return 0;\n}}\n',
        "rs": "".join(f"mod m{m:04};\n" for m in range(modules)) + f'\nfn main() {{\n    println!("{{}}", {top}::run(1));\n}}\n',
        "zig": f'const std = @import("std");\nconst top = @import("{top}.zig");\n\npub fn main() void {{\n    std.debug.print("{{d}}\\n", .{{top.run(1)}});\n}}\n',
    }[ending]
    main = os.path.join(folder, f"main.{ending}")
    with open(main, "w", newline="\n") as f:
        f.write(text)
    return [main, *files]


class Job:
    """Processes run together, with what they start: how long they took, and the most memory all held at once.
    None may take more than `gigabytes` in all, or longer than `seconds`: past either they are stopped."""

    def __init__(self, gigabytes=20, seconds=1200):
        self.kernel = ctypes.windll.kernel32
        self.kernel.CreateJobObjectW.restype = self.kernel.OpenProcess.restype = ctypes.wintypes.HANDLE
        self.kernel.SetInformationJobObject.argtypes = [ctypes.wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, ctypes.wintypes.DWORD]
        self.kernel.QueryInformationJobObject.argtypes = [ctypes.wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, ctypes.wintypes.DWORD, ctypes.c_void_p]
        self.kernel.AssignProcessToJobObject.argtypes = [ctypes.wintypes.HANDLE, ctypes.wintypes.HANDLE]
        self.kernel.OpenProcess.argtypes = [ctypes.wintypes.DWORD, ctypes.wintypes.BOOL, ctypes.wintypes.DWORD]
        self.kernel.CloseHandle.argtypes = [ctypes.wintypes.HANDLE]
        self.kernel.TerminateJobObject.argtypes = [ctypes.wintypes.HANDLE, ctypes.wintypes.UINT]
        self.job = self.kernel.CreateJobObjectW(None, None)
        # JOBOBJECT_EXTENDED_LIMIT_INFORMATION: what it limits, and the job's memory.
        limits = (ctypes.c_uint64 * 18)()
        limits[2] = 0x200 | 0x2000
        limits[15] = gigabytes << 30
        if not self.kernel.SetInformationJobObject(self.job, 9, limits, ctypes.sizeof(limits)):
            sys.exit("cannot limit the memory of what is measured")
        self.seconds, self.peak = seconds, 0

    def held(self):
        ids = (ctypes.c_uint64 * 257)()
        self.kernel.QueryInformationJobObject(self.job, 3, ids, ctypes.sizeof(ids), None)
        total = 0
        for pid in ids[1:1 + (ids[0] >> 32)]:
            h = self.kernel.OpenProcess(0x1000, False, pid)
            if h:
                mem = ProcessMemoryCounters()
                mem.cb = ctypes.sizeof(mem)
                ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.wintypes.HANDLE(h), ctypes.byref(mem), mem.cb)
                total += mem.WorkingSetSize
                self.kernel.CloseHandle(h)
        self.peak = max(self.peak, total)

    def run(self, commands, cwd, together):
        """Each command, `together` at a time: the seconds all took, or None where one failed or was stopped."""
        start, waiting, going = time.perf_counter(), list(commands), []
        log = os.path.join(cwd, "said.txt")
        with open(log, "ab") as said:
            while waiting or going:
                while waiting and len(going) < together:
                    # Started asleep, so that all it starts is in the job as well.
                    p = subprocess.Popen(waiting.pop(0), stdout=said, stderr=said, cwd=cwd, creationflags=4)
                    self.kernel.AssignProcessToJobObject(self.job, ctypes.wintypes.HANDLE(int(p._handle)))
                    ctypes.windll.ntdll.NtResumeProcess(ctypes.wintypes.HANDLE(int(p._handle)))
                    going.append(p)
                self.held()
                time.sleep(0.01)
                if time.perf_counter() - start > self.seconds:
                    self.kernel.TerminateJobObject(self.job, 1)
                    print(f"  stopped after {self.seconds} s: {commands[0][0]}")
                    return None
                for p in [p for p in going if p.poll() is not None]:
                    going.remove(p)
                    if p.returncode != 0:
                        self.kernel.TerminateJobObject(self.job, 1)
                        print(f"  {commands[0][0]} failed ({p.returncode}): " + open(log, encoding="utf-8", errors="replace").read()[-600:])
                        return None
        return time.perf_counter() - start


def build_twin(ending, total, answer):
    """The program of `total` lines in another language: its rows, or None where it could not be made."""
    cc = LANGUAGES[ending][0]()
    if cc is None:
        return None
    folder = os.path.join(OUT, f"million_{ending}")
    main, *files = million_twin(folder, total, ending)
    exe, cpus = os.path.join(folder, "million.exe"), os.cpu_count()
    if ending == "rs":
        check = [[[cc, "--emit=metadata", *V3["rs"], main, "-o", os.path.join(folder, "million.rmeta")]]]
        build = [[[cc, "-C", "opt-level=3", *V3["rs"], main, "-o", exe]]]
    elif ending == "zig":
        same = ["build-exe", main, "-O", "ReleaseFast", "-target", "x86_64-windows", *V3["zig"], "--cache-dir", os.path.join(folder, "cache")]
        check, build = [[[cc, *same, "-fno-emit-bin"]]], [[[cc, *same, f"-femit-bin={exe}"]]]
    else:
        objects = [f[:-2] + ".obj" for f in (main, *files)]
        with open(os.path.join(folder, "objects.txt"), "w") as f:
            f.write("\n".join(o.replace("\\", "/") for o in objects))
        flags = [cc, "-O3", "-fwrapv", *V3["c"]]
        check = [[[*flags, "-fsyntax-only", f] for f in (main, *files)]]
        build = [[[*flags, "-c", f, "-o", o] for f, o in zip((main, *files), objects)], [[cc, "@" + os.path.join(folder, "objects.txt"), "-o", exe]]]
    out = {}
    for name, phases in (("check s", check), ("build s", build)):
        shutil.rmtree(os.path.join(folder, "cache"), ignore_errors=True)
        job, took = Job(), 0
        for phase in phases:
            t = job.run(phase, folder, cpus)
            if t is None:
                return out or None
            took += t
        out[name] = round(took, 2)
    out["build peak MB"] = round(job.peak / 1048576)
    out["code"] = code_bytes(exe)
    if run([exe])[0].split() != answer:
        sys.exit(f"the million lines give {run([exe])[0]} in {CALLED[ending]} and {answer} in Strata")
    return out


def measure_build(strata, runs):
    main = million_lines(os.path.join(OUT, "million"), 1000000)
    exe = os.path.join(OUT, "million.exe")
    checks = [strata.check(main) for _ in range(min(runs, 2))]
    builds = [strata.build(main, exe) for _ in range(min(runs, 2))]
    table = {
        "check s": {"strata": round(min(c[1] for c in checks), 2)},
        "build s": {"strata": round(min(b[1] for b in builds), 2)},
        "build peak MB": {"strata": round(min(b[2] for b in builds) / 1048576)},
        "code": {"strata": code_bytes(exe)},
    }
    answer = run([exe])[0].split()
    for ending in ("rs", "c", "zig"):
        for name, v in (build_twin(ending, 1000000, answer) or {}).items():
            table[name][CALLED[ending]] = v
    return table


GROUPS = {"kernels": (measure_kernels, 5), "layouts": (measure_layouts, 5), "std": (measure_std, 5), "math": (measure_math, 3), "size": (measure_size, 3), "programs": (measure_programs, 5),
          "build": (measure_build, 2)}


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
    references = list(dict.fromkeys(k for r in table.values() for k in r if k not in ("strata", "placed", "code")))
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


TABLE = os.path.join(ROOT, "docs", "benchmarks.md")
UNITS = {"kernels": "Milliseconds; nanoseconds a call or an item for `call_*`, `*_equal` and `find_1024`.",
         "layouts": "Nanoseconds a particle or a sphere. `by hand` is the processor's wide instructions; the other languages run the same loops, x86-64-v3.",
         "std": "Nanoseconds: an item for sorts, collections, numbers and lines, a KB of text for `utf8_*`, `split`, `words`, `replace` and `find_text`, a call or a value sent for the rest. Rust's maps are by its default hash, which a stranger cannot foresee.",
         "math": "Nanoseconds a call, the other languages' own functions beside them, x86-64-v3. `ucrtbase` is the C runtime's function of the same name. ~0: written in place as instructions, too small to measure.",
         "size": "Bytes of code (`.text`), and milliseconds to build. The other languages' are optimized builds with nothing kept from the last one but, for Zig, its library's own parts.",
         "programs": "Milliseconds to run, best of five, and bytes of code (`.text`). `camera_bench` and `anim_bench` are other programs after 1.10.0, whose kits were made anew: their rows do not go on from there.",
         "build": "A program of a million lines, the same functions in each language: seconds to check and to build from nothing, optimized, peak memory of all processes, bytes of code. C's files are compiled six at a time."}


def write_table(where):
    """docs/benchmarks.md: for each group, a column for each version of Strata and the other languages'
    columns from the newest. A version's is its last recording on this machine under its own name
    ("1.8.5", "1.8.5, mended"): one under another ("M393 after") is of work on the version to come,
    and stands for it only where there is no other."""
    kept = [json.loads(line) for line in open(RESULTS, encoding="utf-8")] if os.path.exists(RESULTS) else []
    kept = [r for r in kept if r["machine"] == where]
    out = ["# Benchmarks", "",
           "Strata beside itself, one version to a column, and beside other languages doing the same work. Written by",
           "`python -I tools/measure.py --table` from `tests/measure/results.jsonl`: record a version with",
           "`python -I tools/measure.py --record \"<version>\"`, then write this again. Each value is the best of",
           "several runs; how each is measured is said at the top of `tools/measure.py`.", "",
           f"Machine: {where}.", ""]
    for group in GROUPS:
        versions = {}
        for r in kept:
            if r["group"] == group:
                version = r["strata"].split()[-1]
                named = r["label"].split(",")[0].split()[0] == version
                if named or version not in versions or not versions[version][0]:
                    versions[version] = (named, r)
        versions = {v: r for v, (_, r) in versions.items()}
        if not versions:
            continue
        newest = list(versions.values())[-1]
        references = list(dict.fromkeys(k for v in newest["table"].values() for k in v if k not in ("strata", "placed", "code")))
        names = list(dict.fromkeys(n for r in versions.values() for n in r["table"]))
        out += [f"## {group}", "", UNITS[group], "",
                "| | " + " | ".join(versions) + "".join(f" | {ref}" for ref in references) + " |",
                "|---|" + "---:|" * (len(versions) + len(references))]
        for name in names:
            cells = [number(r["table"][name]["strata"]) if name in r["table"] else "" for r in versions.values()]
            cells = ["~0" if c and abs(float(c.replace(",", ""))) < 0.1 else c for c in cells]
            cells += [number(newest["table"].get(name, {}).get(ref, 0)) if newest["table"].get(name, {}).get(ref) else "" for ref in references]
            out.append(f"| {name} | " + " | ".join(cells) + " |")
        out.append("")
    with open(TABLE, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out))
    print(f"wrote {os.path.relpath(TABLE, ROOT)}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("groups", nargs="*", metavar="group", help=" ".join(GROUPS))
    ap.add_argument("--strata", default=os.path.join(ROOT, "target", "release", "strata.exe"), help="the compiler to measure")
    ap.add_argument("--home", default=ROOT, help="where its std and kit are")
    ap.add_argument("--runs", type=int, help="how many runs each value is the best of")
    ap.add_argument("--record", metavar="LABEL", help="keep the results, under this name")
    ap.add_argument("--table", action="store_true", help="write docs/benchmarks.md from the results kept, and measure nothing")
    a = ap.parse_args()
    if a.table:
        write_table(machine())
        return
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
