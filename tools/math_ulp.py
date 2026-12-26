"""How far std.math's results are from the exact ones, in units in the last place.

Builds a small Strata program from standard input (nothing is written to disk), runs it to get
each function's results on a fixed set of inputs, works out the exact values with Python's
`decimal` at 80 digits or more, and prints the worst error of each function, where it happens,
and how many results are not the nearest float (over 0.5 ulp) and how many are not one of the
two floats either side (1 ulp or more: not faithful).

    python -I tools/math_ulp.py                 # std.math
    python -I tools/math_ulp.py --crt           # and the C runtime (msvcrt.dll), for comparison
    python -I tools/math_ulp.py --time          # and how long a call takes
    python -I tools/math_ulp.py --count 20000   # more inputs per range (default 4000)

`--strata PATH` names the compiler (default: target_wip, then target); `--use MODULE` measures
another module with the same function names, imported from `--dir DIR`.
"""

import argparse
import math
import os
import struct
import subprocess
import sys
from decimal import Decimal, getcontext, localcontext

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# Each function: its name in Strata, its width, how many arguments, and the ranges its inputs
# are drawn from (each range gets --count inputs). A range of one argument is (lo, hi), drawn
# uniformly, or ("bits", emin, emax), any finite value of that width with an exponent from emin
# to emax, or ("positive", emin, emax), the same without the sign; a range of several arguments
# is a tuple of those, one for each, where "int" is a whole number from -60 to 60.
FUNCTIONS = [
    ("sin", 64, 1, [(-10.0, 10.0), (-1.0e6, 1.0e6), ("bits", -60, 1023)]),
    ("cos", 64, 1, [(-10.0, 10.0), (-1.0e6, 1.0e6), ("bits", -60, 1023)]),
    ("tan", 64, 1, [(-10.0, 10.0), (-1.0e6, 1.0e6), ("bits", -60, 1023)]),
    ("exp", 64, 1, [(-2.0, 2.0), (-745.0, 709.7), ("bits", -60, 11)]),
    ("ln", 64, 1, [(0.5, 1.5), (0.999, 1.001), ("positive", -1074, 1023)]),
    ("pow_f64", 64, 2, [((0.01, 50.0), (-80.0, 80.0)), ((0.5, 1.5), (-1000.0, 1000.0)), ((-10.0, -0.1), "int")]),
    ("sin_f32", 32, 1, [(-10.0, 10.0), (-1.0e5, 1.0e5)]),
    ("cos_f32", 32, 1, [(-10.0, 10.0), (-1.0e5, 1.0e5)]),
    ("tan_f32", 32, 1, [(-10.0, 10.0), (-1.0e5, 1.0e5)]),
    ("exp_f32", 32, 1, [(-2.0, 2.0), (-103.0, 88.7)]),
    ("ln_f32", 32, 1, [(0.5, 1.5), ("positive", -149, 127)]),
    ("pow_f32", 32, 2, [((0.01, 50.0), (-20.0, 20.0))]),
    ("atan", 64, 1, [(-2.0, 2.0), (-1.0e6, 1.0e6), ("bits", -60, 1023)]),
    ("atan2", 64, 2, [((-10.0, 10.0), (-10.0, 10.0)), ((-1.0e5, 1.0e5), (-1.0, 1.0)), (("bits", -500, 500), ("bits", -500, 500)), (("bits", -1074, 1023), ("bits", -1074, 1023))]),
    ("asin", 64, 1, [(-1.0, 1.0), (0.999, 1.0), ("bits", -60, -1)]),
    ("acos", 64, 1, [(-1.0, 1.0), (0.999, 1.0), (-1.0, -0.999)]),
    ("sinh", 64, 1, [(-2.0, 2.0), (-710.0, 710.0), ("bits", -60, 11)]),
    ("cosh", 64, 1, [(-2.0, 2.0), (-710.0, 710.0), ("bits", -60, 11)]),
    ("tanh", 64, 1, [(-2.0, 2.0), (-30.0, 30.0), ("bits", -60, 11)]),
    ("asinh", 64, 1, [(-10.0, 10.0), ("bits", -60, 1023)]),
    ("acosh", 64, 1, [(1.0, 1.5), (1.0, 1.0e6), ("positive", 0, 1023)]),
    ("atanh", 64, 1, [(-1.0, 1.0), (0.99, 1.0), ("bits", -60, -1)]),
    ("exp2", 64, 1, [(-2.0, 2.0), (-1074.0, 1023.0), ("bits", -60, 11)]),
    ("expm1", 64, 1, [(-1.0, 1.0), (-40.0, 709.0), ("bits", -60, 11)]),
    ("log2", 64, 1, [(0.5, 1.5), ("positive", -1074, 1023)]),
    ("log10", 64, 1, [(0.5, 1.5), ("positive", -1074, 1023)]),
    ("log1p", 64, 1, [(-0.5, 0.5), (-0.999, 1.0), ("positive", -60, 1023)]),
    ("cbrt", 64, 1, [(-10.0, 10.0), ("bits", -1074, 1023)]),
    ("hypot", 64, 2, [((-10.0, 10.0), (-10.0, 10.0)), (("bits", -1074, 1023), ("bits", -1074, 1023))]),
    ("fma", 64, 3, [((-10.0, 10.0), (-10.0, 10.0), (-10.0, 10.0)), (("bits", -500, 500), ("bits", -500, 500), ("bits", -1000, 1000)), (("bits", -540, -500), ("bits", -540, -500), ("bits", -1074, -1000))]),
    ("atan_f32", 32, 1, [(-10.0, 10.0), ("bits", -30, 127)]),
    ("atan2_f32", 32, 2, [((-10.0, 10.0), (-10.0, 10.0))]),
    ("asin_f32", 32, 1, [(-1.0, 1.0)]),
    ("acos_f32", 32, 1, [(-1.0, 1.0)]),
    ("sinh_f32", 32, 1, [(-10.0, 10.0), (-89.0, 89.0)]),
    ("cosh_f32", 32, 1, [(-10.0, 10.0), (-89.0, 89.0)]),
    ("tanh_f32", 32, 1, [(-10.0, 10.0)]),
    ("asinh_f32", 32, 1, [(-10.0, 10.0), ("bits", -30, 127)]),
    ("acosh_f32", 32, 1, [(1.0, 1.5), ("positive", 0, 127)]),
    ("atanh_f32", 32, 1, [(-1.0, 1.0), (0.99, 1.0)]),
    ("exp2_f32", 32, 1, [(-149.0, 127.0)]),
    ("expm1_f32", 32, 1, [(-1.0, 1.0)]),
    ("log2_f32", 32, 1, [("positive", -149, 127)]),
    ("log10_f32", 32, 1, [("positive", -149, 127)]),
    ("log1p_f32", 32, 1, [(-0.5, 0.5)]),
    ("cbrt_f32", 32, 1, [("bits", -149, 127)]),
    ("hypot_f32", 32, 2, [((-10.0, 10.0), (-10.0, 10.0))]),
    ("fast_atan", 64, 1, [(-2.0, 2.0), ("bits", -60, 1023)]),
    ("fma_f32", 32, 3, [((-10.0, 10.0), (-10.0, 10.0), (-10.0, 10.0)), (("bits", -60, 60), ("bits", -60, 60), ("bits", -120, 120))]),
]

