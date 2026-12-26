"""Functions that call themselves and each other, as their last act and not, and hand on addresses of their
locals in records large and small, choices, optionals, arrays, slices and pointers to records. What the
addresses lead to is mostly only asked about, so that nothing worked out from it goes on. Each call has
locals of its own, which a frame used again must never show. A `--debug` build makes every call, so each
program is built both ways and has to print the same; and some of it is worked out when compiling.
"""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import build_and_run

HEAD = '''use std.fmt
type Big = { p: *i64, xs: [12]i64, q: *i64, n: i64 }
type Mid = { xs: [4]i64, p: *i64, q: *i64 }
type Small = { p: *i64, n: i64 }
type C = | One(*i64) | Two(*i64, i64) | Rec(Big) | Not
type Holder = { at: *i64, more: [9]i64 }
fn ask(h: *Holder) -> i64 { return h.at.* +% h.more[2] }
fn over(n: i64) -> i64 {
    var room: [120]i64 = [n; 120]
    room[n & 63] +%= 5
    return room[n % 120]
}
'''

START = '''fn go{k}(n: i64) -> i64 {{
    var y = 5
    var z = 8
    var ys: [4]i64 = [2, 4, 7, 9]
    var hold = Holder {{ at: &z, more: [3; 9] }}
    hold.more[1] = n
    return f{k}({args}, n, 1) *% 31 +% y *% 7 +% z +% ys[1]
}}
'''

# What a function may be given, and how often.
KINDS = {'Big': 3, 'Mid': 2, 'Small': 2, 'C': 2, '*i64': 2, '?*i64': 1, '[3]*i64': 1, '[]i64': 2, '[10]*i64': 1, '*Holder': 1, 'Holder': 1}


class Function:
    """One of the functions, which may call any of them: `sigs` is what each is given."""

    def __init__(self, r, k, sigs):
        self.r, self.k, self.sigs = r, k, sigs
        self.params = [(f'a{i}', t) for i, t in enumerate(sigs[k])]

    def ptr(self):
        """The address of a local, or one it was given."""
        r = self.r
        out = ['&x0', '&x1', '&ys[n & 3]', f'&ys[{r.randrange(4)}]']
        for a, t in self.params:
            if t in ('Big', 'Mid'):
                out += [a + '.p', a + '.q']
            elif t == 'Small':
                out += [a + '.p']
            elif t == '*i64':
                out += [a]
            elif t in ('[3]*i64', '[10]*i64'):
                out += [f'{a}[{r.randrange(3)}]', f'{a}[n % 3]']
            elif t == '[]i64':
                out += [f'&{a}[0]']
            elif t in ('*Holder', 'Holder'):
                out += [a + '.at']
        return r.choice(out)

    def num(self):
        r = self.r
        out = ['n', 'x0', 'x1', 'ys[1]', str(r.randrange(9))]
        for a, t in self.params:
            if t == 'Big':
                out += [a + '.n', f'{a}.xs[n % 12]']
            elif t == 'Mid':
                out += [a + '.xs[2]']
            elif t == 'Small':
                out += [a + '.n']
        return r.choice(out)

    def value(self, t):
        r = self.r
        same = [a for a, u in self.params if u == t]
        if same and r.random() < .25:
            return r.choice(same)
        if t == 'Big':
            xs = r.choice([f'[{self.num()}; 12]'] + [a + '.xs' for a, u in self.params if u == 'Big'])
            return f'Big {{ p: {self.ptr()}, xs: {xs}, q: {self.ptr()}, n: {self.num()} }}'
        if t == 'Mid':
            return f'Mid {{ xs: [{self.num()}; 4], p: {self.ptr()}, q: {self.ptr()} }}'
        if t == 'Small':
            return f'Small {{ p: {self.ptr()}, n: {self.num()} }}'
        if t == 'C':
            return r.choice([f'C.One({self.ptr()})', f'C.Two({self.ptr()}, {self.num()})', f'C.Rec({self.value("Big")})', 'C.Not'])
        if t == '*i64':
            return self.ptr()
        if t == '?*i64':
            return r.choice(['null', self.ptr(), self.ptr()])
        if t == '[3]*i64':
            return '[' + ', '.join(self.ptr() for _ in range(3)) + ']'
        if t == '[10]*i64':
            return f'[{self.ptr()}; 10]'
        if t == '[]i64':
            return r.choice(['ys[..]', 'ys[1..]', f'ys[{r.randrange(3)}..4]'] + [a + '[..]' for a in same])
        if t == '*Holder':
            return '&hold'
        return f'Holder {{ at: {self.ptr()}, more: [{self.num()}; 9] }}'

    def read(self):
        """A number that addresses lead to."""
        r = self.r
        out = [f'({self.ptr()}).*' for _ in range(2)]
        for a, t in self.params:
            if t == 'Big':
                out += [a + '.p.*', a + '.q.*', a + '.p.* +% ' + a + '.q.*']
            elif t == 'Mid':
                out += [a + '.p.*', a + '.q.*']
            elif t == 'Small':
                out += [a + '.p.*']
            elif t == '*i64':
                out += [a + '.*']
            elif t == '?*i64':
                out += [f'(match {a} {{ null => 3, p => p.* }})']
            elif t in ('[3]*i64', '[10]*i64'):
                out += [f'{a}[n % 3].*']
            elif t == '[]i64':
                out += [f'{a}[0]', f'{a}[{a}.len - 1]']
            elif t == 'C':
                out += [f'(match {a} {{ One(p) => p.*, Two(p, m) => p.* +% m, Rec(b) => b.p.* +% b.xs[3], Not => 4 }})']
            elif t == '*Holder':
                out += [f'ask({a})']
            elif t == 'Holder':
                out += [f'{a}.at.*']
        return r.choice(out)

    def call(self):
        r = self.r
        k = r.choice([self.k, self.k, r.randrange(len(self.sigs))])
        args = ', '.join(self.value(t) for t in self.sigs[k])
        step = r.choice(['n - 1', 'n - 1', 'n - 2'])
        return f'f{k}({args}, {step}, sum *% {r.choice([3, 5, 7])} +% {r.randrange(1, 20)})'

    def text(self):
        """The function."""
        r = self.r
        sig = ', '.join(f'{a}: {t}' for a, t in self.params)
        out = [f'fn f{self.k}({sig}, n: i64, sum: i64) -> i64 {{', '    if n <= 0 { return sum }']
        loc = [f'var x0 = n *% {r.randrange(1, 30)} +% {r.randrange(50)}', f'var x1 = n *% {r.randrange(1, 30)} +% {r.randrange(50)}', 'var ys: [4]i64 = [n, n + 1, n * 3, n * 5]']
        out += ['    ' + l for l in loc]
        out += [f'    var hold = Holder {{ at: {self.ptr()}, more: [n; 9] }}', '    hold.more[2] = x1']
        for _ in range(r.randrange(1, 5)):
            c = r.random()
            if c < .5:
                m = r.randrange(2, 5)
                out.append(f'    if ({self.read()}) % {m} == {r.randrange(m)} {{ return {self.call()} }}')
            elif c < .65:
                out.append(f'    {r.choice(["x0", "x1", "ys[n & 3]", "ys[2]"])} = ({self.read()}) % 1000 + n')
            elif c < .77:
                out.append(f'    if ({self.read()}) % 3 == 1 {{ x1 = x1 +% ({self.call().replace("n - 1, sum", "n - 3, sum")}) % 100 }}')
            elif c < .86:
                out.append(f'    if over(n) % 2 == 0 {{ x0 +%= 1 }}')
            else:
                p = f'p{len(out)}'
                out += [f'    let {p} = {self.ptr()}', f'    {p}.* = {p}.* % 1000 + {r.randrange(1, 9)}']
        out.append(f'    return {self.call()}' if r.random() < .8 else f'    return {self.call()} +% ({self.read()})')
        return '\n'.join(out) + '\n}\n'


