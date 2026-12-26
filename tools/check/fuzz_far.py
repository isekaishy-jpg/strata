"""Places gigabytes from the pointer they are reached by, and at the edge of what 32 bits say. A pointer into
an array is led far off in a few steps, some of them constants, and given to functions that come back in others:
by loops, by arithmetic on whole arrays, by copies, by searches. Each program is built both ways, and once more
with every such step 0: the three have to print the same.
"""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import build_and_run

HEAD = '''use std.fmt
use std.mem

type P = { x: i64, y: i64, z: i64 }
type R = { a: u8, v: [3]f64, n: i32, w: [3]f64 }

var one = 0

'''

# A kind of item: its size, one of them by its number, and what is shown of one.
KINDS = {
    'i64': (8, '{0}', '{0}'),
    'i32': (4, '{0}', '{0}'),
    'u8': (1, '{0}', '{0}'),
    'f64': (8, '{0}.5', '{0}'),
    'f32': (4, '{0}.25', '{0}'),
    'P': (24, 'P {{ x: {0}, y: {0} + 1, z: 0 - {0} }}', '{0}.x *% 100 +% {0}.y *% 10 +% {0}.z'),
    'R': (64, 'R {{ a: {0}, v: [{0}.5; 3], n: {0}, w: [2.0, {0}.0, 1.0] }}', '{0}.v[0] + {0}.v[1] * 8.0 + {0}.v[2] * 64.0 + {0}.w[1]'),
    '[3]f64': (24, '[{0}.5, 1.0, {0}.0]', '{0}[0] + {0}[1] * 8.0 + {0}[2] * 64.0'),
    '[4]f64': (32, '[{0}.5, 1.0, {0}.0, 3.0]', '{0}[0] + {0}[1] * 8.0 + {0}[2] * 64.0 + {0}[3]'),
    '[3]f32': (12, '[{0}.5, 1.0, {0}.0]', '{0}[0] + {0}[1] * 8.0 + {0}[2] * 64.0'),
    '[6]f32': (24, '[{0}.5, 1.0, {0}.0, 2.0, 3.0, {0}.0]', '{0}[0] + {0}[2] * 8.0 + {0}[4] * 64.0 + {0}[5]'),
    '[5]i32': (20, '[{0}, 1, {0}, 2, 3]', '{0}[0] + {0}[2] * 8 + {0}[4] * 64'),
}
WHOLE = [k for k in KINDS if k != 'P' and k != 'R']
ITEMS = 6