CRT = {"sin": "sin", "cos": "cos", "tan": "tan", "exp": "exp", "ln": "log", "pow_f64": "pow",
       "atan": "atan", "atan2": "atan2", "asin": "asin", "acos": "acos", "sinh": "sinh",
       "cosh": "cosh", "tanh": "tanh", "log10": "log10", "hypot": "_hypot"}
CRT_ARGS = {"pow": 2, "atan2": 2, "_hypot": 2}


def callee(name):
    """The function a row measures: one name for `f32` and `f64` alike, the
    row's label saying which."""
    return {"pow_f64": "pow", "pow_f32": "pow"}.get(name, name[:-4] if name.endswith("_f32") else name)


class Rand:
    """splitmix64: the same inputs on every run."""

    def __init__(self, seed):
        self.s = seed

    def word(self):
        self.s = (self.s + 0x9E3779B97F4A7C15) & 0xFFFFFFFFFFFFFFFF
        z = self.s
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & 0xFFFFFFFFFFFFFFFF
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & 0xFFFFFFFFFFFFFFFF
        return z ^ (z >> 31)

    def uniform(self, lo, hi):
        return lo + (hi - lo) * ((self.word() >> 11) / 2.0 ** 53)

    def bits(self, width, emin, emax):
        w = self.word()
        e = emin + w % (emax - emin + 1)
        frac = (w >> 11) / 2.0 ** 53
        x = math.ldexp(1.0 + frac, e) if e >= (-1022 if width == 64 else -126) else math.ldexp(frac, e)
        return -x if w & 1 else x


