"""Differential fuzzer for `==` and the hashes of `std.hash` on types of any shape (M409): each program
declares a few types made of numbers, floats, text, optionals, choices with and without values, arrays,
records, packed records, bit fields and `distinct` slices, one inside another, and compares values that
are the same, the same but at other addresses, or different in one place. `==` and `!=` are checked
against Python, a NaN equal to nothing and -0.0 to 0.0; and `hash.of` and `hash.keyed` for being alike
exactly where the values are, a NaN there being as another."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

INTS = {'u8': (0, 255), 'i8': (-128, 127), 'u16': (0, 65535), 'i16': (-32768, 32767), 'u32': (0, 2**32 - 1),
        'i32': (-2**31, 2**31 - 1), 'i64': (-2**62, 2**62), 'u64': (0, 2**62)}
FLOATS = [0.0, -0.0, 1.5, -2.25, 1024.0, 'nan']


class Types:
    """The types of one program: each as `(kind, name, parts)`, with their declarations."""

    def __init__(self, r):
        self.r, self.declared, self.names = r, [], 0

    def name(self, stem):
        self.names += 1
        return f'{stem}{self.names}'

    def make(self, depth):
        r = self.r
        simple = ['int'] * 4 + ['float'] * 3 + ['str'] * 3 + ['bool', 'plain', 'plain']
        kind = r.choice(simple if depth == 0 else simple[3:6] + ['record'] * 4 + ['choice'] * 4 + ['optional'] * 2 + ['array'] * 3 + ['seq', 'packed', 'bits'])
        if kind == 'int':
            name = r.choice(list(INTS))
            return ('int', name, None)
        if kind == 'float':
            return ('float', r.choice(['f32', 'f64']), None)
        if kind in ('str', 'bool'):
            return (kind, kind, None)
        if kind == 'plain':
            name, n = self.name('P'), r.randint(2, 6)
            tags = r.choice([None, None, sorted(r.sample(range(-9, 900), n)), r.sample(range(0, 70000), n)])
            self.declared.append(f'type {name} =' + ''.join(f' | V{k}' + (f' = {tags[k]}' if tags else '') for k in range(n)))
            return ('plain', name, n)
        if kind == 'optional':
            inner = self.make(depth - 1)
            while inner[0] == 'optional':
                inner = self.make(depth - 1)
            return ('optional', '?' + inner[1], inner)
        if kind == 'array':
            inner, n = self.make(depth - 1), r.choice([1, 2, 3, 5, 9, 17, 40] if depth == 1 else [1, 2, 3, 5])
            return ('array', f'[{n}]{inner[1]}', (inner, n))
        if kind == 'seq':
            inner, name = self.make(depth - 1), self.name('S')
            self.declared.append(f'type {name} = distinct []{inner[1]}')
            return ('seq', name, inner)
        if kind == 'bits':
            name, widths = self.name('B'), [r.randint(1, 10) for _ in range(3)]
            self.declared.append(f'type {name} = {{ ' + ', '.join(f'f{k}: u32:{w}' for k, w in enumerate(widths)) + ' }')
            return ('bits', name, widths)
        if kind == 'choice':
            arms = [[self.make(depth - 1) for _ in range(r.choice([0, 1, 1, 2, 3]))] for _ in range(r.randint(2, 5))]
            if not any(arms):
                arms[0] = [('str', 'str', None)]
            name = self.name('C')
            self.declared.append(f'type {name} =' + ''.join(f' | V{k}' + (f'({", ".join(t[1] for t in a)})' if a else '') for k, a in enumerate(arms)))
            return ('choice', name, arms)
        fields = [self.make(depth - 1) for _ in range(r.randint(1, 5))]
        name = self.name('R')
        self.declared.append(f'type {name} = {"packed " if kind == "packed" else ""}{{ ' + ', '.join(f'f{k}: {t[1]}' for k, t in enumerate(fields)) + ' }')
        return ('record', name, fields)


def value(r, t):
    kind, name, parts = t
    if kind == 'int':
        return r.choice([0, 1, INTS[name][0], INTS[name][1], r.randint(*INTS[name])])
    if kind == 'float':
        return r.choice(FLOATS[:5] * 4 + FLOATS)
    if kind == 'str':
        return ''.join(r.choice('abcXYZ01') for _ in range(r.choice([0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 33])))
    if kind == 'bool':
        return r.random() < 0.5
    if kind == 'plain':
        return r.randrange(parts)
    if kind == 'optional':
        return None if r.random() < 0.3 else (value(r, parts),)
    if kind == 'array':
        return [value(r, parts[0])] * parts[1] if r.random() < 0.5 else [value(r, parts[0]) for _ in range(parts[1])]
    if kind == 'seq':
        return [value(r, parts) for _ in range(r.randint(0, 3))]
    if kind == 'bits':
        return [r.randrange(1 << w) for w in parts]
    if kind == 'choice':
        k = r.randrange(len(parts))
        return (k, [value(r, p) for p in parts[k]])
    return [value(r, p) for p in parts]


def changed(r, t, v):
    """`v` with one thing in it made again, which may come out as it was."""
    kind, _, parts = t
    if kind == 'optional' and v is not None and r.random() < 0.7:
        return (changed(r, parts, v[0]),)
    if kind in ('array', 'record', 'seq') and v:
        k = r.randrange(len(v))
        if kind == 'seq' and r.random() < 0.3:
            return v[:k] + v[k + 1:]
        inner = parts[0] if kind == 'array' else parts if kind == 'seq' else parts[k]
        return v[:k] + [changed(r, inner, v[k])] + v[k + 1:]
    if kind == 'choice' and v[1] and r.random() < 0.7:
        k = r.randrange(len(v[1]))
        return (v[0], v[1][:k] + [changed(r, parts[v[0]][k], v[1][k])] + v[1][k + 1:])
    return value(r, t)


def seen(t, v, nans):
    """`v` as a hash sees it; each NaN in it is added to `nans`."""
    kind, _, parts = t
    if kind == 'float':
        if v == 'nan':
            nans.append(v)
            return v
        return v + 0.0
    if kind == 'optional':
        return None if v is None else (seen(parts, v[0], nans),)
    if kind == 'array':
        return [seen(parts[0], x, nans) for x in v]
    if kind == 'seq':
        return [seen(parts, x, nans) for x in v]
    if kind == 'record':
        return [seen(p, x, nans) for p, x in zip(parts, v)]
    if kind == 'choice':
        return (v[0], [seen(p, x, nans) for p, x in zip(parts[v[0]], v[1])])
    return v


class Written:
    """Values as Strata's source: the rows a `distinct` slice is made from are locals before it."""

    def __init__(self, away):
        self.lines, self.rows, self.away = [], 0, away

    def text(self, t, v):
        kind, name, parts = t
        if kind == 'int':
            return f'({v} as {name})' if v >= 0 else f'(({v}) as {name})'
        if kind == 'float':
            return f'(nan() as {name})' if v == 'nan' else f'({v!r} as {name})'
        if kind == 'str':
            return f'away("{v}")' if self.away else f'"{v}"'
        if kind == 'bool':
            return 'true' if v else 'false'
        if kind == 'plain':
            return f'{name}.V{v}'
        if kind == 'optional':
            return 'null' if v is None else self.text(parts, v[0])
        if kind == 'array':
            return self.local(name, '[' + ', '.join(self.text(parts[0], x) for x in v) + ']')
        if kind == 'seq':
            row = self.local(f'[{len(v) + 1}]{parts[1]}', '[' + ', '.join(self.text(parts, x) for x in v + [value(FIXED, parts)]) + ']')
            return f'{row}[0..{len(v)}] as {name}'
        if kind == 'choice':
            return f'{name}.V{v[0]}' + (f'({", ".join(self.text(p, x) for p, x in zip(parts[v[0]], v[1]))})' if v[1] else '')
        if kind == 'bits':
            return f'{name} {{ ' + ', '.join(f'f{k}: {x}' for k, x in enumerate(v)) + ' }'
        return f'{name} {{ ' + ', '.join(f'f{k}: {self.text(p, x)}' for k, (p, x) in enumerate(zip(parts, v))) + ' }'

    def local(self, ty, text, name=None):
        self.rows += 1
        name = name or f'row{self.rows}'
        self.lines.append(f'    var {name}: {ty} = {text}')
        return name


