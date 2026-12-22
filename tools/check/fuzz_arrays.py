"""Differential fuzzer for arithmetic on small arrays of floats (M393): each program assigns
expressions to views of two buffers, of 2 to 16 elements, at places that often lie over each other
and that a loop moves along. An expression is made of views, arrays of the function's own, numbers,
operators, `std.math`'s functions, names of several letters, choices by comparisons and calls that
take and give an array; comparisons are also asked for as a mask, `any` or `all`; and one array is
worked out and then used by several statements that write. Every element is read before any is
written. Checked against Python, NaNs as the one NaN and zeros with their signs."""
import argparse
import math
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402
from fuzz_float import COMPARE, fused, rnd, whole  # noqa: E402

SIZE = 48
NAMED = {'<': 'lt', '<=': 'le', '>': 'gt', '>=': 'ge', '==': 'eq', '!=': 'ne'}


def out_bits(x, t):
    if x != x:
        return 0x7FF8000000000000 if t == 'f64' else 0x7FC00000
    return struct.unpack('<q', struct.pack('<d', x))[0] if t == 'f64' else struct.unpack('<I', struct.pack('<f', x))[0]


def divided(p, q):
    if q == 0.0:
        return math.nan if p == 0.0 or p != p else math.copysign(math.inf, math.copysign(1.0, p) * math.copysign(1.0, q))
    return p / q


def least(p, q, sign=1.0):
    """`min`, or `max` with `sign` -1: a NaN goes through, and -0.0 is below 0.0."""
    if p != p or q != q:
        return math.nan
    p, q = sign * p, sign * q
    if p == q:
        return sign * (p if math.copysign(1.0, p) < 0 else q)
    return sign * min(p, q)


BINARY = {'+': lambda p, q: p + q, '-': lambda p, q: p - q, '*': lambda p, q: p * q, '/': divided}
ONE = {'abs': abs, 'sqrt': lambda x: x if x == 0.0 else math.sqrt(x) if x > 0 else math.nan}
for how in ('floor', 'ceil', 'trunc', 'round_even'):
    ONE[how] = lambda x, how=how: whole(x, how)


