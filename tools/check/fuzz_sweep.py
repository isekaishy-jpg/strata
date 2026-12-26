"""Differential fuzzer for places in lists that are kept from one loop to the next: a count that goes on
from where the last loop left it, as when two lists are gone through together, set again always, at times
or never, and read afterwards or by the loops alone; over records of any size and plain arrays, up to
limits that move; with totals, copies, and ways out of the middle; the same program run by Python as the
oracle."""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

KINDS = ['i64', 'i64', 'i64', 'i32', 'u8', 'u16', 'f64', 'f32']


class Prog:
    """Every statement is made twice, in Strata and in Python."""

    def __init__(self, r):
        self.r = r
        self.n = r.choice([5, 8, 16, 23, 32, 40])
        # The fields of a record, one of them read more than the rest.
        self.fields = [(f'f{i}', r.choice(KINDS)) for i in range(r.randint(2, 7))]
        self.ints = [f for f, t in self.fields if t[0] != 'f'] or ['id']
        self.fields.append(('id', 'i64'))
        self.plain = {f'p{i}': r.choice(KINDS[2:]) for i in range(2)}
        self.checked = r.random() < 0.4
        self.places = [f'i{k}' for k in range(r.randint(1, 3))]
        self.totals = [f's{k}' for k in range(r.randint(1, 3))]
        self.outer = []
        self.made = 0
        self.pure = r.random() < 0.6
        # Each loop with a place of its own, which it reads one kind of list by and does nothing else with:
        # the compiler then goes by addresses, and the place is gone.
        self.plainly = r.random() < 0.6
        if self.plainly:
            self.places, self.checked = [], False
            self.lists = r.choice(['records', 'records', 'plain'])

    def name(self, what):
        self.made += 1
        return f'{what}{self.made}'

    def at(self, where, place):
        """An item, by the slice, whose bounds are looked at, or by its pointer: in Strata and in Python."""
        return (f'{where}[{place}]' if self.checked else f'{where}.ptr[{place}]'), f'{where}[{place}]'

    def value(self, place):
        """A whole number worked out from what is at `place`, which is known to be within the lists."""
        r = self.r
        k = r.random()
        if self.plainly and self.loops_own(place):
            k = 0 if self.lists == 'records' else 0.6
        if k < 0.55:
            s, p = self.at(r.choice(['a', 'a', 'b']), place)
            f = r.choice(self.ints)
            return f'({s}.{f} as i64)', f'{p}["{f}"]'
        if k < 0.8:
            s, p = self.at(r.choice(list(self.plain)), place)
            return f'({s} as i64)', f'int({p})'
        if k < 0.9:
            return (place,) * 2
        s, p = self.value(place)
        c = r.randint(2, 5)
        return f'({s} * {c} + {place})', f'({p} * {c} + {place})'

    def loops_own(self, place):
        return place in self.places

    def limit(self):
        r = self.r
        k = r.random()
        if self.plainly and k >= 0.75:
            k = r.choice([0, 0.4]) if self.outer else 0
        n = self.n
        if k < 0.2:
            return 'n', 'n'
        if k < 0.3:
            return (str(r.randint(1, n)),) * 2
        if self.outer and k < 0.75:
            o, c = r.choice(self.outer), r.choice([1, 1, 2, 3])
            e = f'{o} * {c} + {r.choice([0, 1, 1, 2])}'
        elif k < 0.9:
            e = f'{r.choice(self.places)} + {r.randint(0, 6)}'
        else:
            e = f'{r.choice(self.totals)} & 15'
        return f'least({e}, n)', f'min({e}, n)'

    def work(self, place, pad, inside):
        """What a turn does with what is at `place`."""
        r = self.r
        k = r.random()
        if self.plainly and r.random() < 0.9:
            k = 0
        t = r.choice(self.totals)
        if k < 0.5 or self.pure and k < 0.7:
            s, p = self.value(place)
            return [f'{pad}{t} += {s}'], [f'{pad}{t} += {p}']
        if k < 0.6:
            s, p = self.value(place)
            return [f'{pad}{t} = ({t} * 3 + {s}) & 0xFFFFFF'], [f'{pad}{t} = ({t} * 3 + {p}) & 0xFFFFFF']
        if k < 0.7:
            s, p = self.value(place)
            o, q = self.at('out', place)
            return [f'{pad}{o} = {s}'], [f'{pad}{q} = {p}']
        if k < 0.78:
            # Written one after the other, as a list that is made is.
            s, p = self.value(place)
            return [f'{pad}if used < n {{', f'{pad}    out[used] = {s}', f'{pad}    used += 1', f'{pad}}}'], [f'{pad}if used < n:', f'{pad}    out[used] = {p}', f'{pad}    used += 1']
        if k < 0.88:
            s, p = self.value(place)
            c = r.randint(0, 200)
            one, two = self.work(place, pad + '    ', inside)
            return [f'{pad}if {s} > {c} {{', *one, f'{pad}}}'], [f'{pad}if {p} > {c}:', *two]
        if k < 0.94 and len(self.places) > 1:
            other = r.choice([x for x in self.places if x != place] or self.places)
            s, p = self.value(other)
            return [f'{pad}if {other} < n {{', f'{pad}    {t} += {s}', f'{pad}    {other} += 1', f'{pad}}}'], [f'{pad}if {other} < n:', f'{pad}    {t} += {p}', f'{pad}    {other} += 1']
        if inside:
            s, p = self.value(place)
            c = r.randint(100, 260)
            return [f'{pad}if {s} > {c} {{ break }}'], [f'{pad}if {p} > {c}: break']
        s, p = self.value(place)
        return [f'{pad}{t} ^= {s}'], [f'{pad}{t} ^= {p}']

    def sweep(self, pad):
        """A loop that takes a place on from where it is."""
        r = self.r
        if self.plainly:
            self.places.append(f'i{len(self.places)}')
        place = self.places[-1] if self.plainly else r.choice(self.places)
        s, p = self.limit()
        one, two = [], []
        if r.random() < 0.8:
            to = self.name('to')
            one, two = [f'{pad}let {to} = {s}'], [f'{pad}{to} = {p}']
            s = p = to
        elif place in s:
            s = p = 'n'
        # Set again always, at times, or (most often) never.
        k = r.random()
        if k < 0.15:
            c = r.randint(0, 2)
            one.append(f'{pad}{place} = {c}')
            two.append(f'{pad}{place} = {c}')
        elif k < 0.3 and self.outer:
            c, o = r.randint(0, 2), r.choice(self.outer)
            one += [f'{pad}if ({o} & 1) == {c & 1} {{ {place} = {c} }}']
            two += [f'{pad}if ({o} & 1) == {c & 1}: {place} = {c}']
        one.append(f'{pad}loop {place} < {s} {{')
        two.append(f'{pad}while {place} < {p}:')
        for _ in range(r.choice([1, 1, 1, 2, 3])):
            x, y = self.work(place, pad + '    ', True)
            one += x
            two += y
        step = r.choice([1] * 9 + [2])
        one += [f'{pad}    {place} += {step}', f'{pad}}}']
        two += [f'{pad}    {place} += {step}']
        return one, two

    def loop(self, pad, deep):
        """A loop round some sweeps."""
        r = self.r
        o = self.name('k')
        turns = r.choice([1, 2, 3, 5, 8, self.n])
        n = r.random() < 0.3
        self.outer.append(o)
        one = [f'{pad}loop {o} in 0..{"n" if n else turns} {{']
        two = [f'{pad}for {o} in range({"n" if n else turns}):']
        for _ in range(r.choice([1, 1, 2, 3])):
            k = r.random()
            if deep and k < 0.2:
                x, y = self.loop(pad + '    ', False)
            elif k < 0.35 and (n or turns <= self.n):
                x, y = self.work(o, pad + '    ', False)
            else:
                x, y = self.sweep(pad + '    ')
            one += x
            two += y
        self.outer.pop()
        return one + [f'{pad}}}'], two

    def body(self):
        r = self.r
        if self.plainly:
            self.places = []
        made = []
        for _ in range(r.choice([1, 1, 2, 3])):
            made.append(self.loop('    ', True) if r.random() < 0.8 else self.sweep('    '))
        one, two = [], []
        for v in self.places:
            c = r.choice(['0', '0', '0', '1', 'start'])
            one.append(f'    var {v}: i64 = {c}')
            two.append(f'    {v} = {c}')
        for v in self.totals + ['used']:
            one.append(f'    var {v}: i64 = 0')
            two.append(f'    {v} = 0')
        for x, y in made:
            one += x
            two += y
        # A place is read afterwards, or by the loops alone.
        said = self.totals + ['used'] + [v for v in self.places if r.random() < 0.25]
        text = '0'
        for v in said:
            text = f'(({text} * 31 + {v}) & 0xFFFFFFFFFFF)'
        one.append(f'    return {text}')
        two.append(f'    return {text}')
        return one, two


