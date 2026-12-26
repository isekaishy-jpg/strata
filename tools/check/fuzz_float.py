"""Differential fuzzer for f32/f64 arithmetic, compared bit for bit with Python: NaN, the infinities
and both zeros among the numbers, choices short enough to be made with no branch, and the functions of
`std.math` the processor has instructions for, and arithmetic on arrays."""
import math
import random
import struct
from fractions import Fraction
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import fuzz  # noqa: E402


def r32(x):
    try:
        return struct.unpack('f', struct.pack('f', x))[0]
    except OverflowError:
        return math.copysign(math.inf, x)


def rnd(x, t):
    return r32(x) if t == 'f32' else x


def bits(x, t):
    if t == 'f32':
        return struct.unpack('<I', struct.pack('<f', x))[0]
    return struct.unpack('<q', struct.pack('<d', x))[0]


CONSTS = ['0.1', '1.5', '3.0', '0.2', '1e10', '2.5e-3', '7.0', '1e30', '0.333']


COMPARE = {'<': lambda p, q: p < q, '<=': lambda p, q: p <= q, '>': lambda p, q: p > q,
           '>=': lambda p, q: p >= q, '==': lambda p, q: p == q, '!=': lambda p, q: p != q}


ARITHMETIC = {'+': lambda p, q: worked(lambda x, y: x + y, p, q), '-': lambda p, q: worked(lambda x, y: x - y, p, q), '*': lambda p, q: worked(lambda x, y: x * y, p, q)}


def whole(x, how):
    """`x` to a whole number: an infinity, a NaN and a zero are themselves, and a sign stays."""
    if x != x or math.isinf(x) or x == 0.0:
        return x
    y = {'floor': math.floor, 'ceil': math.ceil, 'trunc': math.trunc, 'round_even': round,
         'round': lambda v: math.copysign(math.floor(Fraction(abs(v)) + Fraction(1, 2)), v)}[how](x)
    return math.copysign(float(abs(y)), x) if y == 0 or how == 'round' else float(y)


def worked(f, *xs):
    """`f` of numbers, or the first of them that is a NaN, as SPEC.md has it: Python's own arithmetic may give another."""
    return next((x for x in xs if x != x), None) or f(*xs)


def fused(a, b, c):
    """a * b + c with one rounding, of `f64`s."""
    if not all(map(math.isfinite, (a, b, c))) or a == 0.0 or b == 0.0:
        return c if math.isinf(c) and math.isfinite(a) and math.isfinite(b) else a * b + c
    exact = Fraction(a) * Fraction(b) + Fraction(c)
    if exact == 0:
        return a * b + c if a * b != 0.0 else c
    try:
        return float(exact)
    except OverflowError:
        return math.inf if exact > 0 else -math.inf