class Function:
    """One function: its text, and `run(memory, i)`, which does to Python's lists what a turn does."""

    def __init__(self, r, number):
        self.r, self.number = r, number
        self.lines, self.steps, self.names = [], [], 0
        self.own = []  # (name, type, length)

    def name(self, stem):
        self.names += 1
        return f'{stem}{self.names}'

    def view(self, t, n):
        """A pointer to `n` elements: its name, and where it points on turn `i`."""
        r, p = self.r, self.name('p')
        by, at = r.choice([0, 0, 1, n, 8]), r.randrange(0, 17)
        by = min(by, (SIZE - at - n) // 2)
        self.lines.append(f'        let {p} = ^{"b" if t == "f64" else "c"}[i * {by} + {at}] as *[{n}]{t}')
        return p, lambda i: i * by + at

    def leaf(self, t, n):
        """An operand: its text, whether it is an array, and its elements given `(memory, i)`."""
        r = self.r
        how = r.choice(['view'] * 5 + ['own'] * 2 + ['number'] * 2 + ['constant', 'element'] + (['letters'] * 3 if n <= 4 else []))
        if how == 'own' and (mine := [o for o in self.own if o[1:] == (t, n)]):
            o = r.choice(mine)[0]
            return o, True, lambda m, i: m[o]
        if how == 'letters':
            wide = r.randint(2, 4)
            p, at = self.view(t, wide)
            picks = [r.randrange(wide) for _ in range(n)]
            letters = ''.join('xyzw'[k] for k in picks)
            return f'{p}.{letters}', True, lambda m, i: [m[t][at(i) + k] for k in picks]
        if how == 'number':
            return 's' if t == 'f64' else 't', False, lambda m, i: [m['s' if t == 'f64' else 't']] * n
        if how == 'constant':
            v = r.choice([0.5, 1.5, -2.0, 3.0, 0.25, 0.0])
            return f'({v!r} as {t})', False, lambda m, i: [v] * n
        if how == 'element':
            k = r.randrange(SIZE)
            return f'{"b" if t == "f64" else "c"}[{k}]', False, lambda m, i: [m[t][k]] * n
        p, at = self.view(t, n)
        return f'{p}.*', True, lambda m, i: m[t][at(i):at(i) + n]

    def expression(self, t, n, depth):
        r = self.r
        if depth == 0 or r.random() < 0.15:
            return self.leaf(t, n)
        how = r.choice(['binary'] * 6 + ['one', 'two', 'two', 'choose', 'choose', 'negate', 'call'] + (['fma'] if t == 'f64' else []))

        def sides(k):
            return [self.expression(t, n, depth - 1) for _ in range(k)]

        def each(f, parts):
            return lambda m, i: [rnd(f(*xs), t) for xs in zip(*(e(m, i) for _, _, e in parts))]

        if how == 'binary':
            op, parts = r.choice(list(BINARY)), sides(2)
            return f'({parts[0][0]} {op} {parts[1][0]})', parts[0][1] or parts[1][1], each(BINARY[op], parts)
        if how == 'one':
            f, parts = r.choice(list(ONE)), sides(1)
            return f'math.{f}({parts[0][0]})', parts[0][1], each(ONE[f], parts)
        if how == 'two':
            f, parts = r.choice(['min', 'max']), sides(2)
            return f'math.{f}({parts[0][0]}, {parts[1][0]})', parts[0][1] or parts[1][1], each(lambda p, q: least(p, q, 1.0 if f == 'min' else -1.0), parts)
        if how == 'fma':
            parts = sides(3)
            return f'math.fma({", ".join(p[0] for p in parts)})', any(p[1] for p in parts), each(fused, parts)
        if how == 'negate':
            parts = sides(1)
            return f'(-{parts[0][0]})', parts[0][1], each(lambda x: -x, parts)
        if how == 'choose':
            op, parts = r.choice(list(COMPARE)), sides(4)
            # A choice takes a `bool` for each element or one for them all: each side is an array here.
            if not all(p[1] for p in parts):
                return parts[0]
            return (f'math.select(math.{NAMED[op]}({parts[0][0]}, {parts[1][0]}), {parts[2][0]}, {parts[3][0]})', True,
                    each(lambda p, q, y, z: y if COMPARE[op](p, q) else z, parts))
        part = self.expression(t, n, depth - 1)
        if not part[1]:
            return part
        k = 's' if t == 'f64' else 't'
        # `mixed` gives v * k - v.
        return f'mixed_{t}({part[0]}, {k})', True, lambda m, i: [rnd(rnd(x * m[k], t) - x, t) for x in part[2](m, i)]

    def statement(self):
        r = self.r
        t = r.choice(['f64', 'f32'])
        n = r.choice([2, 3, 3, 4, 4, 5, 6, 7, 8, 8, 9, 11, 12, 16])
        text, array, value = self.expression(t, n, r.randint(1, 3))
        while not array:
            text, array, value = self.expression(t, n, r.randint(1, 3))
        how = r.choice(['set'] * 4 + ['change'] * 2 + ['own'] * 2 + ['shared'] * 2 + ['ask'] * 3)
        if how == 'ask':
            # A number made of comparisons: a bit for each, any or all of them.
            other, _, beside = self.expression(t, n, r.randint(0, 1))
            op, at, what = r.choice(list(COMPARE)), r.randrange(SIZE), r.choice(['mask', 'mask', 'any', 'all'])
            asked = f'math.{NAMED[op]}({text}, {other})'
            asked = f'bits.mask({asked}) as f64' if what == 'mask' else f'(if math.{what}({asked}) {{ 1.0 }} else {{ 0.0 }})'
            self.lines.append(f'        b[{at}] = {asked}')

            def ask(m, i):
                held = [COMPARE[op](p, q) for p, q in zip(value(m, i), beside(m, i))]
                m['f64'][at] = float(sum(1 << k for k, h in enumerate(held) if h)) if what == 'mask' else float(any(held) if what == 'any' else all(held))
            self.steps.append(ask)
            return
        if how == 'own':
            v = self.name('v')
            self.lines.append(f'        let {v}: [{n}]{t} = {text}')
            self.own.append((v, t, n))
            self.steps.append(lambda m, i: m.__setitem__(v, list(value(m, i))))
            # One of its elements by itself, at a constant place.
            k, at = r.randrange(n), r.randrange(SIZE)
            self.lines.append(f'        {"b" if t == "f64" else "c"}[{at}] = {v}[{k}]')
            self.steps.append(lambda m, i: m[t].__setitem__(at, m[v][k]))
            return
        if how == 'shared':
            # One array used by statements that each write, perhaps over what it was read from.
            v = self.name('v')
            self.lines.append(f'        let {v}: [{n}]{t} = {text}')
            self.steps.append(lambda m, i: m.__setitem__(v, list(value(m, i))))
            for _ in range(r.randint(2, 3)):
                (q, there), (p, at) = self.view(t, n), self.view(t, n)
                op = r.choice(list(BINARY) + ['min', 'max'])
                f = BINARY.get(op) or (lambda x, y, sign=1.0 if op == 'min' else -1.0: least(x, y, sign))
                self.lines.append(f'        {p}.* = ' + (f'{v} {op} {q}.*' if op in BINARY else f'math.{op}({v}, {q}.*)'))

                def write(m, i, f=f, at=at, there=there):
                    m[t][at(i):at(i) + n] = [rnd(f(x, y), t) for x, y in zip(m[v], m[t][there(i):there(i) + n])]
                self.steps.append(write)
            return
        p, at = self.view(t, n)
        op = '' if how == 'set' else r.choice(['+', '-', '*'])
        self.lines.append(f'        {p}.* {op}= {text}')

        def step(m, i):
            new, a = list(value(m, i)), at(i)
            if op:
                new = [rnd(BINARY[op](x, y), t) for x, y in zip(m[t][a:a + n], new)]
            m[t][a:a + n] = new
        self.steps.append(step)

    def make(self):
        for _ in range(self.r.randint(2, 5)):
            self.statement()
        body = '\n'.join(self.lines)
        return f'fn f{self.number}(b: ^f64, c: ^f32, s: f64, t: f32) {{\n    loop i in 0..3 {{\n{body}\n    }}\n}}'

    def run(self, memory):
        for i in range(3):
            for step in self.steps:
                step(memory, i)


MIXED = '\n'.join(f'fn mixed_{t}[N: i64](v: [N]{t}, k: {t}) -> [N]{t} {{ return v * k - v }}' for t in ('f64', 'f32'))


def start(r, t):
    def one():
        k = r.random()
        return 0.0 if k < 0.05 else -0.0 if k < 0.1 else rnd(r.uniform(-20.0, 20.0), t) if k < 0.6 else float(r.randint(-9, 9))
    return [one() for _ in range(SIZE)]


def program(r, _):
    fns, mains, expect = [], [], []
    b0, c0 = start(r, 'f64'), start(r, 'f32')
    for number in range(4):
        f = Function(r, number)
        fns.append(f.make())
        s, t = r.uniform(-3.0, 3.0), rnd(r.uniform(-3.0, 3.0), 'f32')
        m = {'f64': list(b0), 'f32': list(c0), 's': s, 't': t}
        f.run(m)
        mains.append(f'    B = B0\n    C = C0\n    f{number}(^B[0], ^C[0], {s!r}, {t!r})\n    show()')
        # Twice: the second worked out when compiling.
        fns.append(f'fn made{number}() -> ([{SIZE}]f64, [{SIZE}]f32) {{\n    var b = B0\n    var c = C0\n'
                   f'    f{number}(^b[0], ^c[0], {s!r}, {t!r})\n    return (b, c)\n}}')
        mains.append(f'    B = $made{number}().0\n    C = $made{number}().1\n    show()')
        expect += 2 * ([out_bits(x, 'f64') for x in m['f64']] + [out_bits(x, 'f32') for x in m['f32']])
    arrays = (f'let B0: [{SIZE}]f64 = [{", ".join(map(repr, b0))}]\nlet C0: [{SIZE}]f32 = [{", ".join(map(repr, c0))}]\n'
              f'var B: [{SIZE}]f64 = [0.0; {SIZE}]\nvar C: [{SIZE}]f32 = [0.0; {SIZE}]\n')
    show = (f'fn show() {{\n    loop k in 0..{SIZE} {{ io.println_i64(math.f64_to_bits(B[k]) as i64) }}\n'
            f'    loop k in 0..{SIZE} {{ io.println_i64(math.f32_to_bits(C[k]) as i64) }}\n}}\n')
    src = 'use std.bits\nuse std.io\nuse std.math\n\n' + arrays + '\n' + MIXED + '\n\n' + show + '\n' + '\n\n'.join(fns) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
    return src, expect


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=7001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('a', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
