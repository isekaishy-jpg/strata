"""Differential fuzzer for loops that can be worked as rows (`src/turns.rs`): over arrays of a record, of the
function's own, and slices and bare rows that may lie over each other, of every type of number; a known number of turns or one
given; what is stored worked out from items at the count and beside it, from numbers of other types and by `if`s;
stores that only some turns make; totals of whole numbers, cut to a type in some turns or all, and counts. A few need
what the turn before gave, and have to be done in order. Checked against Python, NaNs as the one NaN and zeros with their signs."""
import argparse
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402
from fuzz_arrays import divided, least  # noqa: E402
from fuzz_float import bits, rnd, whole  # noqa: E402

WHOLE = {'i8': (8, True), 'u8': (8, False), 'i16': (16, True), 'u16': (16, False), 'i32': (32, True), 'u32': (32, False), 'i64': (64, True), 'u64': (64, False)}
FLOATS = ('f32', 'f64')
TURNS = [5, 7, 8, 8, 8, 9, 12, 16, 16, 16, 20, 24, 32, 32, 32, 33, 64]
BESIDE = 4  # how far past the count an item may be
SLICES = 48  # the items of the buffer slices and rows are of
M64 = (1 << 64) - 1


def wrap(v, t):
    size, signed = WHOLE[t]
    v &= (1 << size) - 1
    return v - (1 << size) if signed and v >> (size - 1) else v


def cast(v, a, b):
    if b in FLOATS:
        return rnd(float(v), b)
    if a in FLOATS:
        size, signed = WHOLE[b]
        lo, hi = (-(1 << (size - 1)), (1 << (size - 1)) - 1) if signed else (0, (1 << size) - 1)
        return 0 if v != v else hi if v >= hi else lo if v <= lo else math.trunc(v)
    return wrap(v, b)


def number(r, t):
    if t in FLOATS:
        return rnd(r.choice([0.0, -0.0, 1.0, -1.5, 0.25, 3.0, -7.0, 100.5, 1e6, -3e9, r.uniform(-5, 5)]), t)
    size, signed = WHOLE[t]
    lo, hi = (-(1 << (size - 1)), (1 << (size - 1)) - 1) if signed else (0, (1 << size) - 1)
    return r.choice([0, 1, 2, 3, 5, lo, hi, hi - 1, wrap(-1, t), wrap(-3, t), r.randint(lo, hi), r.randint(lo, hi)])


def text_of(v, t):
    if t in FLOATS:
        return f'({v!r} as {t})'
    if v == -(1 << 63) or v == 1 << 63:
        return f'((-0x7FFFFFFFFFFFFFFF - 1) as {t})'
    return f'(({v if v >> 63 == 0 or v < 0 else v - (1 << 64)}) as {t})'