class Gen:
    def __init__(self, rng, ptypes):
        self.rng, self.ptypes = rng, ptypes

    def expr(self, t, d):
        r = self.rng
        if d <= 0 or r.random() < 0.25:
            k = r.random()
            if k < 0.45:
                i = r.randrange(len(self.ptypes))
                pt = self.ptypes[i]
                if pt == t:
                    return f'p{i}', lambda env, i=i: env[i]
                if pt in ('f32', 'f64'):
                    return f'(p{i} as {t})', lambda env, i=i: rnd(env[i], t)
                return f'(p{i} as {t})', lambda env, i=i: rnd(float(env[i]), t)
            c = r.choice(CONSTS)
            return f'({c} as {t})', lambda env, c=c: rnd(float(c), t)
        op = r.choice(['+', '-', '*', '/', '+', '*', 'cast', 'if', 'pick', 'neg', 'of one', 'of one', 'sign', 'fused', 'arrays'])
        if op == 'neg':
            a, fa = self.expr(t, d - 1)
            return f'(-{a})', lambda env: -fa(env)
        # One name for f32 and f64: an f32's argument says it is one.
        of = (lambda e: f'({e} as f32)') if t == 'f32' else (lambda e: e)
        if op == 'of one':
            a, fa = self.expr(t, d - 1)
            how = r.choice(['floor', 'ceil', 'trunc', 'round', 'round_even', 'abs', 'sqrt'])
            if how == 'abs':
                return f'math.abs({of(a)})', lambda env: abs(fa(env))
            if how == 'sqrt':
                return f'math.sqrt(math.abs({of(a)}))', lambda env: rnd(math.sqrt(abs(fa(env))), t)
            return f'math.{how}({of(a)})', lambda env: whole(fa(env), how)
        if op == 'sign':
            (a, fa), (b, fb) = self.expr(t, d - 1), self.expr(t, d - 1)

            def signed(env):
                x, y = fa(env), fb(env)
                return math.copysign(x, y)
            return f'math.copysign({of(a)}, {b})', signed
        if op == 'arrays':
            # One element of arithmetic on arrays, a number perhaps standing for one of them.
            n = r.choice([2, 3, 4, 8])
            at, how = r.randrange(n), r.choice('+-*')
            f = ARITHMETIC[how]
            (a, fa), (b, fb), (c, fc) = self.expr(t, d - 1), self.expr(t, d - 1), self.expr(t, 0)
            one = r.random() < 0.3
            first = '[' + ', '.join(a if i == at else c for i in range(n)) + ']'
            second = b if one else '[' + ', '.join(b if i == at else c for i in range(n)) + ']'
            pick = '.' + r.choice(['xyzw', 'rgba'])[at] if n <= 4 else f'[{at}]'
            return f'({first} {how} {second}){pick}', lambda env: rnd(f(fa(env), fb(env)), t)
        if op == 'fused':
            (a, fa), (b, fb), (c, fc) = (self.expr('f64', d - 1) for _ in range(3))
            return f'(math.fma({a}, {b}, {c}) as {t})', lambda env: rnd(worked(fused, fa(env), fb(env), fc(env)), t)
        if op == 'pick':
            # Of two numbers, each compared and each perhaps the answer: the lesser and the greater
            # among them.
            two = [self.expr(t, 0), self.expr(t, 0)]
            (x, fx), (y, fy) = two
            cmp, (a, fa), (b, fb) = r.choice(list(COMPARE)), r.choice(two), r.choice(two)
            return f'(if {x} {cmp} {y} {{ {a} }} else {{ {b} }})', lambda env: fa(env) if COMPARE[cmp](fx(env), fy(env)) else fb(env)
        if op == 'cast':
            t2 = 'f64' if t == 'f32' else 'f32'
            a, fa = self.expr(t2, d - 1)
            return f'({a} as {t})', lambda env: rnd(fa(env), t)
        if op == 'if':
            a, fa = self.expr(t, d - 1)
            b, fb = self.expr(t, d - 1)
            x, fx = self.expr(t, d - 2)
            y, fy = self.expr(t, d - 2)
            cmp = r.choice(['<', '<=', '>', '>=', '==', '!='])
            f = COMPARE[cmp]
            return f'(if {x} {cmp} {y} {{ {a} }} else {{ {b} }})', lambda env: fa(env) if f(fx(env), fy(env)) else fb(env)
        a, fa = self.expr(t, d - 1)
        b, fb = self.expr(t, d - 1)
        if op == '/':
            # a divisor that is never zero: b*b + 1
            def div(env, fa=fa, fb=fb):
                y = fb(env)
                den = rnd(rnd(y * y, t) + 1.0, t)
                return rnd(worked(lambda x, y: x / y, fa(env), den), t)
            return f'({a} / ({b} * {b} + (1.0 as {t})))', div
        f = ARITHMETIC[op]
        def bin(env, fa=fa, fb=fb, f=f):
            x, y = fa(env), fb(env)
            try:
                return rnd(f(x, y), t)
            except OverflowError:
                return math.inf
        return f'({a} {op} {b})', bin


def statements(g, t, rng):
    """A body of statements: a total, and `if`s that add to it, take from it or replace it."""
    first, ffirst = g.expr(t, 1)
    lines, steps = [f'    var s = {first}', '    var n = 0'], []
    for _ in range(rng.randint(1, 5)):
        (x, fx), (y, fy), (z, fz) = g.expr(t, 1), g.expr(t, 0), g.expr(t, rng.randint(0, 1))
        if rng.random() < 0.3:
            x, fx = 's', lambda env: env['s']
        cmp, how = rng.choice(list(COMPARE)), rng.choice(['+', '-', '=', '=', 'n'])
        if how == 'n':
            lines.append(f'    if {x} {cmp} {y} {{ n += 3 }} else {{ n -= 1 }}')
        elif how == '=':
            lines.append(f'    if {x} {cmp} {y} {{ s = {z} }}')
        else:
            lines.append(f'    if {x} {cmp} {y} {{ s = s {how} {z} }}')
        steps.append((cmp, how, fx, fy, fz))
    def run(env):
        env = dict(enumerate(env))
        env['s'], n = ffirst(env), 0
        for cmp, how, fx, fy, fz in steps:
            holds = COMPARE[cmp](fx(env), fy(env))
            if how == 'n':
                n += 3 if holds else -1
            elif holds:
                env['s'] = fz(env) if how == '=' else rnd(ARITHMETIC[how](env['s'], fz(env)), t)
        return rnd(env['s'] + rnd(float(n), t), t)
    return '\n'.join(lines + [f'    return s + (n as {t})']), run


