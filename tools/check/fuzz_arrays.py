"""Differential fuzzer for arithmetic on small arrays of floats (M393): each program assigns
expressions to views of two buffers, of 2 to 40 elements, at places that often lie over each other
and that a loop moves along, one view often read again after a write. An expression is made of views,
arrays of the function's own, whole numbers made floats, one number for every element, numbers, operators, `std.math`'s functions, names of several letters, choices by comparisons and calls that
take and give an array; comparisons are also asked for as a mask, `any` or `all`; and one array is
worked out and then used by several statements that write. Arrays are also written out by their
elements, picked whole by an `if`, chosen by a comparison that has a name, given to a function the
processor has no instruction for, given to one that calls itself (so that they cross real calls), have
single elements changed, and are read one element at a time. Every element is read before any is
written. Checked against Python, NaNs as the one NaN and zeros with their signs."""
import argparse
import math
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402
from fuzz_float import COMPARE, fused, rnd, whole  # noqa: E402

SIZE = 96
# How many elements an array has: a register's worth and about it, several, and enough for a loop.
LENGTHS = [2, 3, 3, 4, 4, 5, 6, 7, 8, 8, 9, 11, 12, 16, 17, 20, 24, 31, 32, 33, 40]
# Whole numbers to be made floats, exactly in an `f64`: the least and the most of each kind.
WHOLE = {'i8': (-128, 127), 'u8': (0, 255), 'i16': (-32768, 32767), 'u16': (0, 65535), 'i32': (-2**31, 2**31 - 1), 'u32': (0, 2**32 - 1),
         'i64': (-2**50, 2**50), 'u64': (0, 2**50)}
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
        self.views = []  # (type, length, name, where it points)

    def name(self, stem):
        self.names += 1
        return f'{stem}{self.names}'

    def view(self, t, n):
        """A pointer to `n` elements: its name, and where it points on turn `i`."""
        r = self.r
        if r.random() < 0.35 and (seen := [v[2:] for v in self.views if v[:2] == (t, n)]):
            return r.choice(seen)
        p = self.name('p')
        by, at = r.choice([0, 0, 1, n, 8]), r.randrange(0, 17)
        by = min(by, (SIZE - at - n) // 2)
        self.lines.append(f'        let {p} = ^{"b" if t == "f64" else "c"}[i * {by} + {at}] as *[{n}]{t}')
        self.views.append((t, n, p, lambda i: i * by + at))
        return self.views[-1][2:]

    def ints(self, t, n):
        """Whole numbers made floats: an array of them read where it is."""
        kind, by, at = self.r.choice(list(WHOLE)), self.r.choice([0, 1, n]), self.r.randrange(0, 13)
        by, p = min(by, (SIZE - at - n) // 2), self.name('p')
        self.lines.append(f'        let {p} = ^{kind.upper()}S[i * {by} + {at}] as *[{n}]{kind}')
        return f'({p}.* as [{n}]{t})', True, lambda m, i: [rnd(float(x), t) for x in m[kind][i * by + at:i * by + at + n]]

    def leaf(self, t, n):
        """An operand: its text, whether it is an array, and its elements given `(memory, i)`."""
        r = self.r
        how = r.choice(['view'] * 5 + ['own'] * 2 + ['number'] * 2 + ['constant', 'element', 'item', 'ints', 'fill', 'written', 'worked', 'worked'] + (['letters'] * 3 if n <= 4 else []))
        if how == 'own' and (mine := [o for o in self.own if o[1:] == (t, n)]):
            o = r.choice(mine)[0]
            return o, True, lambda m, i: m[o]
        if how == 'item' and (mine := [o for o in self.own if o[1] == t]):
            o, _, size = r.choice(mine)
            k = r.randrange(size)
            return f'{o}[{k}]', False, lambda m, i: [m[o][k]] * n
        if how == 'written' and n <= 33:
            # Each element by itself: another's, a number, or a few things done.
            each = []
            for _ in range(n):
                k, v = r.randrange(SIZE), r.choice([0.5, -2.0, 3.0])
                text = f'{"b" if t == "f64" else "c"}[{k}]'
                each.append(r.choice([(text, lambda m, k=k: m[t][k]), (f'{text} * {v!r}', lambda m, k=k, v=v: rnd(m[t][k] * v, t)), (f'({v!r} as {t})', lambda m, v=v: v)]))
            return f'([{", ".join(e[0] for e in each)}] as [{n}]{t})', True, lambda m, i: [e[1](m) for e in each]
        if how == 'worked' and n <= 16 and (mine := [o for o in self.own if o[1] == t]):
            # Each element written out, the same work on items of arrays of the function's own: in their order, or not.
            (p, _, np), (q, _, nq) = r.choice(mine), r.choice(mine)
            order = r.choice([lambda i, m: i % m, lambda i, m: (m - 1 - i) % m, lambda i, m: r.randrange(m)])
            at = [(order(i, np), order(i, nq)) for i in range(n)]
            op = r.choice(['', '+', '-', '*'])
            if not op:
                if np <= 4 and n <= 4:
                    return f'{p}.{"".join("xyzw"[i] for i, _ in at)}', n > 1, lambda m, i: [m[p][k] for k, _ in at]
                return f'[{", ".join(f"{p}[{i}]" for i, _ in at)}]', True, lambda m, i: [m[p][k] for k, _ in at]
            return (f'[{", ".join(f"{p}[{i}] {op} {q}[{j}]" for i, j in at)}]', True,
                    lambda m, i: [rnd(BINARY[op](m[p][k], m[q][j]), t) for k, j in at])
        if how == 'letters':
            wide = r.randint(2, 4)
            p, at = self.view(t, wide)
            picks = [r.randrange(wide) for _ in range(n)]
            letters = ''.join('xyzw'[k] for k in picks)
            return f'{p}.{letters}', True, lambda m, i: [m[t][at(i) + k] for k in picks]
        if how == 'ints':
            return self.ints(t, n)
        if how == 'fill':
            name, v = ('s' if t == 'f64' else 't'), r.choice([None, 0.0, -0.0, 1.0, -2.5])
            return f'[{name if v is None else repr(v)} as {t}; {n}]', True, lambda m, i: [m[name] if v is None else v] * n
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
        how = r.choice(['binary'] * 6 + ['one', 'two', 'two', 'choose', 'choose', 'negate', 'call', 'sign', 'pick', 'items', 'crossed', 'struck'] + (['fma'] if t == 'f64' else []))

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
        if how == 'sign':
            # (A NaN's own sign is the processor's: the sign is of a number.)
            k = r.choice([0.0, -0.0, 2.0, -1.0])
            parts = sides(1) + [self.ints(t, n) if r.random() < 0.7 else (f'[{k!r} as {t}; {n}]', True, lambda m, i: [k] * n)]
            return f'math.copysign({parts[0][0]}, {parts[1][0]})', True, each(math.copysign, parts)
        if how == 'fma':
            parts = sides(3)
            return f'math.fma({", ".join(p[0] for p in parts)})', any(p[1] for p in parts), each(fused, parts)
        if how == 'pick':
            # One of two arrays whole, by an answer known only when run.
            parts, op, k = sides(2), r.choice(list(COMPARE)), r.randrange(SIZE)
            if not (parts[0][1] and parts[1][1]):
                return parts[0]
            at = f'{"b" if t == "f64" else "c"}[{k}]'
            return (f'(if {at} {op} 1.0 {{ {parts[0][0]} }} else {{ {parts[1][0]} }})', True,
                    lambda m, i: (parts[0] if COMPARE[op](m[t][k], 1.0) else parts[1])[2](m, i))
        if how == 'items':
            # A function of one number, which the processor has no instruction for.
            parts = sides(1)
            if not parts[0][1]:
                return parts[0]
            return f'folded_{t}({parts[0][0]})', True, each(lambda x: rnd(x + 1.0, t) if x < 0.0 else rnd(x * 2.0, t), parts)
        if how == 'crossed':
            # Three arrays given to a function that calls itself with two of them the other way round.
            parts, times, k = sides(3), r.randrange(4), 's' if t == 'f64' else 't'
            if not all(p[1] for p in parts):
                return parts[0]

            def crossed(m, i):
                x, y, z = (p[2](m, i) for p in parts)
                for _ in range(times):
                    x, y, z = [rnd(p + q, t) for p, q in zip(y, z)], x, z
                return [rnd(rnd(p * m[k], t) - q, t) for p, q in zip(x, y)]
            return f'crossed_{t}({parts[0][0]}, {times}, {parts[1][0]}, {k}, {parts[2][0]})', True, crossed
        if how == 'struck':
            # Its last element changed for a number, and its first for the last.
            parts, k = sides(1), 's' if t == 'f64' else 't'
            if not parts[0][1]:
                return parts[0]

            def struck(m, i):
                v = parts[0][2](m, i)
                return [v[-1]] + v[1:-1] + [m[k]]
            return f'struck_{t}({parts[0][0]}, {k})', True, struck
        if how == 'negate':
            parts = sides(1)
            return f'(-{parts[0][0]})', parts[0][1], each(lambda x: -x, parts)
        if how == 'choose':
            op, parts = r.choice(list(COMPARE)), sides(4)
            # A choice takes a `bool` for each element or one for them all: each side is an array here.
            if not all(p[1] for p in parts):
                return parts[0]
            return (f'math.select(cmp.{NAMED[op]}({parts[0][0]}, {parts[1][0]}), {parts[2][0]}, {parts[3][0]})', True,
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
        n = r.choice(LENGTHS)
        text, array, value = self.expression(t, n, r.randint(1, 3))
        while not array:
            text, array, value = self.expression(t, n, r.randint(1, 3))
        how = r.choice(['set'] * 4 + ['change'] * 2 + ['own'] * 2 + ['shared'] * 2 + ['ask'] * 3 + ['held'])
        if how == 'ask':
            # A number made of comparisons: a bit for each, any or all of them.
            other, _, beside = self.expression(t, n, r.randint(0, 1))
            op, at, what = r.choice(list(COMPARE)), r.randrange(SIZE), r.choice(['mask', 'mask', 'any', 'all'])
            asked = f'cmp.{NAMED[op]}({text}, {other})'
            asked = f'bits.mask({asked}) as f64' if what == 'mask' else f'(if math.{what}({asked}) {{ 1.0 }} else {{ 0.0 }})'
            self.lines.append(f'        b[{at}] = {asked}')

            def ask(m, i):
                held = [COMPARE[op](p, q) for p, q in zip(value(m, i), beside(m, i))]
                m['f64'][at] = float(sum(1 << k for k, h in enumerate(held) if h)) if what == 'mask' else float(any(held) if what == 'any' else all(held))
            self.steps.append(ask)
            return
        if how == 'held':
            # A comparison with a name, and what it chooses.
            other, _, beside = self.expression(t, n, r.randint(0, 1))
            op, v = r.choice(list(COMPARE)), self.name('h')
            self.lines.append(f'        let {v} = cmp.{NAMED[op]}({text}, {other})')
            self.steps.append(lambda m, i: m.__setitem__(v, [COMPARE[op](p, q) for p, q in zip(value(m, i), beside(m, i))]))
            for _ in range(r.randint(1, 2)):
                (yes, there), (no, where), (p, at) = self.view(t, n), self.view(t, n), self.view(t, n)
                self.lines.append(f'        {p}.* = math.select({v}, {yes}.*, {no}.*)')

                def choose(m, i, there=there, where=where, at=at):
                    a, b = m[t][there(i):there(i) + n], m[t][where(i):where(i) + n]
                    m[t][at(i):at(i) + n] = [x if h else y for h, x, y in zip(m[v], a, b)]
                self.steps.append(choose)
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
                op = r.choice(list(BINARY) + ['min', 'max', 'itself', 'itself'])
                if op == 'itself':
                    # The name's own elements, stored where the name goes.
                    self.lines.append(f'        {p}.* = {v}')
                    self.steps.append(lambda m, i, at=at: m[t].__setitem__(slice(at(i), at(i) + n), list(m[v])))
                    continue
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


MIXED = '\n'.join(f'fn mixed_{t}[N: i64](v: [N]{t}, k: {t}) -> [N]{t} {{ return v * k - v }}\n'
                  f'fn folded_{t}[N: i64](v: [N]{t}) -> [N]{t} {{\n    var o = v\n    loop k in 0..N {{ o[k] = if v[k] < 0.0 {{ v[k] + 1.0 }} else {{ v[k] * 2.0 }} }}\n    return o\n}}\n'
                  f'fn crossed_{t}[N: i64](x: [N]{t}, times: i64, y: [N]{t}, k: {t}, z: [N]{t}) -> [N]{t} {{\n'
                  f'    if times > 0 {{ return crossed_{t}(y + z, times - 1, x, k, z) }}\n    return x * k - y\n}}\n'
                  f'fn struck_{t}[N: i64](v: [N]{t}, k: {t}) -> [N]{t} {{\n    var o = v\n    o[N - 1] = k\n    o[0] = v[N - 1]\n    return o\n}}'
                  for t in ('f64', 'f32'))


def start(r, t):
    def one():
        k = r.random()
        return 0.0 if k < 0.05 else -0.0 if k < 0.1 else rnd(r.uniform(-20.0, 20.0), t) if k < 0.6 else float(r.randint(-9, 9))
    return [one() for _ in range(SIZE)]


def program(r, _):
    fns, mains, expect = [], [], []
    b0, c0 = start(r, 'f64'), start(r, 'f32')
    ints = {k: [r.choice([lo, hi, 0, 1]) if r.random() < 0.2 else r.randint(lo, hi) for _ in range(SIZE)] for k, (lo, hi) in WHOLE.items()}
    for number in range(4):
        f = Function(r, number)
        fns.append(f.make())
        s, t = r.uniform(-3.0, 3.0), rnd(r.uniform(-3.0, 3.0), 'f32')
        m = {'f64': list(b0), 'f32': list(c0), 's': s, 't': t, **ints}
        f.run(m)
        mains.append(f'    B = B0\n    C = C0\n    f{number}(^B[0], ^C[0], {s!r}, {t!r})\n    show()')
        # Twice: the second worked out when compiling.
        fns.append(f'fn made{number}() -> ([{SIZE}]f64, [{SIZE}]f32) {{\n    var b = B0\n    var c = C0\n'
                   f'    f{number}(^b[0], ^c[0], {s!r}, {t!r})\n    return (b, c)\n}}')
        mains.append(f'    B = $made{number}().0\n    C = $made{number}().1\n    show()')
        expect += 2 * ([out_bits(x, 'f64') for x in m['f64']] + [out_bits(x, 'f32') for x in m['f32']])
    arrays = (f'let B0: [{SIZE}]f64 = [{", ".join(map(repr, b0))}]\nlet C0: [{SIZE}]f32 = [{", ".join(map(repr, c0))}]\n'
              f'var B: [{SIZE}]f64 = [0.0; {SIZE}]\nvar C: [{SIZE}]f32 = [0.0; {SIZE}]\n')
    arrays += ''.join(f'let {k.upper()}S: [{SIZE}]{k} = [{", ".join(map(str, v))}]\n' for k, v in ints.items())
    show = (f'fn show() {{\n    loop k in 0..{SIZE} {{ io.println_i64(math.f64_to_bits(B[k]) as i64) }}\n'
            f'    loop k in 0..{SIZE} {{ io.println_i64(math.f32_to_bits(C[k]) as i64) }}\n}}\n')
    src = 'use std.bits\nuse std.cmp\nuse std.io\nuse std.math\n\n' + arrays + '\n' + MIXED + '\n\n' + show + '\n' + '\n\n'.join(fns) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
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