class Loop:
    """One function with a loop: its text, and `run(memory, start, end)`."""

    def __init__(self, r, k):
        self.r, self.k = r, k
        # Slices and rows alone, a short body, and any distance between them: what is asked before the loop.
        self.near = r.random() < 0.4
        self.known = r.random() < (0.3 if self.near else 0.7)
        self.start = r.choice([0, 0, 0, 1, 3]) if self.known else 0
        self.turns = r.choice(TURNS)
        self.long = self.start + self.turns + BESIDE if self.known else 72 + BESIDE
        # Few types in one function: what is of unlike sizes goes by the count of the widest.
        some = r.choice([['f32'], ['f64'], ['i32'], ['u8', 'i32'], ['i16', 'i32'], ['u8', 'u16'], ['f32', 'i32'], ['f32', 'i16'], ['f64', 'f32'],
                         ['i64'], ['i64', 'f64'], ['u32', 'u64'], ['i8', 'u32'], r.sample([*WHOLE, *FLOATS], 3)])
        if self.near:
            some = some[:r.choice([1, 1, 1, 2])]
        self.some = some
        self.arrays = []  # (what it is called, type, where: 'field', 'own', 'slice' or 'row', length)
        for n in range(r.randint(2, 3 if self.near else 4)):
            t = r.choice(some)
            kind = r.choice(['slice', 'row']) if self.near else r.choice(['field'] * 5 + ['own'] * 3 + ['slice'] * (4 if not self.known else 1) + ['row'] * (1 if not self.known else 3))
            name = f'{kind[0]}{n}'
            self.arrays.append((f'r.{name}' if kind == 'field' else name, t, kind, self.long if kind in ('field', 'own') else SLICES))
        self.gave = {t: number(r, t) for t in some}
        self.lets, self.totals, self.lines, self.steps = [], [], [], []
        # What rows have no instruction for, or what has to go in order, is only in some.
        self.plain = self.near or r.random() < 0.65
        for n in range(r.choice([0, 0, 1, 1, 2, 3])):
            t = r.choice([t for t in some if t not in FLOATS] + ['i64', 'i64', 'i32'])
            self.totals.append((f't{n}', t, number(r, t)))
        self.body()

    # Expressions: a text, and what gives its value from the memory and the count.
    def item(self, t):
        mine = [a for a in self.arrays if a[1] == t]
        if not mine:
            return None
        name, _, _, _ = self.r.choice(mine)
        past = 0 if self.plain else self.r.choice([0, 0, 0, 0, 1, 1, 2, 3])
        if self.r.random() < (0.12 if self.near else 0.05):
            past = self.r.randrange(BESIDE)
            return f'{name}[{past}]', lambda m, i: m[name][past]
        return f'{name}[i{f" + {past}" if past else ""}]', lambda m, i: m[name][i + past]

    def expr(self, t, deep):
        r = self.r
        how = r.random()
        if deep == 0 or how < 0.12:
            pick = r.random()
            named = [x for x in self.lets if x[1] == t]
            if named and pick < 0.35:
                name = r.choice(named)[0]
                return name, lambda m, i: m[name]
            if pick < 0.8 and (it := self.item(t)):
                return it
            if t in self.gave and pick < 0.9:
                return f'k{t}', lambda m, i: self.gave[t]
            v = number(r, t)
            return text_of(v, t), lambda m, i: v
        if how < 0.24:
            c, (a, fa), (b, fb) = self.asks(deep - 1), self.expr(t, deep - 1), self.expr(t, deep - 1)
            return f'(if {c[0]} {{ {a} }} else {{ {b} }})', lambda m, i: fa(m, i) if c[1](m, i) else fb(m, i)
        if how < 0.42:
            others = [s for s in self.some if s != t]
            s = r.choice(others) if others else r.choice(['i32', 'u8', 'i16'])
            if self.plain and t not in FLOATS and s in FLOATS and t != 'i32':
                return self.expr(t, deep - 1)
            # No `i64` made an `f32`: Python would round twice. A float is made an `i32` alone, or a whole number of eight bytes.
            if not (t == 'f32' and s in ('i64', 'u64') or s in FLOATS and t not in FLOATS and r.random() < 0.3):
                a, fa = self.expr(s, deep - 1)
                if s not in FLOATS and r.random() < 0.6:  # what goes past its type's end and is made wider
                    (b, fb), was = self.expr(s, 0), fa
                    a, fa = f'({a} +% {b})', lambda m, i: wrap(was(m, i) + fb(m, i), s)
                return f'({a} as {t})', lambda m, i: cast(fa(m, i), s, t)
        a, fa = self.expr(t, deep - 1)
        if t in FLOATS:
            if how < 0.55:
                op = r.choice(['abs', 'sqrt', 'floor', 'ceil', 'trunc', '-'])
                if op == '-':
                    return f'(-{a})', lambda m, i: -fa(m, i)
                f = {'abs': abs, 'sqrt': lambda x: x if x == 0.0 else rnd(math.sqrt(x), t) if x > 0 else math.nan}.get(op) or (lambda x: whole(x, op))
                return f'math.{op}({a})', lambda m, i: f(fa(m, i))
            b, fb = self.expr(t, deep - 1)
            if how < 0.68:
                op = r.choice(['min', 'max'])
                return f'math.{op}({a}, {b})', lambda m, i: least(fa(m, i), fb(m, i), 1.0 if op == 'min' else -1.0)
            op = r.choice('+-*+-*/')
            f = {'+': lambda p, q: p + q, '-': lambda p, q: p - q, '*': lambda p, q: p * q, '/': divided}[op]
            return f'({a} {op} {b})', lambda m, i: rnd(f(fa(m, i), fb(m, i)), t)
        size, _ = WHOLE[t]
        if how < 0.55:
            by, op = r.randrange(1, size), r.choice(['<<', '>>'])
            if self.plain and size == 8:
                op = '<<'
            return f'({a} {op} {by})', lambda m, i: wrap(fa(m, i) << by if op == '<<' else fa(m, i) >> by, t)
        if how < 0.6:
            return f'(~{a})', lambda m, i: wrap(~fa(m, i), t)
        b, fb = self.expr(t, deep - 1)
        if how < 0.7:
            op = r.choice(['min', 'max'])
            return f'math.{op}({a}, {b})', lambda m, i: (min if op == 'min' else max)(fa(m, i), fb(m, i))
        op = r.choice(['+%', '-%', '*%' if size < 64 or not self.plain else '^', '+%', '&', '|', '^'])
        f = {'+%': lambda p, q: p + q, '-%': lambda p, q: p - q, '*%': lambda p, q: p * q, '&': lambda p, q: p & q, '|': lambda p, q: p | q, '^': lambda p, q: p ^ q}[op]
        return f'({a} {op} {b})', lambda m, i: wrap(f(fa(m, i), fb(m, i)), t)

    def asks(self, deep):
        r = self.r
        if deep > 0 and r.random() < 0.25:
            a, b, both = self.asks(deep - 1), self.asks(deep - 1), r.random() < 0.5
            return f'({a[0]} {"&&" if both else "||"} {b[0]})', (lambda m, i: a[1](m, i) and b[1](m, i)) if both else (lambda m, i: a[1](m, i) or b[1](m, i))
        t = r.choice(self.some)
        (a, fa), (b, fb), op = self.expr(t, max(deep - 1, 0)), self.expr(t, 0), r.choice(['<', '<=', '>', '>=', '==', '!='])
        f = {'<': lambda p, q: p < q, '<=': lambda p, q: p <= q, '>': lambda p, q: p > q, '>=': lambda p, q: p >= q, '==': lambda p, q: p == q, '!=': lambda p, q: p != q}[op]
        return f'({a} {op} {b})', lambda m, i: f(fa(m, i), fb(m, i))

    def store(self):
        """An item written: its text, and what does it."""
        r = self.r
        name, t, _, _ = r.choice(self.arrays)
        past = 0 if self.plain else r.choice([0, 0, 0, 0, 0, 1, 2])
        e, fe = self.expr(t, r.randint(1, 3))
        place = f'{name}[i{f" + {past}" if past else ""}]'

        def do(m, i):
            m[name][i + past] = fe(m, i)
        return f'{place} = {e}', do

    def adds(self, to=None, cut=0.15, op=None):
        name, t, first = to or self.r.choice(self.totals)
        if not op and self.r.random() < 0.3:
            return f'{name} = {name} +% 1', lambda m, i: m.update({name: wrap(m[name] + 1, t)})
        e, fe = self.expr(t, self.r.randint(0, 2))
        op = op or self.r.choice(['+%', '+%', '+%', '-%', '^', '|', '&'])
        f = {'+%': lambda p, q: p + q, '-%': lambda p, q: p - q, '^': lambda p, q: p ^ q, '|': lambda p, q: p | q, '&': lambda p, q: p & q}[op]
        # (Now and then cut to another type, which the same total may not be somewhere else.)
        by = self.r.choice([u for u in WHOLE if wrap(first, u) == first] or [t]) if self.r.random() < cut else None
        if by:
            return f'{name} = ({name} {op} {e}) as {by} as {t}', lambda m, i: m.update({name: wrap(wrap(f(m[name], fe(m, i)), by), t)})
        return f'{name} = {name} {op} {e}', lambda m, i: m.update({name: wrap(f(m[name], fe(m, i)), t)})

    def cut_by_halves(self, total, t):
        """A total cut to a type of an item's size in one half of an `if` that asks about such items; the other
        half may cut it so too, or to another sign, or leave it whole."""
        r, (name, wide, first) = self.r, total
        (a, fa), (b, fb), (c, fc) = self.item(t), self.expr(t, 0), self.item(t)
        same = [u for u in WHOLE if WHOLE[u][0] == WHOLE[t][0]]
        fits = [u for u in same if wrap(first, u) == first] or same
        (one, two), limit, op = (r.choice(fits), r.choice(fits + [wide] * 4)), number(r, t), r.choice(['+%', '+%', '^'])
        if r.random() < 0.5:
            one, two = two, one
        put = (lambda p, q: p + q) if op == '+%' else (lambda p, q: p ^ q)

        def do(m, i):
            (f, by) = (fb, one) if fa(m, i) > limit else (fc, two)
            m[name] = wrap(wrap(put(m[name], f(m, i)), by), wide)
        halves = [f'{name} = ({name} {op} {e} as {wide}) as {by} as {wide}' for e, by in ((b, one), (c, two))]
        return f'if {a} > {text_of(limit, t)} {{ {halves[0]} }} else {{ {halves[1]} }}', do

    def body(self):
        r = self.r
        for n in range(r.randint(1, 2 if self.near else 4)):
            how = 0.5 + r.random() / 2 if self.near and n == 0 else r.random()
            if how < 0.25:
                t = r.choice(self.some)
                e, fe = self.expr(t, r.randint(1, 3))
                self.lines.append(f'let v{n} = {e}')
                self.steps.append(lambda m, i, n=n, fe=fe: m.update({f'v{n}': fe(m, i)}))
                self.lets.append((f'v{n}', t))
                continue
            one = lambda: self.adds() if self.totals and r.random() < 0.5 else self.store()
            line, do = one()
            wide = [x for x in self.totals if x[1] in ('i64', 'u64')]
            narrow = [a[1] for a in self.arrays if a[1] in WHOLE and WHOLE[a[1]][0] < 64]
            if wide and narrow and r.random() < 0.2:
                line, do = self.cut_by_halves(r.choice(wide), r.choice(narrow))
                self.lines.append(line)
                self.steps.append(do)
            elif how < 0.5:
                asks, holds = self.asks(r.randint(0, 2))
                other = one() if r.random() < 0.4 else None
                if self.totals and r.random() < 0.25:
                    to = r.choice(self.totals)
                    op = r.choice(['+%', '+%', '^', None])
                    (line, do), other = self.adds(to, 0.7, op), self.adds(to, 0.15, op)
                self.lines.append(f'if {asks} {{ {line} }}' + (f' else {{ {other[0]} }}' if other else ''))
                self.steps.append(lambda m, i, holds=holds, do=do, other=other: do(m, i) if holds(m, i) else other[1](m, i) if other else None)
            else:
                self.lines.append(line)
                self.steps.append(do)

    def text(self):
        k, fields = self.k, [a for a in self.arrays if a[2] == 'field']
        own, slices = [a for a in self.arrays if a[2] == 'own'], [a for a in self.arrays if a[2] in ('slice', 'row')]
        out = [f'type R{k} = {{ ' + ', '.join(f'{a[0][2:]}: [{a[3]}]{a[1]}' for a in fields) + (', ' if fields else '') + 'last: i64 }']
        params = [f'r: *R{k}'] + [f'{a[0]}: {"[]" if a[2] == "slice" else "^"}{a[1]}' for a in slices] + [f'k{t}: {t}' for t in self.some] + ([] if self.known else ['n: i64'])
        head = f'fn turn{k}({", ".join(params)}) {{\n'
        # An array of the function's own is filled from the count, and looked at when all is done.
        for name, t, _, long in own:
            head += f'    var {name}: [{long}]{t} = [{text_of(self.first[name], t)}; {long}]\n'
            head += f'    loop j in 0..{long} {{ {name}[j] = ((j *% 37) & 127) as {t} }}\n'
        for name, t, v in self.totals:
            head += f'    var {name}: {t} = {text_of(v, t)}\n'
        end = self.start + self.turns if self.known else 'n'
        head += f'    loop i in {self.start}..{end} {{\n        ' + '\n        '.join(self.lines) + '\n    }\n'
        for name, t, _, long in own:
            head += f'    io.println_i64(look_{t}({name}[..]))\n'
        for name, t, _ in self.totals:
            head += f'    io.println_i64({name} as i64)\n'
        out.append(head + '}')
        return out

    def run(self, m, n):
        for i in range(self.start, self.start + self.turns if self.known else n):
            for step in self.steps:
                step(m, i)


