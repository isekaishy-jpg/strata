"""Differential fuzzer for integer arithmetic: random typed expressions, checked against Python."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

TYPES = {'i8': (8, True), 'i16': (16, True), 'i32': (32, True), 'i64': (64, True),
         'u8': (8, False), 'u16': (16, False), 'u32': (32, False), 'u64': (64, False)}


def wrap(v, t):
    bits, signed = TYPES[t]
    v &= (1 << bits) - 1
    if signed and v >= 1 << (bits - 1):
        v -= 1 << bits
    return v


def as_i64(v):
    return wrap(v, 'i64')


class Gen:
    def __init__(self, rng, ptypes):
        self.rng = rng
        self.ptypes = ptypes

    def lit(self, t):
        bits, signed = TYPES[t]
        r = self.rng
        top = (1 << (bits - 1)) - 1 if signed else (1 << bits) - 1
        v = r.choice([0, 1, 2, 3, 7, top, top // 2, r.randint(0, top), r.randint(0, 255) % (top + 1)])
        if v > (1 << 63) - 1:
            # written as the complement of a value an i64 holds
            c = (1 << 64) - 1 - v
            return f'(~({c} as u64))', v
        text = hex(v) if r.random() < 0.3 else str(v)
        return text, v

    def expr(self, t, depth):
        r = self.rng
        bits, signed = TYPES[t]
        if depth <= 0 or r.random() < 0.2:
            if r.random() < 0.55:
                k = r.randrange(len(self.ptypes))
                pt = self.ptypes[k]
                if pt == t:
                    return f'p{k}', lambda env, k=k: env[k]
                return f'(p{k} as {t})', lambda env, k=k: wrap(env[k], t)
            text, v = self.lit(t)
            if r.random() < 0.5:
                # a typed local constant, so the literal's type is fixed
                return f'({text} as {t})', lambda env, v=v: wrap(v, t)
            return f'({text} as {t})', lambda env, v=v: wrap(v, t)
        kind = r.choice(['bin', 'bin', 'bin', 'shift', 'div', 'neg', 'not', 'cast', 'if', 'match'])
        if kind == 'bin':
            op = r.choice(['+%', '-%', '*%', '&', '|', '^'])
            a, fa = self.expr(t, depth - 1)
            b, fb = self.expr(t, depth - 1)
            f = {'+%': lambda x, y: x + y, '-%': lambda x, y: x - y, '*%': lambda x, y: x * y,
                 '&': lambda x, y: x & y, '|': lambda x, y: x | y, '^': lambda x, y: x ^ y}[op]
            return f'({a} {op} {b})', lambda env: wrap(f(fa(env), fb(env)), t)
        if kind == 'shift':
            op = r.choice(['<<', '>>'])
            a, fa = self.expr(t, depth - 1)
            c = r.randrange(bits)
            if op == '<<':
                return f'({a} << {c})', lambda env: wrap(fa(env) << c, t)
            # `>>` is arithmetic on a signed value, logical on an unsigned one; Python's >> on
            # the wrapped value gives exactly that.
            return f'({a} >> {c})', lambda env: wrap(fa(env) >> c, t)
        if kind == 'div':
            op = r.choice(['/', '%'])
            a, fa = self.expr(t, depth - 1)
            b, fb = self.expr(t, depth - 1)
            mask = r.choice([1, 3, 15, 63])
            def div(env, fa=fa, fb=fb, op=op, mask=mask):
                x = fa(env)
                y = (fb(env) & mask) | 1
                q = abs(x) // y
                if x < 0:
                    q = -q
                return wrap(q if op == '/' else x - q * y, t)
            return f'({a} {op} (({b} & ({mask} as {t})) | (1 as {t})))', div
        if kind == 'neg':
            a, fa = self.expr(t, depth - 1)
            return f'((0 as {t}) -% {a})', lambda env: wrap(-fa(env), t)
        if kind == 'not':
            a, fa = self.expr(t, depth - 1)
            return f'(~{a})', lambda env: wrap(~fa(env), t)
        if kind == 'cast':
            t2 = r.choice(list(TYPES))
            a, fa = self.expr(t2, depth - 1)
            return f'({a} as {t})', lambda env: wrap(fa(env), t)
        if kind == 'if':
            t2 = r.choice(list(TYPES))
            x, fx = self.expr(t2, depth - 2)
            y, fy = self.expr(t2, depth - 2)
            cmp = r.choice(['<', '<=', '>', '>=', '==', '!='])
            a, fa = self.expr(t, depth - 1)
            b, fb = self.expr(t, depth - 1)
            f = {'<': lambda p, q: p < q, '<=': lambda p, q: p <= q, '>': lambda p, q: p > q,
                 '>=': lambda p, q: p >= q, '==': lambda p, q: p == q, '!=': lambda p, q: p != q}[cmp]
            return (f'(if {x} {cmp} {y} {{ {a} }} else {{ {b} }})',
                    lambda env: fa(env) if f(fx(env), fy(env)) else fb(env))
        # match on a small value: arms of constants (tables of values) or of expressions
        s, fs = self.expr(t, depth - 2)
        arms = []
        for k in range(r.randint(3, 7)):
            if r.random() < 0.7:
                text, v = self.lit(t)
                arms.append((k, f'({text} as {t})', lambda env, v=v: wrap(v, t)))
            else:
                e, fe = self.expr(t, depth - 2)
                arms.append((k, e, fe))
        dtext, dv = self.lit(t)
        lines = ' '.join(f'{k} => {e}' for k, e, _ in arms)
        def m(env, fs=fs, arms=arms, dv=dv):
            key = fs(env) & 7
            for k, _, fe in arms:
                if k == key:
                    return fe(env)
            return wrap(dv, t)
        body = ', '.join(f'{k} => {e}' for k, e, _ in arms)
        return f'(match ({s} & (7 as {t})) {{ {body}, _ => ({dtext} as {t}) }})', m


def program(rng, k):
    fns, mains, expect = [], [], []
    globals_ = []
    for f in range(rng.randint(2, 5)):
        ptypes = [rng.choice(list(TYPES)) for _ in range(3)]
        rt = rng.choice(list(TYPES))
        g = Gen(rng, ptypes)
        body, fn = g.expr(rt, rng.randint(2, 6))
        params = ', '.join(f'p{i}: {t}' for i, t in enumerate(ptypes))
        fns.append(f'fn f{f}({params}) -> {rt} {{\n    return {body}\n}}')
        rows = []
        for _ in range(rng.randint(3, 8)):
            row = []
            for t in ptypes:
                bits, signed = TYPES[t]
                lo = -(1 << (bits - 1)) if signed else 0
                hi = (1 << (bits - 1)) - 1 if signed else (1 << bits) - 1
                row.append(rng.choice([lo, hi, 0, 1, -1 if signed else 2, rng.randint(lo, hi), rng.randint(-5, 5) % (hi + 1)]))
            rows.append(row)
        for j in range(3):
            vals = [as_i64(row[j]) for row in rows]
            globals_.append(f'var A{f}_{j}: [{len(rows)}]i64 = [{", ".join(map(str, vals))}]')
        args = ', '.join(f'A{f}_{j}[i] as {ptypes[j]}' for j in range(3))
        mains.append(f'    loop i in 0..{len(rows)} {{ io.println_i64(f{f}({args}) as i64) }}')
        for row in rows:
            expect.append(as_i64(fn([wrap(v, t) for v, t in zip(row, ptypes)])))
    src = 'use std.io\n\n' + '\n'.join(globals_) + '\n\n' + '\n\n'.join(fns) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
    return src, expect


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=1200)
    ap.add_argument('--seed', type=int, default=5001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('a', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
