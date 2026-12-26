"""Differential fuzzer for the parts of an expression: arrays, tuples, records, choices, optionals and
results made where they are used, of parts that act (each writes down its number, and some change what
an earlier part read), and then only one part of them asked for; at run time and worked out when
compiling, by a Python interpreter as the oracle. Each part must act once, in the order written."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402


def wrap(v):
    v &= (1 << 64) - 1
    return v - (1 << 64) if v >> 63 else v


class Bad(Exception):
    pass


class Env:
    """What the program has: the log of what acted, a number and rows that parts change."""

    def __init__(self):
        self.log, self.g, self.rows = 0, 3, [(1, 2), (3, 4), (5, 6)]

    def note(self, k):
        self.log = wrap(self.log * 31 + k)
        return k


HEAD = '''use std.io

type Rec = { a: i64, row: [2]i64, b: i64 }

type Choice =
    | None
    | One(i64)
    | Two(i64, i64)
    | Row([2]i64)

type Bad =
    | No

type World = { log: i64, g: i64, rows: [3][2]i64 }

fn note(w: *World, k: i64) -> i64 {
    w.log = w.log *% 31 +% k
    return k
}
// Changes the number that `w.g` reads.
fn bump(w: *World, k: i64) -> i64 {
    w.g = w.g +% note(w, k)
    return w.g
}
// Changes a row that `w.rows[...]` reads.
fn poke(w: *World, k: i64) -> i64 {
    w.rows[k & 1][0] = w.rows[k & 1][0] +% note(w, k)
    return k
}
fn row(w: *World, x: i64) -> [2]i64 { return [x, note(w, 5)] }
fn rec(w: *World, x: i64) -> Rec { return Rec { a: x, row: [x, 7], b: note(w, 6) } }
fn pair(w: *World, x: i64) -> (i64, [2]i64) { return (note(w, 8), [x, x]) }
fn some(w: *World, x: i64) -> ?i64 {
    if note(w, 9) != 9 || (x & 1) == 0 { return null }
    return x
}
fn may(w: *World, x: i64) -> i64 ! Bad {
    if note(w, 4) != 4 || (x & 3) == 0 { return err(Bad.No) }
    return ok(x)
}
fn may_row(w: *World, x: i64) -> [2]i64 ! Bad {
    if note(w, 3) != 3 || (x & 3) == 1 { return err(Bad.No) }
    return ok([x, 1])
}
fn at(w: *World, x: i64) -> *[2]i64 { return &w.rows[note(w, x & 1)] }
fn three(a: i64, b: [2]i64, c: i64) -> i64 { return a +% b[1] *% c }
'''


class Gen:
    def __init__(self, rng):
        self.rng = rng
        self.names = 0

    def number(self, d):
        r = self.rng
        k = r.randint(1, 9)
        plain = [
            (str(k), lambda e: k),
            ('w.g', lambda e: e.g),
            (f'note(w, {k})', lambda e: e.note(k)),
            (f'note(w, {k})', lambda e: e.note(k)),
            (f'bump(w, {k})', lambda e: self.bump(e, k)),
            (f'poke(w, {k})', lambda e: self.poke(e, k)),
        ]
        if d <= 0:
            return r.choice(plain)
        how = r.randrange(17)
        if how == 0:
            return r.choice(plain)
        if how in (1, 2):
            (x, fx), (y, fy) = self.number(d - 1), self.number(d - 1)
            op, f = r.choice([('+%', lambda a, b: a + b), ('-%', lambda a, b: a - b), ('*%', lambda a, b: a * b), ('^', lambda a, b: a ^ b), ('&', lambda a, b: a & b), ('|', lambda a, b: a | b)])
            return f'({x} {op} {y})', lambda e: wrap(f(fx(e), fy(e)))
        if how in (3, 4):
            x, _, where = self.row(d - 1)
            i, fi = self.number(d - 1)

            def item(e):
                read = where(e)
                j = fi(e) & 1
                return read(e)[j]
            return f'{x}[{i} & 1]', item
        if how in (5, 6):
            x, _, where = self.row(d - 1)

            def length(e):
                where(e)
                return 2
            return f'{x}.len', length
        if how == 7:
            x, fx = self.pair(d - 1)
            return f'{x}.0', lambda e: fx(e)[0]
        if how == 8:
            x, fx = self.rec(d - 1)
            f = r.choice('ab')
            return f'{x}.{f}', lambda e: fx(e)[0 if f == 'a' else 2]
        if how in (9, 10):
            x, fx = self.choice(d - 1)
            return f'({x} as i64)', lambda e: fx(e)[0]
        if how == 11:
            x, fx = self.choice(d - 1)
            v = self.name()
            (y, fy), (z, fz) = self.number(d - 1), self.number(0)

            def matched(e):
                c = fx(e)
                return {1: lambda: c[1], 2: lambda: c[2]}[c[0]]() if c[0] in (1, 2) else fy(e) if c[0] == 0 else fz(e)
            return f'(match {x} {{ None => {y}, One({v}) => {v}, Two(_, {v}) => {v}, Row(_) => {z} }})', matched
        if how == 12:
            x, fx = self.some(d - 1)
            v = self.name()
            y, fy = self.number(d - 1)

            def held(e):
                o = fx(e)
                return fy(e) if o is None else o
            return f'(match {x} {{ null => {y}, {v} => {v} }})', held
        if how == 13:
            x, fx = self.number(d - 1)
            y, fy = self.number(d - 1)
            return f'(may(w, {x}) catch {y})', lambda e: self.caught(lambda: self.may(e, fx(e)), lambda: fy(e))
        if how == 14:
            c, fc = self.flag(d - 1)
            (x, fx), (y, fy) = self.number(d - 1), self.number(d - 1)
            return f'(if {c} {{ {x} }} else {{ {y} }})', lambda e: fx(e) if fc(e) else fy(e)
        if how == 15:
            (x, fx), (y, fy), (z, fz) = self.number(d - 1), self.value_row(d - 1), self.number(d - 1)
            return f'three({x}, {y}, {z})', lambda e: (lambda a, b, c: wrap(a + b[1] * c))(fx(e), fy(e), fz(e))
        c, fc = self.flag(d - 1)
        return f'({c} as i64)', lambda e: int(fc(e))

    def name(self):
        self.names += 1
        return f'v{self.names}'

    @staticmethod
    def bump(e, k):
        e.note(k)
        e.g = wrap(e.g + k)
        return e.g

    @staticmethod
    def poke(e, k):
        e.note(k)
        a, b = e.rows[k & 1]
        e.rows[k & 1] = (wrap(a + k), b)
        return k

    @staticmethod
    def may(e, x):
        e.note(4)
        if x & 3 == 0:
            raise Bad
        return x

    @staticmethod
    def may_row(e, x):
        e.note(3)
        if x & 3 == 1:
            raise Bad
        return (x, 1)

    @staticmethod
    def caught(f, other):
        try:
            return f()
        except Bad:
            return other()

    def row(self, d):
        """A row: its text, its value, and what finds it: that gives what reads it, then or later."""
        r = self.rng
        how = r.randrange(9) if d > 0 else r.randrange(3)

        def made(x, f):
            def where(e):
                v = f(e)
                return lambda _: v
            return x, f, where

        def placed(x, find):
            def where(e):
                i = find(e)
                return lambda later: later.rows[i]
            return x, lambda e: where(e)(e), where
        if how in (0, 3):
            (x, fx), (y, fy) = self.number(d - 1), self.number(d - 1)
            return made(f'[{x}, {y}]', lambda e: (fx(e), fy(e)))
        if how in (1, 4):
            i, fi = self.number(d - 1)
            return placed(f'w.rows[{i} & 1]', lambda e: fi(e) & 1)
        x, fx = self.number(d - 1)
        if how == 2:
            return made(f'[{x}; 2]', lambda e: (fx(e),) * 2)
        if how == 5:
            return made(f'row(w, {x})', lambda e: (lambda v: (v, e.note(5)))(fx(e)))
        if how == 6:
            return placed(f'at(w, {x})', lambda e: e.note(fx(e) & 1))
        if how == 7:
            y, fy = self.value_row(d - 1)
            return made(f'(may_row(w, {x}) catch {y})', lambda e: self.caught(lambda: self.may_row(e, fx(e)), lambda: fy(e)))
        y, fy = self.rec(d - 1) if r.random() < 0.5 else (None, None)
        if y:
            return made(f'{y}.row', lambda e: fy(e)[1])
        y, fy = self.pair(d - 1)
        return made(f'{y}.1', lambda e: fy(e)[1])

    def value_row(self, d):
        x, fx, _ = self.row(d)
        # Of `*[2]i64` the value is asked for.
        return (f'{x}.*' if x.startswith('at(') else x), fx

    def pair(self, d):
        x, fx = self.number(d - 1)
        if self.rng.random() < 0.4:
            return f'pair(w, {x})', lambda e: (lambda v: (e.note(8), (v, v)))(fx(e))
        y, fy = self.value_row(d - 1)
        return f'({x}, {y})', lambda e: (fx(e), fy(e))

    def rec(self, d):
        x, fx = self.number(d - 1)
        if self.rng.random() < 0.4:
            return f'rec(w, {x})', lambda e: (lambda v: (v, (v, 7), e.note(6)))(fx(e))
        (y, fy), (z, fz) = self.value_row(d - 1), self.number(d - 1)
        parts = [('a', x, fx, 0), ('row', y, fy, 1), ('b', z, fz, 2)]
        self.rng.shuffle(parts)

        def made(e):
            out = [None] * 3
            for _, _, f, i in parts:
                out[i] = f(e)
            return tuple(out)
        return f'Rec {{ {", ".join(f"{n}: {t}" for n, t, _, _ in parts)} }}', made

    def choice(self, d):
        r = self.rng
        how = r.randrange(5)
        if how == 0:
            return 'Choice.None', lambda e: (0,)
        if how == 1:
            x, fx = self.number(d - 1)
            return f'Choice.One({x})', lambda e: (1, fx(e))
        if how == 2:
            (x, fx), (y, fy) = self.number(d - 1), self.number(d - 1)
            return f'Choice.Two({x}, {y})', lambda e: (2, fx(e), fy(e))
        if how == 3 or d <= 0:
            x, fx = self.value_row(d - 1)
            return f'Choice.Row({x})', lambda e: (3, fx(e))
        c, fc = self.flag(d - 1)
        (x, fx), (y, fy) = self.choice(d - 1), self.choice(d - 1)
        return f'(if {c} {{ {x} }} else {{ {y} }})', lambda e: fx(e) if fc(e) else fy(e)

    def some(self, d):
        x, fx = self.number(d - 1)

        def value(e):
            v = fx(e)
            e.note(9)
            return v if v & 1 else None
        return f'some(w, {x})', value

    def flag(self, d):
        r = self.rng
        how = r.randrange(9)
        same = {0: self.value_row, 1: self.pair, 2: self.rec, 3: self.choice}.get(how) if d > 0 else None
        if same:
            (x, fx), (y, fy) = same(d - 1), same(d - 1)
            not_ = r.random() < 0.3
            # A record ends in a brace, which would open the block of an `if`.
            return f'(({x}) {"!=" if not_ else "=="} ({y}))', lambda e: (fx(e) == fy(e)) != not_
        if how == 4 and d > 0:
            x, fx = self.some(d - 1)
            return f'({x} == null)', lambda e: fx(e) is None
        if how in (5, 6) and d > 0:
            (x, fx), (y, fy) = self.flag(d - 1), self.flag(d - 1)
            if how == 5:
                return f'({x} && {y})', lambda e: fx(e) and fy(e)
            return f'({x} || {y})', lambda e: fx(e) or fy(e)
        (x, fx), (y, fy) = self.number(d - 1), self.number(d - 1)
        op, f = r.choice([('<', lambda a, b: a < b), ('==', lambda a, b: a == b), ('>=', lambda a, b: a >= b)])
        return f'({x} {op} {y})', lambda e: f(fx(e), fy(e))


def program(rng):
    g = Gen(rng)
    env, body, want = Env(), [], []
    for i in range(8):
        x, fx = g.number(rng.choice([2, 3, 3, 4]))
        body.append(f'fn part{i}(w: *World) -> i64 {{ return {x} }}')
        want += [fx(env), env.log]
    calls = '\n'.join(f'    out[{2 * i}] = part{i}(&w)\n    out[{2 * i + 1}] = w.log' for i in range(8))
    text = '\n'.join(body)
    src = f'''{HEAD}
{text}

fn all() -> [16]i64 {{
    var w = World {{ log: 0, g: 3, rows: [[1, 2], [3, 4], [5, 6]] }}
    var out: [16]i64 = [0; 16]
{calls}
    return out
}}

let WHEN_COMPILING: [16]i64 = all()

fn main() {{
    let now = all()
    loop i in 0..16 {{ io.println_i64(now[i]) }}
    loop i in 0..16 {{ io.println_i64(WHEN_COMPILING[i]) }}
}}
'''
    return src, want + want


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_parts')
    a = ap.parse_args()
    sys.exit(1 if fuzz('p', a.strata, a.out, a.count, a.seed, lambda rng, _: program(rng), compare_lines) else 0)
