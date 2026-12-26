"""Records copied and then read, as items of a loop, by `let`, given by value and taken out of a choice,
with writes to what they were copied from before, between and after the reads: through a name, a
pointer, a call, one that calls itself and so stays a call, and another copy, which may lie over the
first in part. A copy that is only read is read where it lies (`src/lie.rs`), which
must never be seen. A `--debug` build keeps what is named, so each program is built both ways and
has to print the same.
"""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import build_and_run

HEAD = '''use std.fmt

type In = { p: i64, q: [3]i32 }
type R = { a: i64, b: i32, v: [4]f32, k: [LONG]i64, sub: In, c: u8, o: ?i64 }
type C = | One(R) | Two(i64, [4]f32) | Not
type W = { p: [LONG]i64, q: [3]i64 }
type H = { n: i64, r: R, m: [2]R, ch: C }

let NEW: R = R { a: 3, b: 4, v: [1.0, 2.0, 3.0, 4.0], k: [7; LONG], sub: In { p: 5, q: [1, 2, 3] }, c: 9, o: 6 }
var g: [5]R = [NEW; 5]
var gw: [24]i64 = [1; 24]
var gh: H = H { n: 1, r: NEW, m: [NEW; 2], ch: C.Not }

fn or_one(x: ?i64) -> i64 { return match x { null => 1, v => v } }

fn mix(r: *R) -> i64 {
    var t = r.a *% 3 +% r.b as i64 +% r.c as i64 +% r.sub.p *% 5 +% or_one(r.o)
    loop x in r.k[..] { t = t *% 7 +% x }
    loop x in r.sub.q[..] { t = t *% 5 +% x as i64 }
    loop x in r.v[..] { t = t *% 3 +% x as i64 }
    return t
}

fn touch(i: i64) {
    g[i].a +%= 1
    g[i].sub.q[1] +%= 2
    g[i].v[2] += 1.0
}

fn give(i: i64) -> R { return g[i] }

fn small(r: R) -> i64 { return r.a +% r.k[1] +% r.sub.p }

fn change(r: R) -> i64 {
    var s = r
    s.a +%= 1
    s.k[0] = s.a
    return s.a +% r.a +% s.k[0]
}

fn poke(r: *R, x: i64) {
    r.a = x
    r.sub.p = x +% 1
}

fn far(r: *R, n: i64) -> i64 {
    if n <= 0 {
        r.a +%= 2
        r.k[1] +%= 1
        r.sub.p +%= 3
        return r.a
    }
    return far(r, n - 1) *% 3 +% n
}

fn far_off(n: i64) -> i64 {
    if n <= 0 {
        loop i in 0..5 { g[i].a +%= 1 }
        gh.r.a +%= 1
        gw[3] +%= 1
        return 1
    }
    return far_off(n - 1) *% 3 +% n
}
'''