def program(rng):
    fns, mains, expect, globals_ = [], [], [], []
    for k in range(rng.randint(2, 4)):
        ptypes = [rng.choice(['f32', 'f64', 'i32', 'i64', 'u64']) for _ in range(3)]
        rt = rng.choice(['f32', 'f64'])
        g = Gen(rng, ptypes)
        if rng.random() < 0.4:
            body, fn = statements(g, rt, rng)
        else:
            body, fn = g.expr(rt, rng.randint(2, 5))
            body = f'    return {body}'
        params = ', '.join(f'p{i}: {t}' for i, t in enumerate(ptypes))
        fns.append(f'fn f{k}({params}) -> {rt} {{\n{body}\n}}')
        rows = []
        for _ in range(rng.randint(3, 6)):
            row = []
            for t in ptypes:
                if t in ('f32', 'f64'):
                    v = rng.choice([0.0, -0.0, 1.0, -2.5, 0.1, 1e20, -1e-20, 123.456, 3.4e38, math.nan, math.inf, -math.inf, rng.uniform(-1e6, 1e6)])
                    row.append(rnd(v, t))
                elif t == 'i32':
                    row.append(rng.choice([0, -1, 2147483647, -2147483648, rng.randint(-10**9, 10**9)]))
                elif t == 'i64':
                    row.append(rng.choice([0, -1, 2**63 - 1, -2**63, 2**53 + 1, rng.randint(-10**18, 10**18)]))
                else:
                    row.append(rng.choice([0, 2**64 - 1, 2**63, 2**53 + 1, rng.randint(0, 2**64 - 1)]))
            rows.append(row)
        for j, t in enumerate(ptypes):
            if t in ('f32', 'f64'):
                vals = ', '.join(str(bits(row[j], 'f64') if t == 'f64' else bits(row[j], 'f32')) for row in rows)
                globals_.append(f'var B{k}_{j}: [{len(rows)}]i64 = [{vals}]')
            else:
                vals = ', '.join(str(struct.unpack('<q', struct.pack('<Q', row[j] & (2**64 - 1)))[0]) for row in rows)
                globals_.append(f'var B{k}_{j}: [{len(rows)}]i64 = [{vals}]')
        args = []
        for j, t in enumerate(ptypes):
            if t == 'f64':
                args.append(f'from64(B{k}_{j}[i])')
            elif t == 'f32':
                args.append(f'from32(B{k}_{j}[i])')
            else:
                args.append(f'(B{k}_{j}[i] as {t})')
        out = 'bits64' if rt == 'f64' else 'bits32'
        mains.append(f'    loop i in 0..{len(rows)} {{ io.println_i64({out}(f{k}({", ".join(args)}))) }}')
        for row in rows:
            v = fn(row)
            expect.append((v, rt))
        # The first two again, worked out when compiling.
        for row in rows[:2]:
            fixed = []
            for v, t in zip(row, ptypes):
                if t in ('f32', 'f64'):
                    fixed.append(f'from{t[1:]}({bits(v, t)})')
                else:
                    fixed.append(f'({struct.unpack("<q", struct.pack("<Q", v & (2**64 - 1)))[0]}) as {t}')
            mains.append(f'    io.println_i64(${out}(f{k}({", ".join(fixed)})))')
        expect += expect[-len(rows):][:2]
    helpers = '''fn bits64(x: f64) -> i64 {
    var v = x
    return (&v as *i64).*
}

fn bits32(x: f32) -> i64 {
    var v = x
    return ((&v as *u32).*) as i64
}

fn from64(b: i64) -> f64 {
    var v = b
    return (&v as *f64).*
}

fn from32(b: i64) -> f32 {
    var v = b as u32
    return (&v as *f32).*
}'''
    src = 'use std.io\nuse std.math\n\n' + '\n'.join(globals_) + '\n\n' + helpers + '\n\n' + '\n\n'.join(fns) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
    return src, expect


def compare(stdout, rc, stderr, expected):
    got = stdout.split()
    if rc != 0 or len(got) != len(expected):
        return f'rc={rc} lines {len(got)} want {len(expected)} {stderr[:200]}'
    for line, (v, t) in enumerate(expected):
        g = int(got[line])
        if math.isnan(v):
            is_nan = ((g >> 23) & 0xFF == 0xFF and g & 0x7FFFFF) if t == 'f32' else ((g >> 52) & 0x7FF == 0x7FF and g & ((1 << 52) - 1))
            if not is_nan:
                return f'line {line}: got {g} want NaN'
            if (g >> (31 if t == 'f32' else 63)) & 1 != (math.copysign(1.0, v) < 0):
                return f'line {line} ({t}): a NaN of the other sign: {g}'
        elif g != bits(v, t):
            return f'line {line} ({t}): got {g} want {bits(v, t)} ({v!r})'
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=400)
    ap.add_argument('--seed', type=int, default=5004)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('f', a.strata, a.out, a.count, a.seed, lambda rng, it: program(rng), compare) else 0)


if __name__ == '__main__':
    main()
