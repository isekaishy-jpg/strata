"""Differential fuzzer for loops of a few turns whose number is known, which the compiler writes out turn
by turn: left from the middle by `break`, `return` or for an outer loop, with what a turn worked out read
after it is left; over arrays in the frame, whose addresses are handed to functions, small arrays worked
as rows, and records; run by a Python interpreter as the oracle."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402


def wrap(v):
    v &= (1 << 64) - 1
    return v - (1 << 64) if v >> 63 else v


class Leave(Exception):
    """A `break` or `continue`, with the loop it is for."""

    def __init__(self, what, loop):
        self.what, self.loop = what, loop


class Return(Exception):
    pass


class Prog:
    def __init__(self, rng):
        self.rng = rng
        # Up to three of `f64` come back from a call in registers, and are kept there.
        self.n = rng.choice([2, 3, 3, 3, 3, 3, 4, 5, 6, 7, 8])
        self.float = rng.choice(['f32', 'f64', 'f64', 'f64'])
        self.loops = []
        # What a turn has worked out so far, by the names in scope: whole numbers, and floats.
        self.ints = []
        self.made = 0
        # Most are small: a loop that is long written out stays a loop.
        self.small = rng.random() < 0.75

    def name(self, what):
        self.made += 1
        return f'{what}{self.made}'

    # A place in an array of `n`: (text, eval).
    def index(self):
        r = self.rng
        whole = [c for c, turns in self.loops if turns <= self.n]
        if whole and r.random() < 0.7:
            c = r.choice(whole)
            return c, lambda e: e[c]
        if self.loops and r.random() < 0.6:
            c, d = r.choice(self.loops)[0], r.randint(0, 3)
            return f'({c} + {d}) % {self.n}', lambda e: (e[c] + d) % self.n
        k = r.randrange(self.n)
        return str(k), lambda e: k

    # A whole number: (text, eval).
    def value(self, d=1):
        r = self.rng
        k = r.random()
        if d <= 0 or k < 0.35:
            v = r.choice(self.ints + self.ints + [c for c, _ in self.loops] + ['s', 't'])
            return v, lambda e: e[v]
        if k < 0.45:
            c = r.choice([0, 1, 2, 5, 100])
            return str(c), lambda e: c
        if k < 0.62:
            x, fx = self.index()
            v = r.choice(['a', 'd', 'd', 'own'])
            if v == 'own':
                f = r.choice(['k', 'v'])
                return f'own[{x}].{f}', lambda e: e['own'][fx(e)][f]
            return f'{v}[{x}]', lambda e: e[v][fx(e)]
        if k < 0.72:
            x, fx = self.index()
            f = r.choice(['k', 'v'])
            return f'recs[{x}].{f}', lambda e: e['recs'][fx(e)][f]
        if k < 0.8:
            x, fx = self.index()
            v = r.choice(['b', 'c', 'low', 'sum'])
            return f'({v}[{x}] as i64)', lambda e: int(e[v][fx(e)])
        x, fx = self.value(d - 1)
        y, fy = self.value(d - 1)
        op, f = r.choice([('+%', lambda p, q: p + q), ('-%', lambda p, q: p - q), ('*% 3 +%', lambda p, q: p * 3 + q), ('^', lambda p, q: p ^ q)])
        return f'({x} {op} {y})', lambda e: wrap(f(fx(e), fy(e)))

    def cond(self):
        r = self.rng
        if self.loops and r.random() < 0.35:
            # At one turn, or none.
            c, k = r.choice(self.loops)[0], r.randint(0, 8)
            return f'{c} == {k}', lambda e: e[c] == k
        if r.random() < 0.3:
            x, fx = self.index()
            v, w = r.sample(['b', 'c', 'low', 'sum'], 2)
            return f'{v}[{x}] < {w}[{x}]', lambda e: e[v][fx(e)] < e[w][fx(e)]
        (x, fx), (y, fy) = self.value(), self.value(0)
        op, f = r.choice([('<', lambda p, q: p < q), ('==', lambda p, q: p == q), ('>=', lambda p, q: p >= q), ('!=', lambda p, q: p != q)])
        return f'{x} {op} {y}', lambda e: f(fx(e), fy(e))

    def block(self, depth, count, ind):
        """Statements in a scope of their own."""
        held = len(self.ints)
        each = [self.stmt(depth, ind) for _ in range(count)]
        del self.ints[held:]

        def run(e):
            for _, f in each:
                f(e)
        return [line for lines, _ in each for line in lines], run

    def note(self, ind):
        """What is in scope added to `s`, some of it by a call the compiler does not see into."""
        r = self.rng
        x, fx = self.value(r.choice([0, 1, 2]))
        if r.random() < 0.5:
            def called(e):
                e['s'] = wrap(e['s'] * 7 + fx(e))
            return [f'{"    " * ind}s = mix(s, {x})'], called

        def added(e):
            e['s'] = wrap(e['s'] * 5 + fx(e))
        return [f'{"    " * ind}s = s *% 5 +% {x}'], added

    def stmt(self, depth, ind):
        r = self.rng
        pad = '    ' * ind
        k = r.random()
        if k < 0.22:
            x, fx = self.value(r.choice([1, 1, 2]))
            v = self.name('v')
            self.ints.append(v)

            def let(e):
                e[v] = fx(e)
            return [f'{pad}let {v} = {x}'], let
        if k < 0.34:
            return self.note(ind)
        if k < 0.42:
            x, fx = self.index()
            y, fy = self.value()

            def store(e):
                e['a'][fx(e)] = fy(e)
            return [f'{pad}a[{x}] = {y}'], store
        if k < 0.5:
            x, fx = self.index()

            def touched(e):
                i = fx(e)
                e['a'][i] = wrap(e['a'][i] * 3 + 1)
                e['t'] = wrap(e['t'] + e['a'][0])
            return [f'{pad}t = t +% touch({r.choice(["a[..]", f"a[0..{self.n}]"])}, {x})'], touched
        if k < 0.56:
            # Rows made again from what they were made of, one number of that changed.
            x, fx = self.index()
            y, fy = self.value(0)

            def again(e):
                e['b'][fx(e)] = float(fy(e) & 7)
                e['low'] = [min(p, q) for p, q in zip(e['b'], e['c'])]
                e['sum'] = [p * q + p for p, q in zip(e['b'], e['c'])]
            return [f'{pad}b[{x}] = small({y})', f'{pad}low = math.min(b, c)', f'{pad}sum = b * c + b'], again
        if k < 0.62:
            x, fx = self.index()
            y, fy = self.value(0)
            v = self.name('r')

            def rec(e):
                e['recs'][fx(e)]['v'] = wrap(e['recs'][fx(e)]['v'] + fy(e))
            return [f'{pad}let {v} = &recs[{x}]', f'{pad}{v}.v = {v}.v +% {y}'], rec
        if k < 0.88 and self.loops:
            c, fc = self.cond()
            held = len(self.ints)
            each = [self.note(ind + 1) for _ in range(r.choice([0, 1, 1, 2, 4]))]
            del self.ints[held:]
            to = r.choice(self.loops)[0] if r.random() < 0.4 else self.loops[-1][0]
            what = r.choice(['break', 'break', 'continue', 'return'])
            away = f'return done(s, t, a[..], recs[..])' if what == 'return' else what if to == self.loops[-1][0] else f"{what} '{to}"

            def leave(e):
                if fc(e):
                    for _, f in each:
                        f(e)
                    raise Return() if what == 'return' else Leave(what, to)
            return [f'{pad}if {c} {{'] + [line for lines, _ in each for line in lines] + [f'{pad}    {away}', f'{pad}}}'], leave
        if depth <= 0 or k < 0.92:
            c, fc = self.cond()
            lines, run = self.block(0, r.randint(1, 2), ind + 1)

            def either(e):
                if fc(e):
                    run(e)
            return [f'{pad}if {c} {{'] + lines + [f'{pad}}}'], either
        return self.loop(depth, ind)

    def found(self, ind):
        """The body most such loops have: something read or worked out for this turn, tested, and read
        again once the loop is left."""
        r = self.rng
        pad = '    ' * ind
        lines, runs, had = [], [], []
        for _ in range(r.randint(1, 3)):
            v = self.name('w')
            x, fx = self.index() if r.random() < 0.3 else (self.loops[-1][0],) * 2 if self.loops[-1][1] <= self.n else self.index()
            if fx is x:
                fx = (lambda c: lambda e: e[c])(x)
            pick = r.random()
            if pick < 0.45:
                of = r.choice(['low', 'low', 'sum', 'b', 'c'])
                lines.append(f'{pad}let {v} = {of}[{x}]')
                runs.append((v, lambda e, of=of, fx=fx: e[of][fx(e)]))
                had.append((f'({v} as i64)', lambda e, v=v: int(e[v])))
            elif pick < 0.6:
                lines.append(f'{pad}let {v} = math.min(b[{x}], c[{x}])')
                runs.append((v, lambda e, fx=fx: min(e['b'][fx(e)], e['c'][fx(e)])))
                had.append((f'({v} as i64)', lambda e, v=v: int(e[v])))
            elif pick < 0.75:
                y, fy = self.value(0)
                lines.append(f'{pad}let {v} = mix({y}, d[{x}])')
                runs.append((v, lambda e, fx=fx, fy=fy: wrap(fy(e) * 7 + e['d'][fx(e)])))
                had.append((v, lambda e, v=v: e[v]))
            else:
                of, f = r.choice([('d', None), ('a', None), ('own', 'k'), ('own', 'v'), ('recs', 'v')])
                lines.append(f'{pad}let {v} = {of}[{x}]' + (f'.{f}' if f else ''))
                runs.append((v, lambda e, of=of, f=f, fx=fx: e[of][fx(e)][f] if f else e[of][fx(e)]))
                had.append((v, lambda e, v=v: e[v]))
        # An address handed out at every turn, and once more after: of `ids`, nowhere else.
        hand = r.choice([None, None, 't = t +% touch(a[..], 0)', 't = t *% 3 +% pick(ids[..], 1)', 't = t *% 3 +% pick(part, 1)', 't = t *% 3 +% pick(part, 1)'])
        if hand and 'part' in hand:
            lines.append(f'{pad}let part = ids[0..{self.n}]')
        if hand:
            lines.append(pad + hand)

            def touched(e):
                if 'pick' in hand:
                    e['t'] = wrap(e['t'] * 3 + e['ids'][1])
                    return
                e['a'][0] = wrap(e['a'][0] * 3 + 1)
                e['t'] = wrap(e['t'] + e['a'][0])
        else:
            def touched(e):
                pass
        again = touched if r.random() < 0.7 else lambda e: None
        (x, fx), (y, fy) = r.choice(had), r.choice(had + [self.value(0), self.value(1)])
        op, f = r.choice([('<', lambda p, q: p < q), ('==', lambda p, q: p == q), ('!=', lambda p, q: p != q), ('>', lambda p, q: p > q)])
        notes = [r.choice(had) for _ in range(r.randint(1, 5))] + [(self.loops[-1][0], lambda e, c=self.loops[-1][0]: e[c])]
        what = r.choice(['break', 'break', 'return'])
        lines.append(f'{pad}if {x} {op} {y} {{')
        lines += [f'{pad}    {hand}'] if again is touched and hand else []
        lines += [f'{pad}    s = mix(s, {text})' for text, _ in notes]
        lines += [f"{pad}    {'return done(s, t, a[..], recs[..])' if what == 'return' else what}", f'{pad}}}']

        def run(e):
            for v, g in runs:
                e[v] = g(e)
            touched(e)
            if f(fx(e), fy(e)):
                again(e)
                for _, g in notes:
                    e['s'] = wrap(e['s'] * 7 + g(e))
                raise Return() if what == 'return' else Leave(what, self_loop)
        self_loop = self.loops[-1][0]
        return lines, run

    def loop(self, depth, ind):
        r = self.rng
        pad = '    ' * ind
        c = self.name('i')
        turns = r.choice([1, 2, 3, 4, 5, 6, 7, 8, self.n, self.n, self.n])
        first = r.choice([0, 0, 0, 1])
        by_hand = r.random() < 0.3
        self.loops.append((c, first + turns))
        lines, body = self.found(ind + 1) if r.random() < (0.8 if self.small else 0.4) else self.block(depth - 1, r.randint(1, 3) if self.small else r.randint(2, 5), ind + 1)
        self.loops.pop()
        # A loop that counts by hand has to add its one before it goes on.
        by_hand = by_hand and not any('continue' in line for line in lines)
        if by_hand:
            head = [f'{pad}var {c}: i64 = {first}', f"{pad}'{c}: loop {c} < {first + turns} {{"]
            lines = head + lines + [f'{pad}    {c} += 1', f'{pad}}}', f'{pad}s = s ^ {c}']
        else:
            lines = [f"{pad}'{c}: loop {c} in {first}{f'..={first + turns - 1}' if turns and self.rng.random() < 0.5 else f'..{first + turns}'} {{"] + lines + [f'{pad}}}']

        def run(e):
            e[c] = first
            while e[c] < first + turns:
                try:
                    body(e)
                except Leave as l:
                    if l.loop != c:
                        raise
                    if l.what == 'break':
                        break
                e[c] += 1
            if by_hand:
                e['s'] ^= e[c]
        return lines, run


def program(rng):
    p = Prog(rng)
    n = p.n
    parts = [p.loop(rng.choice([0, 1]) if p.small else 2, 1) for _ in range(rng.choice([1, 1, 1, 2]) if p.small else rng.randint(1, 3))]
    seed = rng.randint(0, 50)
    b = [float((i * 5 + seed * 7) % 13 - 4) for i in range(n)]
    c = [float((i * 5 + (seed + 1) * 7) % 13 - 4) for i in range(n)]
    e = {'s': 1, 't': 5, 'a': [i * 7 - 3 for i in range(n)], 'b': b, 'c': c, 'recs': [{'k': i * 2, 'v': 9 - i} for i in range(n)]}
    e['d'] = [seed * (i + 2) - i for i in range(n)]
    e['ids'] = [100 * i + 100 for i in range(n)]
    e['own'] = [{'k': seed + i, 'v': i * 3} for i in range(n)]
    e['low'] = [min(x, y) for x, y in zip(b, c)]
    e['sum'] = [x * y + x for x, y in zip(b, c)]
    try:
        for _, run in parts:
            run(e)
    except Return:
        pass
    total = wrap(e['s'] * 31 + e['t'])
    for i in range(n):
        total = wrap(total * 31 + e['a'][i])
        total = wrap(total * 31 + e['recs'][i]['v'])
    body = '\n'.join(line for lines, _ in parts for line in lines)
    src = f'''use std.io
use std.math

type Rec = {{ k: i64, v: i64 }}

fn mix_in(s: i64, x: i64) -> i64 {{ return s *% 7 +% x }}
var mix: fn(i64, i64) -> i64 = mix_in

fn touch_one(a: []i64, i: i64) -> i64 {{
    a[i] = a[i] *% 3 +% 1
    return a[0]
}}
var touch: fn([]i64, i64) -> i64 = touch_one

fn pick_one(ids: []i64, i: i64) -> i64 {{ return ids[i] }}
var pick: fn([]i64, i64) -> i64 = pick_one

fn small(x: i64) -> {p.float} {{ return (x & 7) as {p.float} }}

fn values(seed: i64) -> [{n}]{p.float} {{
    var v: [{n}]{p.float} = [0.0; {n}]
    loop i in 0..{n} {{ v[i] = ((i * 5 + seed * 7) % 13 - 4) as {p.float} }}
    return v
}}

fn done(s: i64, t: i64, a: []i64, recs: []Rec) -> i64 {{
    var total = s *% 31 +% t
    loop i in 0..{n} {{
        total = total *% 31 +% a[i]
        total = total *% 31 +% recs[i].v
    }}
    return total
}}

fn work(seed: i64) -> i64 {{
    var s: i64 = 1
    var t: i64 = 5
    var a: [{n}]i64 = [{", ".join(str(i * 7 - 3) for i in range(n))}]
    var recs: [{n}]Rec = [{", ".join(f"Rec {{ k: {i * 2}, v: {9 - i} }}" for i in range(n))}]
    let d: [{n}]i64 = [{", ".join(f"seed * {i + 2} - {i}" for i in range(n))}]
    let own: [{n}]Rec = [{", ".join(f"Rec {{ k: seed + {i}, v: {i * 3} }}" for i in range(n))}]
    let ids: [{n}]i64 = [{", ".join(str(100 * i + 100) for i in range(n))}]
    var b = values(seed)
    let c = values(seed + 1)
    var low = math.min(b, c)
    var sum = b * c + b
{body}
    return done(s, t, a[..], recs[..])
}}
var held: fn(i64) -> i64 = work

fn main() {{
    io.println_i64(held({seed}))
    io.println_i64(work({seed}))
}}
'''
    return src, [total, total]


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=100)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_turns')
    a = ap.parse_args()
    sys.exit(1 if fuzz('p', a.strata, a.out, a.count, a.seed, lambda rng, _: program(rng), compare_lines) else 0)
