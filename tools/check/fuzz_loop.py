"""Differential fuzzer for loops over memory: records of any size and plain arrays reached through
pointers, rows and columns (`y * w + x`), counts used as indexes and as numbers, copies whose places
overlap, bytes put together and taken apart, pure calls, and ways out of the middle; run by a Python
interpreter as the oracle."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

TYPES = {'i8': (8, True), 'i16': (16, True), 'i32': (32, True), 'i64': (64, True),
         'u8': (8, False), 'u16': (16, False), 'u32': (32, False), 'u64': (64, False)}
ITEMS = 64


def wrap(v, t='i64'):
    bits, signed = TYPES[t]
    v &= (1 << bits) - 1
    return v - (1 << bits) if signed and v >> (bits - 1) else v


def upto(r, hi):
    """The end of a range, now and then with its last number in it."""
    return f'..=({hi}) - 1' if r.random() < 0.5 else f'..{hi}'


class Outside(Exception):
    """An index no array has: the program is not one to run, and another is made."""


class Out(Exception):
    """A `break` or a `continue`, with which and of how many loops."""

    def __init__(self, what):
        self.what = what


class Prog:
    def __init__(self, rng):
        self.rng = rng
        self.fields = {f'f{k}': rng.choice(list(TYPES)) for k in range(rng.randint(1, 7))}
        self.other = {f'g{k}': rng.choice(['i64', 'i64', 'i32', 'u8']) for k in range(rng.randint(1, 5))}
        self.word = rng.choice(['i64', 'i32', 'u32', 'i16', 'u64'])
        self.counts = []
        self.made = 0
        self.turns = 0

    # An index: (text, eval), of what is in scope and small.
    def index(self):
        r = self.rng
        i = r.choice(self.counts) if self.counts else 'k'
        j = r.choice(self.counts) if self.counts else 'm'
        c = r.choice([0, 1, 2, 3, 4, 7])
        of = [
            (i, lambda e: e[i]), (i, lambda e: e[i]), (i, lambda e: e[i]),
            (f'{i} + {c}', lambda e: e[i] + c),
            (f'{i} + k', lambda e: e[i] + e['k']),
            (f'{i} + {j}', lambda e: e[i] + e[j]),
            (f'{i} * w + {j}', lambda e: e[i] * e['w'] + e[j]),
            (f'{i} * w + {j}', lambda e: e[i] * e['w'] + e[j]),
            (f'({i} + {c}) * w + {j}', lambda e: (e[i] + c) * e['w'] + e[j]),
            (f'n - 1 - {i}', lambda e: e['n'] - 1 - e[i]),
            (f'{i} * 3 + {c}', lambda e: e[i] * 3 + c),
            (f'({i} * w + {j}) * 2 + 1', lambda e: (e[i] * e['w'] + e[j]) * 2 + 1),
        ]
        return r.choice(of)

    def place(self, text=None):
        """Something in memory: (text, type, where(env) -> (array, index, field))."""
        r = self.rng
        x, fx = text or self.index()

        def at(e, size=ITEMS):
            i = fx(e)
            if not 0 <= i < size:
                raise Outside()
            return i
        pick = r.random()
        if pick < 0.4:
            f = r.choice(list(self.fields))
            return f'p[{x}].{f}', self.fields[f], lambda e: (e['p'], at(e), f)
        if pick < 0.6:
            f = r.choice(list(self.other))
            return f'q[{x}].{f}', self.other[f], lambda e: (e['q'], at(e), f)
        if pick < 0.8:
            return f'a[{x}]', self.word, lambda e: (e['a'], at(e), None)
        return f'b[{x}]', 'u8', lambda e: (e['b'], at(e), None)

    @staticmethod
    def get(at):
        array, i, f = at
        return array[i] if f is None else array[i][f]

    @staticmethod
    def put(at, v):
        array, i, f = at
        if f is None:
            array[i] = v
        else:
            array[i][f] = v

    # A number, an `i64`: (text, eval).
    def value(self, d):
        r = self.rng
        k = r.random()
        if d <= 0 or k < 0.2:
            v = r.choice(self.counts + ['s', 't', 'k', 'n', 'w'])
            return v, lambda e: e[v]
        if k < 0.55:
            x, t, at = self.place()
            return (x if t == 'i64' else f'({x} as i64)'), lambda e: wrap(self.get(at(e)))
        if k < 0.62:
            c = r.choice([0, 1, 3, 8, 255, 1 << 40])
            return str(c), lambda e: c
        if k < 0.72:
            x, fx = r.choice([self.value(0), (str(r.randint(0, 20)),) * 2])
            if fx is x:
                c = int(x)
                return f'g({x})', lambda e: g(c)
            return f'g({x})', lambda e: g(fx(e))
        if k < 0.8:
            x, fx = self.index()
            many = r.choice([2, 4])

            def bytes_at(e):
                i = fx(e)
                if i < 0 or i + many > ITEMS:
                    raise Outside()
                return sum(e['b'][i + j] << (8 * j) for j in range(many))
            parts = [f'((b[{x} + {j}] as i64) << {8 * j})' for j in range(many)]
            return '(' + ' | '.join(parts) + ')', bytes_at
        op = r.choice(['+%', '-%', '*%', '&', '|', '^'])
        a, fa = self.value(d - 1)
        b, fb = self.value(d - 1)
        f = {'+%': lambda x, y: x + y, '-%': lambda x, y: x - y, '*%': lambda x, y: x * y,
             '&': lambda x, y: x & y, '|': lambda x, y: x | y, '^': lambda x, y: x ^ y}[op]
        return f'({a} {op} {b})', lambda e: wrap(f(fa(e), fb(e)))

    def cond(self):
        a, fa = self.value(1)
        b, fb = self.value(0)
        op, f = self.rng.choice([('<', lambda x, y: x < y), ('==', lambda x, y: x == y), ('>=', lambda x, y: x >= y), ('!=', lambda x, y: x != y)])
        return f'{a} {op} {b}', lambda e: f(fa(e), fb(e))

    def stmts(self, depth, n, ind):
        all_of = [self.stmt(depth, ind) for _ in range(n)]

        def run(e):
            for _, f in all_of:
                f(e)
        return [line for lines, _ in all_of for line in lines], run

    def stmt(self, depth, ind):
        r = self.rng
        pad = '    ' * ind
        k = r.random()
        if k < 0.25:
            v = r.choice(['s', 's', 't'])
            x, fx = self.value(2)
            op, f = r.choice([('+%', lambda a, b: a + b), ('^', lambda a, b: a ^ b), ('*% 3 +%', lambda a, b: a * 3 + b)])

            def add(e):
                e[v] = wrap(f(e[v], fx(e)))
            return [f'{pad}{v} = {v} {op} {x}'], add
        if k < 0.45:
            x, t, at = self.place()
            y, fy = self.value(2)

            def store(e):
                v = fy(e)
                self.put(at(e), wrap(v, t))
            return [f'{pad}{x} = ({y}) as {t}'], store
        if k < 0.52:
            x, fx = self.index()
            many = r.choice([2, 4])
            v = r.choice(['s', 't', 'k'])

            def split(e):
                i = fx(e)
                if i < 0 or i + many > ITEMS:
                    raise Outside()
                for j in range(many):
                    e['b'][i + j] = wrap(e[v] >> (8 * j), 'u8')
            return [f'{pad}b[{x} + {j}] = ({v} >> {8 * j}) as u8' for j in range(many)], split
        if k < 0.6 and self.counts:
            what = r.choice(['break', 'continue'])
            c, fc = self.cond()

            def leave(e):
                if fc(e):
                    raise Out(what)
            return [f'{pad}if {c} {{ {what} }}'], leave
        if k < 0.7:
            c, fc = self.cond()
            a, fa = self.stmts(0, r.randint(1, 2), ind + 1)

            def either(e):
                if fc(e):
                    fa(e)
            return [f'{pad}if {c} {{'] + a + [f'{pad}}}'], either
        if depth <= 0:
            x, fx = self.value(1)

            def keep(e):
                e['t'] = fx(e)
            return [f'{pad}t = {x}'], keep
        return self.loop(depth, ind)

    def tight(self, i, ind, plain=False):
        """A body that uses its count in one or two ways, as most do: `plain`, only to find a record."""
        r = self.rng
        pad = '    ' * ind
        c = r.choice([1, 2, 5])
        outer = r.choice(self.counts[:-1]) if len(self.counts) > 1 else 'k'
        ways = r.sample([(i, lambda e: e[i]), (i, lambda e: e[i]), (f'{i} + k', lambda e: e[i] + e['k']), (f'{i} + {c}', lambda e: e[i] + c),
                         (f'{outer} * w + {i}', lambda e: e[outer] * e['w'] + e[i]), (f'{i} * w + {outer}', lambda e: e[i] * e['w'] + e[outer])], r.randint(1, 2))
        if plain:
            ways = [(i, lambda e: e[i])]
        lines, runs = [], []
        for _ in range(r.randint(1, 3)):
            x, t, at = self.place(r.choice(ways))
            v = r.choice(['s', 't'])
            if r.random() < 0.3:
                def put(e, at=at, t=t, v=v):
                    self.put(at(e), wrap(self.get(at(e)) + e[v], t))
                lines.append(f'{pad}{x} = {x} +% ({v} as {t})')
                runs.append(put)
                continue
            num, fnum = r.choice(([] if plain else ways) + [('0', lambda e: 0)] * 4)

            def add(e, at=at, v=v, fnum=fnum):
                e[v] = wrap(e[v] * 3 + self.get(at(e)) + fnum(e))
            lines.append(f'{pad}{v} = {v} *% 3 +% ({x} as i64) +% ({num})')
            runs.append(add)

        def run(e):
            for f in runs:
                f(e)
        return lines, run

    def loop(self, depth, ind):
        r = self.rng
        pad = '    ' * ind
        i = f'i{self.made}'
        self.made += 1
        starts = [('0', lambda e: 0)] * 3 + [('k', lambda e: e['k']), ('1', lambda e: 1), ('3', lambda e: 3)] + [(c, lambda e, c=c: e[c]) for c in self.counts]
        ends = [('n', lambda e: e['n'])] * 3 + [('w', lambda e: e['w']), ('n - 1', lambda e: e['n'] - 1), ('8', lambda e: 8), ('k', lambda e: e['k']), ('40', lambda e: 40)]
        (lo, flo), (hi, fhi) = r.choice(starts), r.choice(ends)
        kind = r.random()
        if kind < 0.2:
            # A copy, or a clearing, of one array, and half the time a count or an item kept beside it.
            array, t = r.choice([('a', self.word), ('b', 'u8')])
            to, frm = r.choice(['', '', ' + 1', ' + 2', ' + k', ' + 24']), r.choice(['', ' + 1', ' + 3', ' + k', ' + 20'])
            if r.random() < 0.5:
                # Far enough to be done 32 bytes at a time.
                hi, fhi = '40', lambda e: 40
            off = {'': lambda e: 0, ' + k': lambda e: e['k']}
            fto, ffrom = (off.get(x) or (lambda e, c=int(x[3:] if x[3:].isdigit() else 0): c) for x in (to, frm))
            clears = r.random() < 0.3
            x = f'({array}[{i}{frm}] as i64)'
            beside = r.sample([
                ('t = t +% 1', lambda e, at, item: e.update(t=wrap(e['t'] + 1))),
                ('s = s +% 3', lambda e, at, item: e.update(s=wrap(e['s'] + 3))),
                (f't = {i}', lambda e, at, item: e.update(t=at)),
                (f's = {x}', lambda e, at, item: e.update(s=wrap(item()))),
                (f's = s +% {x}', lambda e, at, item: e.update(s=wrap(e['s'] + item()))),
                ('s = t', lambda e, at, item: e.update(s=e['t'])),
            ], r.choice([0, 1, 1, 2]))
            first = r.random() < 0.5

            def copy(e):
                def others(at, frm):
                    for _, f in beside:
                        f(e, at, lambda: e[array][frm])
                for x in range(flo(e), fhi(e)):
                    d, s = x + fto(e), x + ffrom(e)
                    if not (0 <= d < ITEMS and 0 <= s < ITEMS):
                        raise Outside()
                    if first:
                        others(x, s)
                    e[array][d] = 0 if clears else e[array][s]
                    if not first:
                        others(x, s)
                self.turns += max(0, fhi(e) - flo(e))
            value = '0' if clears else f'{array}[{i}{frm}]'
            parts = [text for text, _ in beside]
            parts.insert(0 if not first else len(parts), f'{array}[{i}{to}] = {value}')
            return [f'{pad}loop {i} in {lo}{upto(r, hi)} {{ {"; ".join(parts)} }}'], copy
        self.counts.append(i)
        body, fbody = self.tight(i, ind + 1) if r.random() < 0.4 else self.stmts(depth - 1, r.randint(1, 4), ind + 1)
        # What is done after the step of a loop that counts by hand, which may be all of it.
        late, flate = [], lambda e: None
        plain = r.random() < 0.6
        if r.random() < 0.6:
            late, flate = self.tight(i, ind + 1, plain) if plain or r.random() < 0.5 else self.stmts(depth - 1, r.randint(1, 2), ind + 1)
        self.counts.pop()
        by_hand = kind > 0.7 and not any('continue' in line for line in body + late)
        if by_hand:
            if plain:
                body, fbody = self.tight(i, ind + 1, plain) if r.random() < 0.5 else ([], lambda e: None)
            lines = [f'{pad}var {i}: i64 = {lo}', f'{pad}loop {i} < {hi} {{'] + body + [f'{pad}    {i} += 1'] + late + [f'{pad}}}']
            # What is read after a loop is worked out in it.
            told = r.random() < (0.2 if plain else 0.6)
            lines += [f'{pad}s = s ^ {i}'] if told else []
        else:
            lines = [f'{pad}loop {i} in {lo}{upto(r, hi)} {{'] + body + [f'{pad}}}']

        def run(e):
            e[i] = flo(e)
            # A range's ends are worked out once, a question every turn; nothing here changes either.
            end = fhi(e)
            while e[i] < end:
                self.turns += 1
                if self.turns > 20000:
                    raise Outside()
                try:
                    fbody(e)
                except Out as o:
                    if o.what == 'break':
                        break
                e[i] += 1
                if by_hand:
                    try:
                        flate(e)
                    except Out:
                        break
            if by_hand and told:
                e['s'] ^= e[i]
        return lines, run


def g(x):
    # `g` as the program has it.
    v = wrap(x * 7 + 3)
    for _ in range(3):
        v = wrap(v ^ (v >> 2)) if v % 2 == 0 else wrap(v * 5)
    return v


def program(rng):
    while True:
        p = Prog(rng)
        lines, run = p.stmts(3, rng.randint(1, 3), 1)
        first, frun = p.loop(3, 1)
        n, w, k = rng.choice([0, 1, 5, 9, 17, 33]), rng.choice([0, 1, 4, 6, 7]), rng.choice([0, 1, 2, 5, 32])
        env = {'n': n, 'w': w, 'k': k, 'm': 2, 's': 1, 't': 5}
        env['p'] = [{f: wrap(i * 11 + j * 3 - 9, t) for j, (f, t) in enumerate(p.fields.items())} for i in range(ITEMS)]
        env['q'] = [{f: wrap(i * 5 - j, t) for j, (f, t) in enumerate(p.other.items())} for i in range(ITEMS)]
        env['a'] = [wrap(i * 1000003 - 7, p.word) for i in range(ITEMS)]
        env['b'] = [wrap(i * 37 + 1, 'u8') for i in range(ITEMS)]
        try:
            frun(env)
            run(env)
        except (Outside, Out):
            continue
        break
    expect = [env['s'], env['t']]
    sums = {'p': 0, 'q': 0, 'a': 0, 'b': 0}
    for i in range(ITEMS):
        for array, fields in (('p', p.fields), ('q', p.other)):
            for f in fields:
                sums[array] = wrap(sums[array] * 31 + env[array][i][f])
        sums['a'] = wrap(sums['a'] * 31 + env['a'][i])
        sums['b'] = wrap(sums['b'] * 31 + env['b'][i])
    expect += [sums[x] for x in 'pqab']
    expect += expect
    nl = '\n'
    src = f'''use std.io

type P = {{ {", ".join(f"{f}: {t}" for f, t in p.fields.items())} }}
type Q = {{ {", ".join(f"{f}: {t}" for f, t in p.other.items())} }}

fn g(x: i64) -> i64 {{
    var v = x *% 7 +% 3
    loop i in 0..3 {{ v = if v % 2 == 0 {{ v ^ (v >> 2) }} else {{ v *% 5 }} }}
    return v
}}

fn work(p: ^P, q: ^Q, a: ^{p.word}, b: ^u8, n: i64, w: i64, k: i64, out: *i64) -> i64 {{
    var s: i64 = 1
    var t: i64 = 5
    let m: i64 = 2
{nl.join(first + lines)}
    out.* = t + m - 2
    return s
}}
var f: fn(^P, ^Q, ^{p.word}, ^u8, i64, i64, i64, *i64) -> i64 = work

// The same worked out when compiling.
fn made() -> [6]i64 {{
    var ps: [{ITEMS}]P = [P {{ {", ".join(f"{f}: 0" for f in p.fields)} }}; {ITEMS}]
    var qs: [{ITEMS}]Q = [Q {{ {", ".join(f"{f}: 0" for f in p.other)} }}; {ITEMS}]
    var xs: [{ITEMS}]{p.word} = [0; {ITEMS}]
    var bs: [{ITEMS}]u8 = [0; {ITEMS}]
    loop i in 0..{ITEMS} {{
{nl.join(f"        ps[i].{f} = (i *% 11 +% {j * 3 - 9}) as {t}" for j, (f, t) in enumerate(p.fields.items()))}
{nl.join(f"        qs[i].{f} = (i *% 5 -% {j}) as {t}" for j, (f, t) in enumerate(p.other.items()))}
        xs[i] = (i *% 1000003 -% 7) as {p.word}
        bs[i] = (i *% 37 +% 1) as u8
    }}
    var t: i64 = 0
    let s = work(^ps[0], ^qs[0], ^xs[0], ^bs[0], {n}, {w}, {k}, &t)
    var h: [4]i64 = [0; 4]
    loop i in 0..{ITEMS} {{
{nl.join(f"        h[0] = h[0] *% 31 +% (ps[i].{f} as i64)" for f in p.fields)}
{nl.join(f"        h[1] = h[1] *% 31 +% (qs[i].{f} as i64)" for f in p.other)}
        h[2] = h[2] *% 31 +% (xs[i] as i64)
        h[3] = h[3] *% 31 +% (bs[i] as i64)
    }}
    return [s, t, h[0], h[1], h[2], h[3]]
}}

var ps: [{ITEMS}]P = [P {{ {", ".join(f"{f}: 0" for f in p.fields)} }}; {ITEMS}]
var qs: [{ITEMS}]Q = [Q {{ {", ".join(f"{f}: 0" for f in p.other)} }}; {ITEMS}]
var xs: [{ITEMS}]{p.word} = [0; {ITEMS}]
var bs: [{ITEMS}]u8 = [0; {ITEMS}]
var N: [3]i64 = [{n}, {w}, {k}]

fn main() {{
    loop i in 0..{ITEMS} {{
{nl.join(f"        ps[i].{f} = (i *% 11 +% {j * 3 - 9}) as {t}" for j, (f, t) in enumerate(p.fields.items()))}
{nl.join(f"        qs[i].{f} = (i *% 5 -% {j}) as {t}" for j, (f, t) in enumerate(p.other.items()))}
        xs[i] = (i *% 1000003 -% 7) as {p.word}
        bs[i] = (i *% 37 +% 1) as u8
    }}
    var t: i64 = 0
    io.println_i64(f(^ps[0], ^qs[0], ^xs[0], ^bs[0], N[0], N[1], N[2], &t))
    io.println_i64(t)
    var h: [4]i64 = [0; 4]
    loop i in 0..{ITEMS} {{
{nl.join(f"        h[0] = h[0] *% 31 +% (ps[i].{f} as i64)" for f in p.fields)}
{nl.join(f"        h[1] = h[1] *% 31 +% (qs[i].{f} as i64)" for f in p.other)}
        h[2] = h[2] *% 31 +% (xs[i] as i64)
        h[3] = h[3] *% 31 +% (bs[i] as i64)
    }}
    loop i in 0..4 {{ io.println_i64(h[i]) }}
    loop i in 0..6 {{ io.println_i64($made()[i]) }}
}}
'''
    return src, expect


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=500)
    ap.add_argument('--seed', type=int, default=7001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('l', a.strata, a.out, a.count, a.seed, lambda rng, it: program(rng), compare_lines) else 0)


if __name__ == '__main__':
    main()