def look(values, t):
    h = 7
    for v in values:
        b = v if t not in FLOATS else (0x7FF8000000000000 if t == 'f64' else 0x7FC00000) if v != v else bits(v, t)
        h = wrap(((h ^ (b & M64)) * 1099511628211) + 1, 'i64')
    return h


def program(r, _):
    out, main, want = [], [], []
    for t in [*WHOLE, *FLOATS]:
        bit = {'f32': 'math.f32_to_bits(x) as i64', 'f64': 'math.f64_to_bits(x) as i64'}.get(t, 'x as i64')
        out.append(f'fn look_{t}(all: []{t}) -> i64 {{\n    var h: i64 = 7\n    loop x in all {{ h = ((h ^ ({bit})) *% 1099511628211) +% 1 }}\n    return h\n}}')
    for k in range(r.randint(2, 4)):
        f = Loop.__new__(Loop)
        f.first = {}
        Loop.__init__(f, r, k)
        f.first = {a[0]: number(r, a[1]) for a in f.arrays if a[2] == 'own'}
        out += f.text()
        memory = {}
        for a in f.arrays:
            if a[2] == 'field':
                memory[a[0]] = [number(r, a[1]) for _ in range(a[3])]
        fields = [a for a in f.arrays if a[2] == 'field']
        out.append(f'var G{k} = R{k} {{ ' + ', '.join(f'{a[0][2:]}: [{", ".join(text_of(v, a[1]) for v in memory[a[0]])}]' for a in fields) + (', ' if fields else '') + 'last: 77 }')
        # The slices and rows of one type are of one buffer, wherever they lie in it.
        room = f.long + SLICES
        buffers = {}
        for t in sorted({a[1] for a in f.arrays if a[2] in ('slice', 'row')}):
            buffers[t] = [number(r, t) for _ in range(room)]
            out.append(f'var B{k}_{t}: [{room}]{t} = [{", ".join(text_of(v, t) for v in buffers[t])}]')
        for _ in range(10 if f.near else 2 if f.known else 4):
            n = r.choice([0, 1, 2, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 40, 63, 64, 65, 70, r.randint(0, 70)])
            args = [f'&G{k}']
            m = dict(memory)
            for name, t, kind, long in f.arrays:
                if kind in ('slice', 'row'):
                    at = r.randrange(SLICES) if f.near else r.choice([0, 0, 1, 2, 3, 4, 7, 8] + ([16, 17, 33, SLICES - 1] if kind == 'slice' else []))
                    args.append(f'B{k}_{t}[{at}..]' + ('.ptr' if kind == 'row' else ''))
                    m[name] = View(buffers[t], at)
                elif kind == 'own':
                    m[name] = [cast((j * 37) & 127, 'i64', t) for j in range(long)]
            m.update({name: v for name, _, v in f.totals})
            args += [text_of(f.gave[t], t) for t in f.some] + ([] if f.known else [str(n)])
            main.append(f'    turn{k}({", ".join(args)})')
            f.run(m, n)
            want += [look(m[a[0]], a[1]) for a in f.arrays if a[2] == 'own'] + [wrap(m[name], 'i64') for name, _, _ in f.totals]
            for a in fields:
                main.append(f'    io.println_i64(look_{a[1]}(G{k}.{a[0][2:]}[..]))')
                want.append(look(memory[a[0]], a[1]))
            for t, held in buffers.items():
                main.append(f'    io.println_i64(look_{t}(B{k}_{t}[..]))')
                want.append(look(held, t))
            main.append(f'    io.println_i64(G{k}.last)')
            want.append(77)
    src = 'use std.io\nuse std.math\n\n' + '\n\n'.join(out) + '\n\nfn main() {\n' + '\n'.join(main) + '\n}\n'
    return src, want


class View:
    """A slice of a list."""

    def __init__(self, held, at):
        self.held, self.at = held, at

    def __getitem__(self, i):
        return self.held[self.at + i]

    def __setitem__(self, i, v):
        self.held[self.at + i] = v


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=8001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('p', a.strata, a.out, a.count, a.seed, program, compare_lines, debug_every=10) else 0)


if __name__ == '__main__':
    main()
