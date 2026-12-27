"""Differential fuzzer for arithmetic on arrays of whole numbers and `bool` (M439): each program assigns
expressions to views of one buffer of a number type, of lengths that fill registers and of lengths that
do not, at places that often lie over each other and that a loop moves along. An expression is made of
views, arrays of the function's own, arrays of another type cast, one number for every item, arrays
written out by their items, every operator, `std.math`'s functions, choices by comparisons and calls
that take and give an array. Comparisons are kept in a `[N]bool` and used again, read one at a time, and
asked for as a mask, `any` or `all`. Every item is read before any is
written. Checked against Python; every function is also run when compiling."""
import argparse
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

SIZE = 160
KINDS = {'i8': (8, True), 'u8': (8, False), 'i16': (16, True), 'u16': (16, False), 'i32': (32, True), 'u32': (32, False), 'i64': (64, True), 'u64': (64, False)}
COMPARE = {'lt': lambda p, q: p < q, 'le': lambda p, q: p <= q, 'gt': lambda p, q: p > q, 'ge': lambda p, q: p >= q, 'eq': lambda p, q: p == q, 'ne': lambda p, q: p != q}


def wrap(x, t):
    bits, signed = KINDS[t]
    x &= (1 << bits) - 1
    return x - (1 << bits) if signed and x >> (bits - 1) else x


def limits(t):
    bits, signed = KINDS[t]
    return (-(1 << (bits - 1)), (1 << (bits - 1)) - 1) if signed else (0, (1 << bits) - 1)


def written(v, t):
    """A number as the program writes it before `as`: the least of a type has no way to be written by
    itself, and a literal is an `i64` there."""
    v = wrap(v, 'i64')
    return f'({v + 1} - 1)' if v < 0 else f'({v})'


def number(r, t):
    lo, hi = limits(t)
    return r.choice([lo, hi, 0, 1, max(lo, -1), r.randint(0, 9), r.randint(lo, hi), r.randint(lo, hi), r.randint(lo, hi)])


def quotient(p, q):
    return abs(p) // abs(q) * (1 if (p < 0) == (q < 0) else -1)


WRAPPING = {'+%': lambda p, q: p + q, '-%': lambda p, q: p - q, '*%': lambda p, q: p * q, '&': lambda p, q: p & q, '|': lambda p, q: p | q, '^': lambda p, q: p ^ q}
SMALL = {'+': lambda p, q: p + q, '*': lambda p, q: p * q}