class Function:
    """One function: what it may name where the next statement goes."""

    def __init__(self, r, long):
        self.r, self.long = r, long
        self.made = 0
        self.copies, self.changing, self.pointers, self.numbers = [], [], [], ['0', '1', '4']

    def new(self, prefix):
        self.made += 1
        return f'{prefix}{self.made}'

    def index(self):
        return self.r.choice(self.numbers)

    def place(self, write=False):
        """A record: one that may be written, or any."""
        r = self.r
        all_ = [f'g[{self.index()}]', f'xs[{self.index()}]', 'gh.r', f'gh.m[{r.randint(0, 1)}]', f'own[{r.randint(0, 2)}]', 'h.r', f'h.m[{r.randint(0, 1)}]']
        if self.changing:
            all_ += [r.choice(self.changing)] * 2
        if self.pointers:
            all_ += [r.choice(self.pointers) + '.*'] * 2
        if not write:
            all_ += [f'give({self.index()})']
            if self.copies:
                all_ += [r.choice(self.copies) for _ in range(8)]
        return r.choice(all_)

    @staticmethod
    def dotted(place):
        return place.removesuffix('.*')

    def address(self, place):
        return self.dotted(place) if place.endswith('.*') else '&' + place

    def field(self, place):
        if place.startswith('give'):
            return place + '.a'
        return self.dotted(place) + self.r.choice(['.a', '.a', '.k[1]', '.sub.p', f'.k[{self.index()} & 1]', f'.k[{self.index()} % {self.long}]'])

    def number(self):
        r, p = self.r, self.place()
        given = p.startswith('give')
        k = r.random()
        if k < .60:
            return self.field(p)
        if k < .70 and not given:
            return f'{self.dotted(p)}.b as i64'
        if k < .78 and not given:
            return f'({self.dotted(p)}.v[{r.randint(0, 3)}] as i64)'
        if k < .84:
            return f'small({p})'
        if k < .88:
            return f'change({p})'
        if k < .92 and not given:
            return f'or_one({self.dotted(p)}.o)'
        return str(r.randint(-5, 9))

    def body(self, depth, n):
        """`n` statements, in a block of their own."""
        names = [list(x) for x in (self.copies, self.changing, self.pointers, self.numbers)]
        out = [line for _ in range(n) for line in self.statement(depth)]
        self.copies, self.changing, self.pointers, self.numbers = names
        return out

    def inner(self, depth, copy=None, number=None):
        if copy:
            self.copies.append(copy)
        if number:
            self.numbers.append(number)
        out = self.body(depth - 1, self.r.randint(1, 4))
        if copy:
            self.copies.remove(copy)
        if number:
            self.numbers.remove(number)
        return ['    ' + line for line in out]

    def statement(self, depth):
        r, k = self.r, self.r.random()
        if k < .20:
            p, v = self.place(), self.new('s')
            self.copies.append(v)
            return [f'let {v} = {p}']
        if k < .25:
            p, v = self.place(), self.new('m')
            self.changing.append(v)
            self.copies.append(v)
            return [f'var {v} = {p}', f'{v}.a +%= 1']
        if k < .45:
            return [f't = t *% 3 +% ({self.number()})']
        if k < .55:
            return [f'{self.field(self.place(True))} = {self.number()}']
        if k < .61:
            return [f'{self.place(True)} = {self.place()}']
        if k < .64:
            return [f'touch({self.index()})']
        if k < .67:
            return [f'poke({self.address(self.place(True))}, {self.number()})']
        if k < .69:
            return [f't = t *% 3 +% far({self.address(self.place(True))}, {self.number()} & 3)' if r.random() < .6 else 't = t *% 3 +% far_off(t & 3)']
        if k < .72:
            # From some of the numbers to others, which may be some of the same.
            v, ats = self.new('w'), [r.randint(0, 12) for _ in range(2)]
            row = r.choice(['gw', 'ow'])
            between = self.statement(0) if r.random() < .3 else []
            return ([f'let {v} = ((^{row}[{ats[0]}]) as *W).*'] + between + [f'((^{row}[{ats[1]}]) as *W).* = {v}', f'{row}[{r.randint(0, 23)}] +%= 1',
                    f't = t *% 3 +% {v}.p[1] +% {v}.q[{r.randint(0, 2)}]'][:r.choice([2, 4]) + len(between)])
        if k < .75:
            a, v = self.address(self.place(True)), self.new('p')
            self.pointers.append(v)
            return [f'let {v} = {a}']
        if k < .78 and self.copies:
            v = self.new('z')
            return [f'var {v} = {r.choice(self.copies)}', f't = t *% 5 +% mix(&{v})']
        if k < .80:
            what = r.choice([f'C.One({self.place()})', f'C.Two({self.number()}, [1.0; 4])', 'C.Not'])
            return [f'{r.choice(["gh.ch", "h.ch"])} = {what}']
        if depth <= 0:
            return [f't +%= {self.number()}']
        if k < .85:
            other = ['} else {'] + self.inner(depth) if r.random() < .5 else []
            return [f'if (({self.number()}) & 1) == 0 {{'] + self.inner(depth) + other + ['}']
        if k < .92:
            v, i = self.new('e'), self.new('i')
            leaves = [f'    if (t & 7) == {r.randint(0, 7)} {{ {r.choice(["break", "continue"])} }}'] if r.random() < .3 else []
            over = r.choice(['g[..]', 'xs[..]', 'own[..]', 'gh.m[..]', 'g[1..3]'])
            return [f'loop {i}, {v} in {over} {{'] + self.inner(depth, v, i) + leaves + [f'    t = t +% {v}.a', '}']
        if k < .95:
            i = self.new('i')
            return [f'loop {i} in 0..{r.randint(1, 4)} {{'] + self.inner(depth, number=i) + ['}']
        one, two, row = self.new('c'), self.new('n'), self.new('w')
        first = ['    ' + line for line in self.inner(depth, one)]
        second = ['    ' + line for line in self.inner(depth)]
        return ([f'match {r.choice(["gh.ch", "h.ch"])} {{', f'    One({one}) => {{'] + first + [f'        t = t +% {one}.sub.p', '    }',
                f'    Two({two}, {row}) => {{'] + second + [f'        t = t +% {two} + {row}[1] as i64', '    }', '    Not => { t = t +% 1 }', '}'])