class First:
    """What `random.Random` is asked in `value`, always answered the same."""

    choice = staticmethod(lambda xs: xs[0])
    random = staticmethod(lambda: 0.9)
    randint = staticmethod(lambda a, b: a)
    randrange = staticmethod(lambda n: 0)


FIXED = First()

HEAD = '''use std.hash
use std.io

var ROOM: [65536]u8 = [0; 65536]
var USED: i64 = 0

// `s` again at another address, or as it is while compiling.
fn away(s: str) -> str {
    let from = USED
    loop i in 0..s.len { ROOM[from + i] = s[i] }
    USED += s.len + 1
    return ROOM[from..from + s.len] as str
}

fn nan() -> f64 {
    var zero = 0.0
    return zero / zero
}

fn ask[T](a: *T, b: *T) -> i64 {
    var out: i64 = 0
    if a.* == b.* { out += 1 }
    if a.* != b.* { out += 2 }
    if hash.of(a) == hash.of(b) { out += 4 }
    if hash.keyed(7, 9, a) == hash.keyed(7, 9, b) { out += 8 }
    return out
}
'''


def program(r, _):
    types = Types(r)
    fns, mains, expect = [], [], []
    for number in range(4):
        t = types.make(r.randint(1, 3))
        while t[0] == 'optional':  # Compared only inside another value: by itself it is asked for `null`.
            t = types.make(r.randint(1, 3))
        for turn in range(3):
            a = value(r, t)
            b = a if turn == 0 else changed(r, t, a)
            nans = []
            alike = seen(t, a, nans) == seen(t, b, [])
            answer = (1 if alike and not nans else 2) + (12 if alike else 0)
            for how in ('run', 'made'):
                w = Written(how == 'run')
                w.local(t[1], w.text(t, a), 'a')
                w.away = False
                w.local(t[1], w.text(t, b), 'b')
                name = f'{how}{number}_{turn}'
                fns.append(f'fn {name}() -> i64 {{\n' + '\n'.join(w.lines) + '\n    return ask(&a, &b)\n}')
                mains.append(f'    io.println_i64({"$" if how == "made" else ""}{name}())')
                expect.append(answer)
    src = HEAD + '\n' + '\n'.join(types.declared) + '\n\n' + '\n\n'.join(fns) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
    return src, expect


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=8001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('s', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
