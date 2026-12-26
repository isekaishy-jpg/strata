"""Loops that go up and down through slices, both at once too, which may lie over each other by any
distance: `i + 3` and `n - 1 - i + 3` as places, up by a range and down by `iter.down`, of any number
of turns, known and not. Several turns are done at a time where they may be (`src/turns.rs`), and a row
gone through backwards is turned round, which must never be seen. A `--debug` build, whose every index
is checked, does a turn at a time, so each program is built both ways and has to print the same.
"""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import build_and_run

# Numbers of four and eight bytes are gone through backwards in rows; the others are to be left.
WIDE = ['i32', 'i64', 'f32', 'f64']
TYPES = WIDE * 3 + ['u8', 'u32', 'i16']


def loop(r, k):
    """Function `k`, and what it takes: its types, the turns it knows or None."""
    ty = r.choice(TYPES)
    two = r.choice(WIDE) if r.random() < .15 else ty
    known = r.choice([4, 5, 7, 8, 12, 16, 24, 31, 64]) if r.random() < .35 else None
    n = str(known) if known else 'n'
    whole = ty[0] != 'f'

    def index(fixed=True):
        off = r.choice([0, 0, 0, 1, 2, 3, 4, 7, 8])
        way = r.random() * (1 if fixed else .9)
        if way >= .9:
            return str(off)
        start = 'i' if way < .45 else f'{n} - 1 - i'
        return f'{start} + {off}' if off else start

    def read():
        return f'{r.choice(["a", "b", "c"] if two == ty else ["a", "c"])}[{index()}]'

    def value(depth=2):
        way = r.random()
        if depth == 0 or way < .45:
            return read()
        if way < .55:
            return r.choice(['1', '3', 'x'] if whole else ['0.5', '3.0', 'x'])
        op = r.choice('+-*') + ('%' if whole else '')
        return f'({value(depth - 1)} {op} {value(depth - 1)})'

    body = []
    for _ in range(r.choice([1, 1, 1, 2, 2, 3])):
        way, to = r.random(), index(False)
        if way < .2:
            held = f't{len(body)}'
            body += [f'let {held} = a[{index()}]', f'a[{index(False)}] = {r.choice(["a", "b"] if two == ty else ["a"])}[{to}]', f'a[{to}] = {held}']
        elif way < .3 and whole:
            body.append(f'sum = sum +% {read()} as i64')
        elif way < .6 and two != ty and whole:
            body.append(f'b[{to}] = {read()} as {two}')
        else:
            body.append(f'{r.choice(["a", "c"])}[{to}] = {value()}')
    head = f'loop i in iter.down({n}, 0)' if r.random() < .4 else f'loop i in 0..{n}'
    lines = '\n'.join('        ' + line for line in body)
    return ty, two, known, f'fn f{k}(a: []{ty}, b: []{two}, c: []{ty}, n: i64, x: {ty}) -> i64 {{\n    var sum = 0\n    {head} {{\n{lines}\n    }}\n    return sum\n}}\n'


def program(r):
    head, main = 'use std.fmt\nuse std.iter\n', 'fn main() {\n'
    for k in range(12):
        ty, two, known, text = loop(r, k)
        head += f'{text}var a{k}: [200]{ty} = [0 as {ty}; 200]\nvar b{k}: [200]{two} = [0 as {two}; 200]\n'
        for _ in range(3):
            n = known or r.choice([0, 1, 3, 4, 7, 8, 9, 15, 16, 17, 23, 33, 64, 65])
            at = [r.randint(0, 100) for _ in range(3)]
            if r.random() < .5:
                at[1:] = [at[0] + r.randint(-9, 9), at[0] + r.choice([0, 1, 2, 3, 4, 8, n // 2, n])]
            at = [max(0, min(100, x)) for x in at]
            second = f'{"a" if two == ty else "b"}{k}[{at[1]}..200]'
            main += (f'    loop i in 0..200 {{\n        a{k}[i] = (i * 7 % 101) as {ty}\n        b{k}[i] = (i * 5 % 97) as {two}\n    }}\n'
                     f'    fmt.println("{k} {{}}", f{k}(a{k}[{at[0]}..200], {second}, a{k}[{at[2]}..200], {n}, 2 as {ty}))\n    fmt.println("{{}} {{}}", a{k}[..], b{k}[..])\n')
    return head + main + '}\n'


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=100)
    ap.add_argument('--seed', type=int, default=4520)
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
            bad = f'line {at}: {x[:300]} in --debug and {y[:300]} without'
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'd{k}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(src)
            print(f'd{k}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