def draw(r, spec, width):
    if spec == "int":
        return float(int(r.uniform(-60.0, 60.0)))
    if spec[0] in ("bits", "positive"):
        x = r.bits(width, spec[1], spec[2])
        return to_width(abs(x) if spec[0] == "positive" else x, width)
    return to_width(r.uniform(spec[0], spec[1]), width)


def to_width(x, width):
    return x if width == 64 else struct.unpack("<f", struct.pack("<f", x))[0]


def inputs(count):
    r = Rand(353)
    out = {}
    for name, width, args, ranges in FUNCTIONS:
        xs = []
        for rng in ranges:
            for _ in range(count):
                specs = (rng,) if args == 1 else rng
                xs.append(tuple(draw(r, spec, width) for spec in specs))
        out[name] = xs
    return out


def hexbits(x, width):
    if width == 64:
        return "0x%016X" % struct.unpack("<Q", struct.pack("<d", x))[0]
    return "0x%08X" % struct.unpack("<I", struct.pack("<f", x))[0]


def program(module, ins, crt):
    """A Strata program that reads nothing and prints `name result-bits` for every input."""
    lines = ["use std.io", "use std.fmt", "use std.mem", "use std.math as m"]
    if module != "std.math":
        lines.insert(0, f"use {module}")
    if crt:
        for c in sorted(set(CRT.values())):
            params = ", ".join(f"a{i}: f64" for i in range(CRT_ARGS.get(c, 1)))
            lines.append(f'extern "msvcrt.dll" fn {c}({params}) -> f64')
    alias = "m" if module == "std.math" else module.split(".")[-1]
    # The inputs, as read-only data.
    for name, width, args, _ in FUNCTIONS:
        ty = "u64" if width == 64 else "u32"
        lines.append(f"let {name.upper()}_IN: [{len(ins[name]) * args}]{ty} = [")
        for tup in ins[name]:
            lines.append("    " + ", ".join(hexbits(v, width) for v in tup) + ",")
        lines.append("]")
    lines.append("fn main() {")
    lines.append("    var arena = mem.Arena.pages(1 << 26)")
    lines.append("    var sb = fmt.StringBuilder.new(&arena)")
    for name, width, args, _ in FUNCTIONS:
        xs = ins[name]
        conv = "m.f64_from_bits" if width == 64 else "m.f32_from_bits"
        back = "m.f64_to_bits" if width == 64 else "m.f32_to_bits"
        targets = [(name, f"{alias}.{callee(name)}")]
        if crt and name in CRT:
            targets.append(("crt_" + name, CRT[name]))
        for label, fn in targets:
            lines.append(f"    loop i in 0..{len(xs)} {{")
            call = ", ".join(f"{conv}({name.upper()}_IN[i * {args} + {k}])" for k in range(args))
            lines.append(f"        sb.push_hex({back}({fn}({call})) as u64)")
            lines.append("        sb.push_byte(10)")
            lines.append("    }")
            lines.append(f'    sb.push_str("end {label}\\n")')
    lines.append("    io.print(sb.as_str())")
    lines.append("}")
    return "\n".join(lines) + "\n"


# ------------------------------------------------------------------ exact values

def pi_digits(digits):
    with localcontext() as ctx:
        ctx.prec = digits + 10

        def atan_inv(n):
            n2 = n * n
            term = Decimal(1) / n
            total = term
            k = 1
            eps = Decimal(10) ** -(digits + 5)
            while True:
                term /= n2
                t = term / (2 * k + 1)
                if t < eps:
                    break
                total += -t if k & 1 else t
                k += 1
            return total

        return +(16 * atan_inv(5) - 4 * atan_inv(239))


PI = None


def d_atan(x):
    """atan to the context's precision, by halving the argument and a series."""
    if x < 0:
        return -d_atan(-x)
    if x > 1:
        return PI / 2 - d_atan(1 / x)
    k = 0
    while x > Decimal("0.001"):
        x = x / (1 + (1 + x * x).sqrt())
        k += 1
    s, term, x2, n = x, x, x * x, 1
    eps = Decimal(10) ** -(getcontext().prec + 5)
    while True:
        term *= -x2
        n += 2
        t = term / n
        if abs(t) < eps:
            break
        s += t
    return s * (2 ** k)


