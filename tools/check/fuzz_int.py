"""Differential fuzzer for integer arithmetic: random typed expressions, checked and saturating
arithmetic, products and divisions of 128 bits, carries and arithmetic on arrays among them, against Python."""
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
        kind = r.choice(['bin', 'bin', 'bin', 'shift', 'div', 'neg', 'not', 'cast', 'if', 'match', 'checked', 'carry', 'wide', 'arrays'])
        if kind == 'bin':
            op = r.choice(['+%', '-%', '*%', '&', '|', '^'])
            a, fa = self.expr(t, depth - 1)
            b, fb = self.expr(t, depth - 1)
            f = {'+%': lambda x, y: x + y, '-%': lambda x, y: x - y, '*%': lambda x, y: x * y,
                 '&': lambda x, y: x & y, '|': lambda x, y: x | y, '^': lambda x, y: x ^ y}[op]
            return f'({a} {op} {b})', lambda env: wrap(f(fa(env), fb(env)), t)
        if kind == 'arrays':
            # One element of arithmetic on arrays, of few items or of many.
            n = r.choice([2, 3, 4, 8, 12, 20])
            at, op = r.randrange(n), r.choice(['+%', '-%', '*%', '&', '|', '^'])
            f = {'+%': lambda x, y: x + y, '-%': lambda x, y: x - y, '*%': lambda x, y: x * y,
                 '&': lambda x, y: x & y, '|': lambda x, y: x | y, '^': lambda x, y: x ^ y}[op]
            (a, fa), (b, fb), (c, fc) = self.expr(t, depth - 1), self.expr(t, depth - 1), self.expr(t, 0)
            first = '[' + ', '.join(a if i == at else c for i in range(n)) + ']'
            second = b if r.random() < 0.3 else '[' + ', '.join(b if i == at else c for i in range(n)) + ']'
            to = r.choice(list(TYPES))
            return f'((({first} {op} {second}) as [{n}]{to})[{at}] as {t})', lambda env: wrap(wrap(wrap(f(fa(env), fb(env)), t), to), t)
        if kind == 'checked':
            # Whether the exact answer fits, and what is given where it does not.
            op = r.choice(['add', 'sub', 'mul'])
            f = {'add': lambda x, y: x + y, 'sub': lambda x, y: x - y, 'mul': lambda x, y: x * y}[op]
            (a, fa), (b, fb), (c, fc) = (self.expr(t, depth - 1), self.expr(t, depth - 1), self.expr(t, depth - 2))
            lo = -(1 << (bits - 1)) if signed else 0
            hi = (1 << (bits - 1)) - 1 if signed else (1 << bits) - 1
            if r.random() < 0.4:
                return f'math.sat_{op}[{t}]({a}, {b})', lambda env: min(hi, max(lo, f(fa(env), fb(env))))

            def checked(env):
                v = f(fa(env), fb(env))
                return v if lo <= v <= hi else fc(env)
            return f'or_else[{t}](math.checked_{op}[{t}]({a}, {b}), {c})', checked
        if kind == 'carry':
            (a, fa), (b, fb), (c, fc) = self.expr(t, depth - 1), self.expr('u64', depth - 1), self.expr('u64', depth - 2)
            op, sign = r.choice([('+%', 1), ('-%', -1)])
            one, zero = r.choice([(1, 0), (1, 0), (0, 1)])
            cmp, f = r.choice([('<', lambda p, q: p < q), ('>', lambda p, q: p > q), ('<=', lambda p, q: p <= q), ('>=', lambda p, q: p >= q)])
            return (f'({a} {op} (if {b} {cmp} {c} {{ {one} as {t} }} else {{ {zero} as {t} }}))',
                    lambda env: wrap(fa(env) + sign * (one if f(fb(env), fc(env)) else zero), t))
        if kind == 'wide':
            (a, fa), (b, fb), (c, fc) = (self.expr('u64', depth - 1) for _ in range(3))
            how = r.choice(['high', 'signed', 'both', 'div', 'rem', 'swap'])
            if how == 'high':
                return f'(bits.mul_high({a}, {b}) as {t})', lambda env: wrap(fa(env) * fb(env) >> 64, t)
            if how == 'signed':
                return (f'(bits.mul_high_signed({a} as i64, {b} as i64) as {t})',
                        lambda env: wrap(wrap(fa(env), 'i64') * wrap(fb(env), 'i64') >> 64, t))
            if how == 'both':
                return f'(both({a}, {b}) as {t})', lambda env: wrap((fa(env) * fb(env) >> 64) ^ (fa(env) * fb(env)), t)
            if how == 'swap':
                return f'(bits.swap_bytes({a}) as {t})', lambda env: wrap(int.from_bytes(fa(env).to_bytes(8, 'little'), 'big'), t)

            def divided(env):
                d = fc(env) | 1
                n = ((fa(env) % d) << 64) | fb(env)
                return wrap(n // d if how == 'div' else n % d, t)
            return f'({how}_wide({a}, {b}, {c}) as {t})', divided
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
        # The first two again, worked out when compiling.
        for row in rows[:2]:
            fixed = ', '.join(f'({as_i64(v)}) as {t}' for v, t in zip(row, ptypes))
            mains.append(f'    io.println_i64($f{f}({fixed}) as i64)')
        expect += expect[-len(rows):][:2]
    helpers = '''fn or_else[T](v: ?T, other: T) -> T {
    if v == null { return other }
    return v
}
fn both(a: u64, b: u64) -> u64 {
    let (high, low) = math.mul_wide(a, b)
    return high ^ low
}
fn div_wide(a: u64, b: u64, c: u64) -> u64 {
    let d = c | 1
    let (q, _) = math.div_wide(a % d, b, d)
    return q
}
fn rem_wide(a: u64, b: u64, c: u64) -> u64 {
    let d = c | 1
    let (_, r) = math.div_wide(a % d, b, d)
    return r
}
'''
    src = 'use std.bits\nuse std.io\nuse std.math\n\n' + helpers + '\n'.join(globals_) + '\n\n' + '\n\n'.join(fns) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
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