def item(t, k):
    if t[0] == 'f':
        return float(k % 50) / 2
    return {'u8': k % 251, 'u16': k % 900, 'i32': k % 700 - 100, 'i64': k % 800 - 100}[t]


def text(v, t):
    return repr(v)


def program(rng):
    p = Prog(rng)
    n = p.n
    fns = [p.body() for _ in range(rng.choice([1, 2, 3]))]
    seed = rng.randint(1, 99)
    lists = {w: [{f: item(t, (i * 37 + j * 11 + seed) * (i + (3 if w == 'a' else 7))) for j, (f, t) in enumerate(p.fields)} for i in range(n)] for w in 'ab'}
    for v, t in p.plain.items():
        lists[v] = [item(t, (i * 53 + seed) * (i + len(v))) for i in range(n)]
    start = rng.randint(0, 3)
    want = []
    names = ', '.join(['a', 'b', *p.plain, 'out', 'n', 'start'])
    out = [0] * n
    for k, (_, two) in enumerate(fns):
        space = {}
        exec(f'def work({names}):\n' + '\n'.join(two), space)
        for turn in range(2):
            want.append(space['work'](lists['a'], lists['b'], *(lists[v] for v in p.plain), out, n - turn, start + turn))
        want.append(sum(x * (i + 1) for i, x in enumerate(out)))
    record = ', '.join(f'{f}: {t}' for f, t in p.fields)
    made = {w: ',\n        '.join('R { ' + ', '.join(f'{f}: {text(x[f], t)}' for f, t in p.fields) + ' }' for x in lists[w]) for w in 'ab'}
    takes = ', '.join(['a: []R', 'b: []R'] + [f'{v}: []{t}' for v, t in p.plain.items()] + ['out: []i64', 'n: i64', 'start: i64'])
    gives = ', '.join(['a[..]', 'b[..]'] + [f'{v}[..]' for v in p.plain] + ['out[..]'])
    src = f'''use std.io

type R = {{ {record} }}

fn least(x: i64, y: i64) -> i64 {{ return if x < y {{ x }} else {{ y }} }}
'''
    for k, (one, _) in enumerate(fns):
        src += f'\nfn work{k}({takes}) -> i64 {{\n' + '\n'.join(one) + '\n}\n'
    src += '\nfn main() {\n'
    for w in 'ab':
        src += f'    var {w}: [{n}]R = [\n        {made[w]},\n    ]\n'
    for v, t in p.plain.items():
        src += f'    var {v}: [{n}]{t} = [{", ".join(text(x, t) for x in lists[v])}]\n'
    src += f'    var out: [{n}]i64 = [0; {n}]\n'
    for k in range(len(fns)):
        for turn in range(2):
            src += f'    io.println_i64(work{k}({gives}, {n - turn}, {start + turn}))\n'
        src += f'    var sum{k}: i64 = 0\n    loop i in 0..{n} {{ sum{k} += out[i] * (i + 1) }}\n    io.println_i64(sum{k})\n'
    return src + '}\n', want


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_sweep')
    a = ap.parse_args()
    sys.exit(1 if fuzz('p', a.strata, a.out, a.count, a.seed, lambda rng, _: program(rng), compare_lines) else 0)