def far(r, size):
    """How many items away, most of them near where 31, 32 or 33 bits end."""
    edge = r.choice([1 << 31, 1 << 31, 1 << 32, 3 << 30, 1 << 33, 1 << 30, 1 << 29])
    return r.choice([1, 1, -1]) * (edge // size + r.choice([0, -1, 1, -2, 2, -3, 3, r.randrange(-40, 40)]))


def steps(r, whole):
    """`whole` in one to three steps."""
    n = r.randrange(1, 4)
    out = [whole // n + r.randrange(-5, 6) for _ in range(n - 1)]
    return out + [whole - sum(out)]


def lead(r, name, by, known, near):
    """Lines that lead the pointer `name` on, and the name it has then."""
    out = ''
    for k, c in enumerate(steps(r, by)):
        to = f'{name}{k}'
        c = 0 if near else c
        out += f'    let {to} = ^{name}[{c}{"" if r.random() < known else " * k"}]\n'
        name = to
    return out, name


def work(r, kind, k, near):
    size = KINDS[kind][0]
    by = far(r, size)
    left = r.choice([0, 0, 1, 2, by // 2, by])
    text, p = lead(r, 'p', by - left, 0.8, near)
    left = 0 if near else left
    show = KINDS[kind][2]
    float_ = 'f' in kind or kind == 'R'
    start = '0.0' if float_ else '0'
    narrow = kind in ('f32', '[3]f32', '[6]f32', 'i32', 'u8', '[5]i32')
    result = 'f64' if float_ else 'i64'

    def value(at):
        return f'({show.format(at)}) as {result}' if narrow else show.format(at)

    plus = '+' if float_ else '+%'
    shapes = ['sum', 'count', 'copy', 'search']
    shapes += ['times', 'times', 'loop'] if kind in WHOLE and kind != 'u8' else ['field', 'field'] if kind in ('P', 'R') else []
    s = r.choice(shapes)
    head = f'fn f{k}(p: ^{kind}, n: i64, k: i64) -> {result} {{\n{text}    var s = {start}\n'
    two = '2.0' if float_ else '2'
    if s == 'sum':
        body = f'    loop i in 0..n {{ s = s {plus} {value(f"{p}[i + {left}]")} }}\n'
    elif s == 'count':
        body = f'    loop i in {left}..n + {left} {{ s = s {plus} {value(f"{p}[i]")} }}\n'
    elif s == 'copy':
        body = f'    let c = {p}[{left} + 1]\n    {p}[{left}] = c\n    {p}[{left} + n - 1] = {p}[{left} + 2]\n    s = {value("c")}\n'
    elif s == 'search':
        body = f'    var i = 0\n    loop i < n {{\n        if {value(f"{p}[i + {left}]")} > {"20.0" if float_ else "20"} {{ break }}\n        i += 1\n    }}\n    s = i as {result}\n'
    elif s == 'times':
        body = f'    {p}[{left}] = {p}[{left} + 1] * {two} + {p}[{left} + n - 2]\n    {p}[{left} + 3] = {p}[{left} + 3] * {two}\n'
    elif s == 'loop':
        body = f'    loop i in 0..n {{ {p}[i + {left}] = {p}[i + {left}] * {two} }}\n'
    elif kind == 'P':
        body = f'    loop i in {left}..n + {left} {{ {p}[i].y = {p}[i].x *% 3 }}\n    {p}[{left}].z += 4\n'
    else:
        body = f'    {p}[{left}].v = {p}[{left} + 1].v * 2.0 + {p}[{left}].w\n    loop i in {left}..n + {left} {{ s = s + {p}[i].w[1] }}\n'
    return head + body + '    return s\n}\n\n', by


def program(seed, near):
    r = random.Random(seed)
    out, main = HEAD, '    let to_one: *i64 = &one\n    to_one.* = 1\n    let k = to_one.*\n    var h = mem.heap\n    let a: mem.Allocator = &h\n'
    for k in range(5):
        kind = r.choice(list(KINDS))
        text, by = work(r, kind, k, near)
        out += text
        items = ', '.join(KINDS[kind][1].format(3 * i + k) for i in range(ITEMS))
        where = r.choice(['local', 'global', 'local'])
        name = f't{k}'
        if where == 'global':
            out += f'var {name}: [{ITEMS}]{kind} = [{items}]\n\n'
        else:
            main += f'    var {name}: [{ITEMS}]{kind} = [{items}]\n'
        lines, q = lead(r, f'q{k}_', -by, 0.6, near)
        main += f'    let q{k}_ = ^{name}[0]\n{lines}'
        call = f'f{k}'
        if r.random() < 0.6:
            result = 'f64' if '-> f64' in text.split('\n')[0] else 'i64'
            out += f'var call{k}: fn(^{kind}, i64, i64) -> {result} = f{k}\n\n'
            call = f'call{k}'
        main += f'    fmt.println("{{}}", {call}({q}, {ITEMS}, k))\n    loop t in {name}[..] {{ fmt.println("  {{}}", {KINDS[kind][2].format("t")}) }}\n'
    return out + 'up fn main() {\n' + main + '    _ = a\n}\n'


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=150)
    ap.add_argument('--seed', type=int, default=7110)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    failures = 0
    for k in range(a.count):
        seed = a.seed * 100_000 + k
        src = program(seed, False)
        near = build_and_run(a.strata, program(seed, True), False)
        bad = near[0] and f'with no step at all: {near[0]}'
        for debug in (False, True):
            if bad:
                break
            error, shown, code, said = build_and_run(a.strata, src, debug)
            if error or (shown, code) != (near[1], near[2]):
                bad = f'{"--debug" if debug else "release"}: {error or said.strip()[:200] or "another answer"}'
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'a{k}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(src)
            print(f'a{k}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