def program(r):
    long = r.choice([2, 2, 5, 9])
    out = [HEAD.replace('LONG', str(long))]
    calls = []
    for k in range(r.randint(4, 8)):
        body = Function(r, long).body(3, r.randint(4, 10))
        out.append(f'fn f{k}(xs: []R, n: i64) -> i64 {{\n    var t = n\n    var own: [3]R = [NEW; 3]\n    var h: H = gh\n    var ow: [24]i64 = [1; 24]\n    loop i in 0..24 {{ ow[i] = i }}\n' + ''.join(f'    {line}\n' for line in body)
                   + '    loop i in 0..3 { t = t *% 3 +% mix(&own[i]) }\n    loop x in ow[..] { t = t *% 3 +% x }\n    return t *% 3 +% mix(&h.r)\n}\n')
        calls.append(f'        fmt.println("{{}}", f{k}({r.choice(["ys[..]", "g[..]"])}, n))\n')
    out.append('fn main() {\n    var ys: [5]R = [NEW; 5]\n    loop i in 0..5 {\n        ys[i].a = i\n        ys[i].k[1] = i * 3\n        g[i].a = i * 5\n        g[i].sub.p = i\n    }\n    loop i in 0..24 { gw[i] = i * 7 }\n'
               '    loop n in 0..4 {\n' + ''.join(calls)
               + '        loop i in 0..5 { fmt.println("{} {}", mix(&ys[i]), mix(&g[i])) }\n        fmt.println("{} {} {}", mix(&gh.r), mix(&gh.m[1]), gw)\n    }\n}\n')
    return '\n'.join(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=100)
    ap.add_argument('--seed', type=int, default=4490)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    r = random.Random(a.seed)
    failures = 0
    for k in range(a.count):
        src = program(r)
        runs = [build_and_run(a.strata, src, debug) for debug in (True, False)]
        bad = runs[0][0] or runs[1][0]
        if not bad and (runs[0][2] or runs[1][2]):
            bad = f'ended with {runs[0][2]} in --debug and {runs[1][2]} without: {(runs[0][3] or runs[1][3]).strip()[:200]}'
        if not bad and runs[0][1] != runs[1][1]:
            pairs = zip(runs[0][1].split('\n'), runs[1][1].split('\n'))
            at, (x, y) = next((i, p) for i, p in enumerate(pairs) if p[0] != p[1])
            bad = f'line {at}: {x} in --debug and {y} without'
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'c{k}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(src)
            print(f'c{k}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
