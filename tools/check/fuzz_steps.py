"""Differential fuzzer for pointers that are stepped by hand: names given to places beside them before a loop, in
it, before the step and after it and in one half of an `if`; small arrays made of items read through several of
those names, which may look like neighbours when they are not, or not any more; items and arrays written through
them, with what was read before; loops in loops, left from the middle. Run by Python as the oracle."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402
from fuzz_float import bits, rnd  # noqa: E402

ITEMS = 160  # the items of the list, and where the pointers start
START = 70
OUT = 32  # the arrays each function writes, over again when they are full
TURNS = 3  # what each is given as `n`, which it cannot know
M64 = (1 << 64) - 1


class Out(Exception):
    """A pointer led out of the list, or the loops are too long."""


class Leave(Exception):
    pass


class Fn:
    """One function: its text, and `run(memory)`."""

    def __init__(self, r, k):
        self.r, self.k = r, k
        self.t = r.choice(['f32', 'f32', 'f32', 'f64', 'f64', 'i32', 'i64'])
        self.n = r.choice([2, 3, 3, 4, 4, 4, 8] if self.t == 'f32' else [2, 3, 4, 4])
        self.names = 0
        # Each name that is a pointer: what it is called, whether it may be stepped, and the variable
        # and the distance it was made of, as they were then.
        self.pointers = [('p', False, 'p', 0), ('q', False, 'q', 0)]
        self.values = []
        self.left = r.randrange(8, 20)

    def name(self, of):
        self.names += 1
        return f'{of}{self.names}'

    def near(self, by):
        """An item `by` from a pointer, through any name that was made of it; and what reads it."""
        var, d = by
        name, _, _, had = self.r.choice([p for p in self.pointers if p[2] == var])
        return f'{name}[{d - had}]', lambda e, name=name, c=d - had: e['at'](e[name] + c)

    def item(self):
        if self.values and self.r.random() < .25:
            v = self.r.choice(self.values)
            return v, lambda e: e[v]
        if self.r.random() < .1:
            c = self.r.randrange(-9, 10)
            return f'({c}{".0" if self.t[0] == "f" else ""})' if c < 0 else f'{c}{".0" if self.t[0] == "f" else ""}', lambda e: c
        s, at = self.near((self.r.choice(self.pointers)[2], self.r.randrange(-4, 6)))
        return s, lambda e: e['m'][at(e)]

    def sum(self, a, b, op):
        if self.t[0] == 'f':
            return {'+': lambda x, y: rnd(x + y, self.t), '-': lambda x, y: rnd(x - y, self.t)}[op]
        w = int(self.t[1:])

        def whole(x, y):
            v = (x + y if op == '+' else x - y) & ((1 << w) - 1)
            return v - (1 << w) if v >> (w - 1) else v
        return whole

    def signed(self, op):
        return op if self.t[0] == 'f' else op + '%'

    def group(self, deep=0):
        """The items of a small array: neighbours, by any names, now and then in another order; or sums of two such."""
        r, n = self.r, self.n
        if deep < 2 and r.random() < .4:
            (a, fa), (b, fb), op = self.group(deep + 1), self.group(deep + 1), r.choice('+-')
            f = self.sum(None, None, op)
            return [f'({x} {self.signed(op)} {y})' for x, y in zip(a, b)], lambda e: [f(x, y) for x, y in zip(fa(e), fb(e))]
        if deep and r.random() < .15:
            s, f = self.item()
            return [s] * n, lambda e: [f(e)] * n
        var, first = r.choice(self.pointers)[2], r.randrange(-3, 5)
        order = list(range(n))
        if r.random() < .2:
            r.shuffle(order)
        all_ = [self.near((var, first + i)) for i in order]
        return [s for s, _ in all_], lambda e: [e['m'][at(e)] for _, at in all_]

    def pointer(self, deep):
        """A name for a place beside another."""
        name, step = self.name('p'), self.r.random() < .5
        of, _, var, had = self.r.choice(self.pointers)
        c = self.r.randrange(-3, 5)
        # (A variable may be another by the time it is read; a name keeps what it was.)
        self.pointers.append((name, step, name if step else var, 0 if step else had + c))

        def do(e):
            e[name] = e[of] + c
        return [f'{"var" if step else "let"} {name} = ^{of}[{c}]'], do

    def step(self):
        some = [p for p in self.pointers if p[1]]
        if not some:
            return self.pointer(0)
        name = self.r.choice(some)[0]
        of = name if self.r.random() < .75 else self.r.choice(self.pointers)[0]
        c = self.r.choice([1, 1, 1, 2, self.n, -1, 0])

        def do(e):
            e[name] = e[of] + c
        return [f'{name} = ^{of}[{c}]'], do

    def block(self, deep, count=None):
        """Some statements, their names gone after them."""
        had, vals = len(self.pointers), len(self.values)
        lines, does = [], []
        for _ in range(self.r.choice([1, 2, 3, 4, 5, 6])):
            if self.left <= 0 and lines:
                break
            self.left -= 1
            more, do = self.statement(deep)
            lines += more
            does.append(do)
        del self.pointers[had:]
        del self.values[vals:]

        def run(e):
            for do in does:
                do(e)
        return lines, run

    def statement(self, deep):
        r = self.r
        what = r.choice(['row'] * 5 + ['pointer'] * 3 + ['step'] * 4 + ['store', 'put', 'value', 'total'] + (['loop'] * 3 + ['if', 'until', 'until'] if deep < 3 else []) + (['leave'] if deep else []))
        if what == 'pointer':
            return self.pointer(deep)
        if what == 'step':
            return self.step()
        if what == 'value':
            s, f = self.item()
            name = self.name('v')
            self.values.append(name)

            def do(e):
                e[name] = f(e)
            return [f'let {name} = {s}{" + 0.0" if s[0] in "(0123456789" and self.t[0] == "f" else ""}'] if s[0] not in '(0123456789' else [f'let {name}: {self.t} = {s}'], do
        if what == 'total':
            s, f = self.item()
            g = self.sum(None, None, '+')

            def do(e):
                e['s'] = g(e['s'], f(e))
            return [f's = s {self.signed("+")} {s}'], do
        if what == 'store':
            (s, f), (o, at) = self.item(), self.near((r.choice(self.pointers)[2], r.randrange(-3, 5)))

            def do(e):
                v = f(e)
                e['m'][at(e)] = v
            return [f'{o} = {s}'], do
        if what in ('row', 'put'):
            (s, f), name = self.group(), self.name('r')
            lines = [f'let {name}: [{self.n}]{self.t} = [{", ".join(s)}]']
            if what == 'row':
                way = r.random() < .5 and self.t[0] == 'f'
                g = self.sum(None, None, '+')

                def do(e):
                    row = f(e)
                    e['out'][e['k'] % OUT] = [g(x, x) for x in row] if way else row
                    e['k'] += 1
                return lines + [f'out[k & {OUT - 1}] = {name}{f" + {name}" if way else ""}', 'k += 1'], do
            # Each item written where another may be read next.
            var, first = r.choice(self.pointers)[2], r.randrange(-3, 5)
            to = [self.near((var, first + i)) for i in range(self.n)]

            def do(e):
                for v, (_, at) in zip(f(e), to):
                    e['m'][at(e)] = v
            return lines + [f'{o} = {name}[{i}]' for i, (o, _) in enumerate(to)], do
        if what == 'leave':
            c = r.randrange(1, 12)

            def do(e):
                if e['k'] > c:
                    raise Leave
            return [f'if k > {c} {{ break }}'], do
        if what == 'if':
            m, c = r.choice([(1, 0), (1, 1), (3, 2), (2, 0)])
            (a, fa), (b, fb) = (self.block(deep + 1) if deep else self.half(deep)), self.half(deep)

            def do(e):
                (fa if e['k'] & m == c else fb)(e)
            return [f'if (k & {m}) == {c} {{'] + ['    ' + x for x in a] + ['} else {'] + ['    ' + x for x in b] + ['}'], do
        j, turns = self.name('j'), r.randrange(1, 6)
        # (So few that are known are written out one after another.)
        many = str(turns) if r.random() < .25 else f'n + {turns - TURNS}' if turns > TURNS else f'n - {TURNS - turns}'
        lines, body = self.block(deep + 1)
        if what == 'loop':
            def do(e):
                try:
                    for _ in range(turns):
                        e['fuel'] -= 1
                        if e['fuel'] < 0:
                            raise Out
                        body(e)
                except Leave:
                    pass
            return [f'loop _ in 0..{many} {{'] + ['    ' + x for x in lines] + ['}'], do

        # One that asks at its end: its body is one block.
        def do(e):
            try:
                for _ in range(turns):
                    e['fuel'] -= 1
                    if e['fuel'] < 0:
                        raise Out
                    body(e)
            except Leave:
                pass
        return [f'var {j} = 0', 'loop {'] + ['    ' + x for x in lines] + [f'    {j} += 1', f'    if {j} == {many} {{ break }}', '}'], do

    def half(self, deep):
        """A half of an `if`, which leaves no loop where there is none."""
        return self.block(deep + 1) if deep else self.flat()

    def flat(self):
        a, b = self.step(), self.step()

        def run(e):
            a[1](e)
            b[1](e)
        had = [x for x in (a, b) if not x[0][0].startswith(('let', 'var'))]
        if len(had) < 2:
            # (A name made here would be gone after it.)
            self.pointers = [p for p in self.pointers if not any(x[0][0].split()[1] == p[0] for x in (a, b) if x[0][0].startswith(('let', 'var')))]
        return a[0] + b[0], run

    def make(self):
        lines, run = [], []
        while self.left > 0:
            self.left -= 1
            more, do = self.statement(0)
            lines += more
            run.append(do)
        text = f'fn f{self.k}(p: ^{self.t}, q: ^{self.t}, out: ^[{self.n}]{self.t}, n: i64) -> {self.t} {{\n    var s: {self.t} = {"0.0" if self.t[0] == "f" else "0"}\n    var k = 0\n'
        return text + ''.join(f'    {x}\n' for x in lines) + '    return s\n}\n\n', run


def look(h, values, t):
    for v in values:
        h = ((h ^ (bits(v, t) if t[0] == 'f' else v & M64)) * 1099511628211 + 1) & M64
    return h


def program(r, it):
    text, main, lines = 'use std.fmt\nuse std.math\n\n', '', []
    for t, bit in (('f32', '(math.f32_to_bits(x) as i64)'), ('f64', '(math.f64_to_bits(x) as i64)'), ('i32', '(x as i64)'), ('i64', 'x')):
        text += f'fn look_{t}(had: i64, all: []{t}) -> i64 {{\n    var h = had\n    loop x in all {{ h = ((h ^ {bit}) *% 1099511628211) +% 1 }}\n    return h\n}}\n\n'
    k = 0
    while k < 8:
        f = Fn(r, k)
        code, run = f.make()
        m = Items([rnd(float((i * 37) % 101 - 40) / 4, f.t) if f.t[0] == 'f' else (i * 37) % 101 - 40 for i in range(ITEMS)])
        e = {'p': START, 'q': START + 9, 'm': m, 'k': 0, 's': 0.0 if f.t[0] == 'f' else 0, 'out': [[0.0 if f.t[0] == 'f' else 0] * f.n for _ in range(OUT)], 'fuel': 400, 'at': lambda i: i}
        try:
            for do in run:
                do(e)
        except Out:
            continue
        zero = '0.0' if f.t[0] == 'f' else '0'
        text += code
        value = f'(((i * 37) % 101 - 40) as {f.t}){" / 4.0" if f.t[0] == "f" else ""}'
        main += f'    var m{k}: [{ITEMS}]{f.t} = [{zero}; {ITEMS}]\n    loop i in 0..{ITEMS} {{ m{k}[i] = {value} }}\n    var o{k}: [{OUT}][{f.n}]{f.t} = [[{zero}; {f.n}]; {OUT}]\n'
        main += f'    let s{k} = calls{k}(^m{k}[{START}], ^m{k}[{START + 9}], ^o{k}[0], {TURNS})\n    var h{k} = look_{f.t}(7, m{k}[..])\n    loop &row in o{k}[..] {{ h{k} = look_{f.t}(h{k}, row[..]) }}\n    fmt.println("{{}}", look_{f.t}(h{k}, [s{k}][..]))\n'
        text += f'var calls{k}: fn(^{f.t}, ^{f.t}, ^[{f.n}]{f.t}, i64) -> {f.t} = f{k}\n\n'
        h = look(7, m.all, f.t)
        for row in e['out']:
            h = look(h, row, f.t)
        h = look(h, [e['s']], f.t)
        lines.append(h - (1 << 64) if h >> 63 else h)
        k += 1
    return text + 'up fn main() {\n' + main + '}\n', lines


class Items:
    """The list, out of which nothing may lead."""

    def __init__(self, all_):
        self.all = all_

    def __getitem__(self, i):
        if not 0 <= i < len(self.all):
            raise Out
        return self.all[i]

    def __setitem__(self, i, v):
        if not 0 <= i < len(self.all):
            raise Out
        self.all[i] = v


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=250)
    ap.add_argument('--seed', type=int, default=7130)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('steps', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