def program(r):
    n = r.randrange(1, 5)
    names, w = list(KINDS), list(KINDS.values())
    sigs = [r.choices(names, w, k=r.randrange(1, 4)) for _ in range(n)]
    src = HEAD + ''.join(Function(r, k, sigs).text() for k in range(n))
    start = {'Big': 'Big { p: &y, xs: [6; 12], q: &z, n: 2 }', 'Mid': 'Mid { xs: [1, 2, 3, 4], p: &z, q: &y }', 'Small': 'Small { p: &y, n: 4 }', 'C': 'C.Two(&y, 3)', '*i64': '&z',
             '?*i64': 'null', '[3]*i64': '[&y, &z, &y]', '[10]*i64': '[&z; 10]', '[]i64': 'ys[..]', '*Holder': '&hold', 'Holder': 'hold'}
    starts, shown = '', ''
    for k in range(n):
        starts += START.format(k=k, args=', '.join(start[t] for t in sigs[k]))
        shown += f'    loop n in 1..11 {{ fmt.println("{{}}", go{k}(n)) }}\n    fmt.println("{{}} {{}}", $go{k}(7), go{k}(7))\n    assert($go{k}(9) == go{k}(9))\n'
    return src.replace('fn f0(', 'snode ring {\nfn f0(', 1) + '}\n' + starts + 'up fn main() {\n' + shown + '}\n'


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=7090)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    r = random.Random(a.seed)
    failures = 0
    for k in range(a.count):
        src = program(r)
        kept, fast = (build_and_run(a.strata, src, debug) for debug in (True, False))
        bad = kept[0] or fast[0]
        if not bad and (kept[2] or fast[2]):
            bad = f'ended with {kept[2]} in --debug and {fast[2]} without: {(kept[3] or fast[3]).strip()[:200]}'
        if not bad and kept[1] != fast[1]:
            at, (x, y) = next((i, p) for i, p in enumerate(zip(kept[1].split('\n'), fast[1].split('\n'))) if p[0] != p[1])
            bad = f'line {at}: {x} in --debug and {y} without'
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'r{k}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(src)
            print(f'r{k}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