class Function:
    """One function on arrays of `t`: its text, and `run(memory, i)`, which does to Python's lists what a turn does."""

    def __init__(self, r, number, t):
        self.r, self.number, self.t, self.bits = r, number, t, KINDS[t][0]
        self.lines, self.steps, self.names, self.own, self.held, self.views = [], [], 0, [], [], []
        row = 256 // self.bits
        # Whole registers, half of one, and what is neither.
        self.lengths = [n for n in (row, row, 2 * row, row // 2, 4 * row, 3 * row, 8, 16, 32, 3, 5, row + 1) if 2 <= n <= 64]

    def name(self, stem):
        self.names += 1
        return f'{stem}{self.names}'

    def view(self, n):
        if self.r.random() < 0.35 and (seen := [v[1:] for v in self.views if v[0] == n]):
            return self.r.choice(seen)
        p, by, at = self.name('p'), self.r.choice([0, 0, 1, n, 8]), self.r.randrange(0, 17)
        by = min(by, (SIZE - at - n) // 2)
        self.lines.append(f'        let {p} = ^b[i * {by} + {at}] as *[{n}]{self.t}')
        self.views.append((n, p, lambda i: i * by + at))
        return self.views[-1][1:]

    def leaf(self, n):
        """An operand: its text, whether it is an array, and its items given `(memory, i)`."""
        r, t = self.r, self.t
        how = r.choice(['view'] * 5 + ['own'] * 3 + ['number'] * 2 + ['constant', 'item', 'cast', 'cast', 'fill', 'written', 'back'])
        if how == 'own' and (mine := [o for o in self.own if o[1] == n]):
            o = r.choice(mine)[0]
            return o, True, lambda m, i: m[o]
        if how == 'item' and self.own:
            o, size = r.choice(self.own)
            k = r.randrange(size)
            return f'{o}[{k}]', False, lambda m, i: [m[o][k]] * n
        if how == 'cast':
            kind, by, at = r.choice(list(KINDS)), r.choice([0, 1, n]), r.randrange(0, 13)
            by, p = min(by, (SIZE - at - n) // 2), self.name('p')
            self.lines.append(f'        let {p} = ^{kind.upper()}S[i * {by} + {at}] as *[{n}]{kind}')
            return f'({p}.* as [{n}]{t})', True, lambda m, i: [wrap(x, t) for x in m[kind][i * by + at:i * by + at + n]]
        if how == 'back':
            # Made wider or narrower, worked on there, and made this again.
            kind, (p, at), v = r.choice(list(KINDS)), self.view(n), r.randint(0, 99)
            return (f'(({p}.* as [{n}]{kind} +% {v}) as [{n}]{t})', True,
                    lambda m, i: [wrap(wrap(wrap(x, kind) + v, kind), t) for x in m['b'][at(i):at(i) + n]])
        if how == 'written' and n <= 32:
            each = []
            order = r.choice([lambda k: r.randrange(SIZE), lambda k, at=r.randrange(100): at + k])
            for k in range(n):
                k, v = order(k), r.randint(1, 5)
                each.append(r.choice([(f'b[{k}]', lambda m, k=k: m['b'][k])] * 3 + [(f'b[{k}] +% {v}', lambda m, k=k, v=v: wrap(m['b'][k] + v, t)), (f'({v} as {t})', lambda m, v=v: v)]))
            return f'([{", ".join(e[0] for e in each)}] as [{n}]{t})', True, lambda m, i: [e[1](m) for e in each]
        if how == 'fill':
            v = r.choice([None, 0, number(r, t)])
            return f'[{"s" if v is None else written(v, t)} as {t}; {n}]', True, lambda m, i: [m['s'] if v is None else v] * n
        if how == 'number':
            return 's', False, lambda m, i: [m['s']] * n
        if how == 'constant':
            v = number(r, t)
            return f'({written(v, t)} as {t})', False, lambda m, i: [v] * n
        p, at = self.view(n)
        return f'{p}.*', True, lambda m, i: m['b'][at(i):at(i) + n]

    def answers(self, n, depth):
        """A `bool` for each item."""
        r = self.r
        if r.random() < 0.3 and (mine := [h for h in self.held if h[1] == n]):
            h = r.choice(mine)[0]
            return h, lambda m, i: m[h]
        op, (p, wide, x), (q, _, y) = r.choice(list(COMPARE)), self.expression(n, depth), self.expression(n, 0)
        if not wide:
            v, at = self.view(n)
            p, x = f'{v}.*', lambda m, i: m['b'][at(i):at(i) + n]
        return f'cmp.{op}({p}, {q})', lambda m, i: [COMPARE[op](a, b) for a, b in zip(x(m, i), y(m, i))]

    def expression(self, n, depth):
        r, t, bits = self.r, self.t, self.bits
        if depth == 0 or r.random() < 0.15:
            return self.leaf(n)
        how = r.choice(['wrapping'] * 6 + ['small', 'divide', 'shift', 'shift', 'shift', 'not', 'two', 'two', 'choose', 'choose', 'mixed', 'items', 'crossed', 'struck', 'pick', 'float']
                       + (['abs', 'negate'] if KINDS[t][1] else []))

        def sides(k, arrays=False):
            parts = [self.expression(n, depth - 1) for _ in range(k)]
            while arrays and not all(p[1] for p in parts):
                parts = [p if p[1] else self.leaf(n) for p in parts]
            return parts

        def each(f, parts):
            return lambda m, i: [wrap(f(*xs), t) for xs in zip(*(e(m, i) for _, _, e in parts))]

        if how == 'wrapping':
            op, parts = r.choice(list(WRAPPING)), sides(2)
            return f'({parts[0][0]} {op} {parts[1][0]})', parts[0][1] or parts[1][1], each(WRAPPING[op], parts)
        if how == 'small':
            op, parts = r.choice(list(SMALL)), sides(2)
            return f'(({parts[0][0]} & 7) {op} ({parts[1][0]} & 7))', parts[0][1] or parts[1][1], each(lambda p, q: SMALL[op](p & 7, q & 7), parts)
        if how == 'divide':
            op, parts = r.choice(['/', '%']), sides(2)
            return (f'({parts[0][0]} {op} (({parts[1][0]} & 15) | 1))', parts[0][1] or parts[1][1],
                    each(lambda p, q: quotient(p, q & 15 | 1) if op == '/' else p - quotient(p, q & 15 | 1) * (q & 15 | 1), parts))
        if how == 'shift':
            op, parts = r.choice(['<<', '>>']), sides(2)
            if r.random() < 0.3:
                by = r.randrange(bits)
                parts[1] = (f'({by} as {t})', False, lambda m, i: [by] * n)
            return (f'({parts[0][0]} {op} ({parts[1][0]} & {bits - 1}))', parts[0][1] or parts[1][1],
                    each(lambda p, q: p << (q & bits - 1) if op == '<<' else p >> (q & bits - 1), parts))
        if how == 'not':
            parts = sides(1)
            return f'(~{parts[0][0]})', parts[0][1], each(lambda p: ~p, parts)
        if how == 'negate':
            parts = sides(1)
            return f'(-({parts[0][0]} | 1))', parts[0][1], each(lambda p: -(p | 1), parts)
        if how == 'abs':
            parts = sides(1)
            return f'math.abs({parts[0][0]} | 1)', parts[0][1], each(lambda p: abs(p | 1), parts)
        if how == 'two':
            f, parts = r.choice(['min', 'max']), sides(2)
            return f'math.{f}({parts[0][0]}, {parts[1][0]})', parts[0][1] or parts[1][1], each(min if f == 'min' else max, parts)
        if how == 'float' and bits <= 32:
            # Through `f32`, which rounds, and back, which takes the nearest there is.
            parts, (lo, hi) = sides(1, True), limits(t)

            def there_and_back(p):
                x = struct.unpack('<f', struct.pack('<f', struct.unpack('<f', struct.pack('<f', float(p)))[0] * 1.5))[0]
                return max(lo, min(hi, int(x)))
            return f'(({parts[0][0]} as [{n}]f32 * 1.5) as [{n}]{t})', True, each(there_and_back, parts)
        parts = sides(2, True)
        (a, _, x), (b, _, y) = parts
        if how == 'choose':
            ask, held = self.answers(n, depth - 1)
            return f'math.select({ask}, {a}, {b})', True, lambda m, i: [p if h else q for h, p, q in zip(held(m, i), x(m, i), y(m, i))]
        if how == 'pick':
            k = r.randrange(SIZE)
            return f'(if b[{k}] > s {{ {a} }} else {{ {b} }})', True, lambda m, i: (x if m['b'][k] > m['s'] else y)(m, i)
        if how == 'items':
            return f'folded({a}, s)', True, lambda m, i: [wrap(p + 1, t) if p < m['s'] else wrap(p * 3, t) for p in x(m, i)]
        if how == 'crossed':
            times = r.randrange(4)

            def crossed(m, i):
                p, q = x(m, i), y(m, i)
                for _ in range(times):
                    p, q = [wrap(u + v, t) for u, v in zip(p, q)], p
                return [wrap(wrap(u * m['s'], t) - v, t) for u, v in zip(p, q)]
            return f'crossed({a}, {times}, {b}, s)', True, crossed
        if how == 'struck':
            def struck(m, i):
                v = x(m, i)
                return [v[-1]] + v[1:-1] + [m['s']]
            return f'struck({a}, s)', True, struck
        return f'mixed({a}, {b}, s)', True, lambda m, i: [wrap((p ^ m['s']) + q, t) for p, q in zip(x(m, i), y(m, i))]

    def array(self, n, depth):
        while not (e := self.expression(n, depth))[1]:
            pass
        return e

    def statement(self):
        r, t = self.r, self.t
        n = r.choice(self.lengths)
        how = r.choice(['set'] * 4 + ['change'] * 2 + ['own'] * 3 + ['shared'] * 2 + ['ask'] * 3 + ['held'] * 2)
        if how == 'ask':
            (ask, held), at, what = self.answers(n, r.randint(0, 2)), r.randrange(SIZE), r.choice(['mask', 'mask', 'any', 'all'])
            self.lines.append(f'        b[{at}] = ' + (f'bits.mask({ask}) as {t}' if what == 'mask' else f'if math.{what}({ask}) {{ 1 }} else {{ 0 }}'))

            def answer(m, i):
                h = held(m, i)
                m['b'][at] = wrap(sum(1 << k for k, x in enumerate(h) if x), t) if what == 'mask' else int(any(h) if what == 'any' else all(h))
            self.steps.append(answer)
            return
        if how == 'held':
            (ask, held), v, k, at = self.answers(n, r.randint(0, 2)), self.name('h'), r.randrange(n), r.randrange(SIZE)
            self.lines += [f'        let {v} = {ask}', f'        if {v}[{k}] {{ b[{at}] ^= 1 }}']
            self.held.append((v, n))

            def keep(m, i):
                m[v] = held(m, i)
                m['b'][at] ^= int(m[v][k])
            self.steps.append(keep)
            return
        text, _, value = self.array(n, r.randint(1, 3))
        if how in ('own', 'shared'):
            v, k, j, at = self.name('v'), r.randrange(n), r.randrange(n), r.randrange(SIZE)
            changed = r.random() < 0.3
            self.lines.append(f'        {"var" if changed else "let"} {v}: [{n}]{t} = {text}')
            self.steps.append(lambda m, i: m.__setitem__(v, list(value(m, i))))
            if changed:
                self.lines.append(f'        {v}[{j}] = b[{at}]')
                self.steps.append(lambda m, i: m[v].__setitem__(j, m['b'][at]))
            if how == 'own':
                self.lines.append(f'        b[{at}] = {v}[{k}]')
                self.steps.append(lambda m, i: m['b'].__setitem__(at, m[v][k]))
                self.own.append((v, n))
                return
            for _ in range(r.randint(2, 3)):
                (q, there), (p, to), op = self.view(n), self.view(n), r.choice(list(WRAPPING))
                self.lines.append(f'        {p}.* = {v} {op} {q}.*')

                def write(m, i, op=op, to=to, there=there):
                    m['b'][to(i):to(i) + n] = [wrap(WRAPPING[op](x, y), t) for x, y in zip(m[v], m['b'][there(i):there(i) + n])]
                self.steps.append(write)
            return
        p, at = self.view(n)
        op = '' if how == 'set' else r.choice(list(WRAPPING))
        self.lines.append(f'        {p}.* {op}= {text}')

        def step(m, i):
            new, a = list(value(m, i)), at(i)
            m['b'][a:a + n] = [wrap(WRAPPING[op](x, y), t) for x, y in zip(m['b'][a:a + n], new)] if op else new
        self.steps.append(step)

    def make(self):
        for _ in range(self.r.randint(2, 6)):
            self.statement()
        body = '\n'.join(self.lines)
        return f'fn f{self.number}(b: ^{self.t}, s: {self.t}) {{\n    loop i in 0..3 {{\n{body}\n    }}\n}}'


HELPERS = '''fn mixed[N: i64, T](v: [N]T, w: [N]T, k: T) -> [N]T { return (v ^ k) +% w }
fn folded[N: i64, T](v: [N]T, k: T) -> [N]T {
    var o = v
    loop i in 0..N { o[i] = if v[i] < k { v[i] +% 1 } else { v[i] *% 3 } }
    return o
}
fn crossed[N: i64, T](x: [N]T, times: i64, y: [N]T, k: T) -> [N]T {
    if times > 0 { return crossed(x +% y, times - 1, x, k) }
    return x *% k -% y
}
fn struck[N: i64, T](v: [N]T, k: T) -> [N]T {
    var o = v
    o[N - 1] = k
    o[0] = v[N - 1]
    return o
}'''


def program(r, _):
    ints = {k: [number(r, k) for _ in range(SIZE)] for k in KINDS}
    text = [f'let {k.upper()}S: [{SIZE}]{k} = [{", ".join(f"{written(x, k)} as {k}" for x in v)}]' for k, v in ints.items()] + [HELPERS]
    mains, expect = [], []
    for n in range(4):
        t = r.choice(list(KINDS))
        f = Function(r, n, t)
        text.append(f.make())
        s = number(r, t)
        m = {'b': list(ints[t]), 's': s, **ints}
        for i in range(3):
            for step in f.steps:
                step(m, i)
        text.append(f'fn made{n}(s: {t}) -> [{SIZE}]{t} {{\n    var b = {t.upper()}S\n    f{n}(^b[0], s)\n    return b\n}}\nvar given{n}: {t} = {written(s, t)} as {t}')
        for call in (f'made{n}(given{n})', f'$made{n}({written(s, t)} as {t})'):
            mains.append(f'    let b{len(mains)} = {call}\n    loop k in 0..{SIZE} {{ io.println_i64(b{len(mains)}[k] as i64) }}')
            expect += [wrap(x, 'i64') for x in m['b']]
    return 'use std.bits\nuse std.cmp\nuse std.io\nuse std.math\n\n' + '\n\n'.join(text) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n', expect


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=8001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('w', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