def exact(name, args):
    global PI
    if PI is None:
        PI = pi_digits(420)
    base = name.replace("_f32", "").replace("_f64", "").replace("fast_", "")
    x = Decimal(args[0])
    if base == "fma":
        from fractions import Fraction
        v = Fraction(args[0]) * Fraction(args[1]) + Fraction(args[2])
        with localcontext() as ctx:
            ctx.prec = 400
            return Decimal(v.numerator) / Decimal(v.denominator)
    if base in ("atan", "atan2", "asin", "acos", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh",
                "exp2", "expm1", "log2", "log10", "log1p", "cbrt", "hypot"):
        with localcontext() as ctx:
            ctx.prec = 130
            if base == "atan":
                return d_atan(x)
            if base == "atan2":
                y, xx = x, Decimal(args[1])
                if xx == 0:
                    return PI / 2 if y > 0 else -PI / 2
                if xx > 0:
                    return d_atan(y / xx)
                a = d_atan(y / xx)
                return a + PI if y > 0 or (y == 0 and math.copysign(1.0, args[0]) > 0) else a - PI
            if base == "asin":
                return PI / 2 if x == 1 else -PI / 2 if x == -1 else d_atan(x / (1 - x * x).sqrt())
            if base == "acos":
                return PI / 2 - (PI / 2 if x == 1 else -PI / 2 if x == -1 else d_atan(x / (1 - x * x).sqrt()))
            if base in ("sinh", "cosh", "tanh"):
                if abs(x) > 800:
                    big = Decimal(10) ** 400
                    return (big if base != "tanh" else Decimal(1)) * (1 if x > 0 or base == "cosh" else -1)
                e = x.exp()
                f = 1 / e
                return (e - f) / 2 if base == "sinh" else (e + f) / 2 if base == "cosh" else (e - f) / (e + f)
            if base == "asinh":
                v = (abs(x) + (x * x + 1).sqrt()).ln()
                return v if x >= 0 else -v
            if base == "acosh":
                return (x + (x * x - 1).sqrt()).ln()
            if base == "atanh":
                return ((1 + x) / (1 - x)).ln() / 2
            if base == "exp2":
                return (x * Decimal(2).ln()).exp()
            if base == "expm1":
                return x.exp() - 1
            if base == "log2":
                return x.ln() / Decimal(2).ln()
            if base == "log10":
                return x.log10()
            if base == "log1p":
                return (1 + x).ln()
            if base == "cbrt":
                v = (abs(x).ln() / 3).exp()
                return v if x >= 0 else -v
            if base == "hypot":
                y = Decimal(args[1])
                return (x * x + y * y).sqrt()
    if base in ("sin", "cos", "tan"):
        if PI is None:
            PI = pi_digits(420)
        with localcontext() as ctx:
            ctx.prec = 420
            twopi = 2 * PI
            r = x - twopi * (x / twopi).to_integral_value(rounding="ROUND_FLOOR")
            ctx.prec = 90
            r = +r
            s, c, term, k = Decimal(0), Decimal(0), Decimal(1), 0
            eps = Decimal(10) ** -85
            # Taylor series for both, together.
            while True:
                if k % 2 == 0:
                    c += term if k % 4 == 0 else -term
                else:
                    s += term if k % 4 == 1 else -term
                k += 1
                term = term * r / k
                if abs(term) < eps and k > 4:
                    break
            return s if base == "sin" else c if base == "cos" else s / c
    with localcontext() as ctx:
        ctx.prec = 90
        if base == "exp":
            return x.exp()
        if base == "ln":
            return x.ln()
        y = Decimal(args[1])
        if x < 0:
            v = (-x) ** y
            return -v if int(y) % 2 else v
        return x ** y


def ulp_error(got, exact_value, width):
    mant, emin, emax = (52, -1022, 1023) if width == 64 else (23, -126, 127)
    biggest = Decimal(2) ** (emax + 1)
    if math.isnan(got):
        return math.inf
    if abs(exact_value) >= biggest:
        return 0.0 if math.isinf(got) and (got > 0) == (exact_value > 0) else math.inf
    if math.isinf(got):
        return math.inf
    if exact_value == 0:
        return 0.0 if got == 0 else math.inf
    e = math.frexp(float(abs(exact_value)))[1] - 1 if abs(exact_value) > Decimal("1e-320") else emin
    e = max(e, emin)
    return float(abs(Decimal(got) - exact_value) / (Decimal(2) ** (e - mant)))


def parse_value(word, width):
    w = int(word, 16)
    if width == 64:
        return struct.unpack("<d", struct.pack("<Q", w))[0]
    return struct.unpack("<f", struct.pack("<I", w))[0]


def run(strata, src, cwd):
    r = subprocess.run([strata, "run", "-"], input=src, cwd=cwd, capture_output=True, encoding="utf-8", errors="replace")
    if r.returncode != 0:
        sys.exit(f"the program did not run:\n{r.stderr[:2000]}")
    return r.stdout


def time_program(module, alias, crt):
    lines = [f"use {module}", "use std.io", "use std.time"]
    if crt:
        for c in sorted(set(CRT.values())):
            params = ", ".join(f"a{i}: f64" for i in range(CRT_ARGS.get(c, 1)))
            lines.append(f'extern "msvcrt.dll" fn {c}({params}) -> f64')
    lines += ["let N: i64 = 2000000", "fn report(name: str, ns: i64, sink: f64) {",
              "    io.print(name)", '    io.print(" ")', "    io.println_i64(ns / N)",
              '    if sink == 12345.678 { io.println("!") }', "}", "fn main() {",
              "    var sink = 0.0", "    var t = time.Stopwatch.start()"]
    starts = {"ln": "0.5", "log2": "0.5", "log10": "0.5", "acosh": "1.1", "pow": "1.1", "fast_ln": "0.5", "fast_pow": "1.1"}
    # 2,000,000 steps from 0.1 end at 2.7, and these are of numbers up to 1.
    steps = {"asin": "0.0000004", "acos": "0.0000004", "atanh": "0.0000004"}
    extra = {2: ", 0.75", 3: ", 0.75, 0.5"}
    for name, width, args, _ in FUNCTIONS:
        base = callee(name)
        targets = [(name, f"{alias}.{base}")]
        if crt and name in CRT:
            targets.append(("crt_" + name, CRT[name]))
        for label, fn in targets:
            t32 = width == 32 and not label.startswith("crt_")
            ty = "f32" if t32 else "f64"
            v = "v_" + label
            start_at, step = starts.get(base, "0.1"), steps.get(base, "0.0000013")
            more = extra.get(args, "").replace("0.75", "0.75" if not t32 else "0.75 as f32").replace("0.5", "0.5" if not t32 else "0.5 as f32")
            if args == 2 and base in ("pow", "fast_pow"):
                more = ", 2.5" if not t32 else ", 2.5 as f32"
            lines += ["    t.reset()", f"    var {v}: {ty} = {start_at}",
                      f"    loop i in 0..N {{ sink = sink + ({fn}({v}{more}) as f64); {v} = {v} + {step} }}",
                      f'    report("{label}", t.elapsed_ns(), sink)']
    lines.append("}")
    return "\n".join(lines) + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--strata")
    ap.add_argument("--use", default="std.math")
    ap.add_argument("--dir", default=ROOT)
    ap.add_argument("--count", type=int, default=4000)
    ap.add_argument("--crt", action="store_true")
    ap.add_argument("--time", action="store_true")
    ap.add_argument("--only", help="the functions to measure, separated by commas")
    a = ap.parse_args()
    strata = a.strata
    if strata is None:
        for d in ("target_wip", "target"):
            p = os.path.join(ROOT, d, "release", "strata.exe")
            if os.path.exists(p):
                strata = p
                break
    global FUNCTIONS
    if a.only:
        keep = a.only.split(",")
        if unknown := set(keep) - {f[0] for f in FUNCTIONS}:
            ap.error(f"no function {', '.join(sorted(unknown))}: {', '.join(f[0] for f in FUNCTIONS)}")
        FUNCTIONS = [f for f in FUNCTIONS if f[0] in keep]
    ins = inputs(a.count)
    out = run(strata, program(a.use, ins, a.crt), a.dir)
    results, cur = {}, []
    for line in out.splitlines():
        if line.startswith("end "):
            results[line[4:]] = cur
            cur = []
        elif line:
            cur.append(line)
    print(f"{'function':14} {'worst':>9}  {'over 0.5':>9} {'1 or more':>9}  at")
    for name, width, args, _ in FUNCTIONS:
        labels = [name] + (["crt_" + name] if a.crt and name in CRT else [])
        for label in labels:
            worst, at, over, unfaithful = 0.0, None, 0, 0
            for tup, word in zip(ins[name], results[label]):
                got = parse_value("0x" + word.lower().replace("0x", ""), width)
                ex = exact(name, tup)
                if name.startswith("pow") and math.isnan(got) and tup[0] < 0 and tup[1] != int(tup[1]):
                    continue
                u = ulp_error(got, ex, width)
                if u > 0.5:
                    over += 1
                if u >= 1.0:
                    unfaithful += 1
                if u > worst:
                    worst, at = u, tup
            print(f"{label:14} {worst:9.3f}  {over:9} {unfaithful:9}  {at}")
    if a.time:
        alias = "math" if a.use == "std.math" else a.use.split(".")[-1]
        print(run(strata, time_program(a.use, alias, a.crt), a.dir), end="")


if __name__ == "__main__":
    main()
