"""Differential fuzzer for what a loop keeps: optional numbers, optional rows and choices that some turns set, clear or hand on and
others leave, read in the loop and after it in every way there is, over every type of number. Such a variable starts
without a value, so on some ways nothing was ever written where its value would be. Checked against Python."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

TYPES = {'i8': 'i8', 'i16': 'i16', 'i32': 'i32', 'Joint': 'i32', 'u8': 'u8', 'u16': 'u16', 'u32': 'u32', 'i64': 'i64', 'f32': 'f32', 'f64': 'f64'}
MOST = 24


def wrap(v):
    v &= (1 << 64) - 1
    return v - (1 << 64) if v >> 63 else v


class Keep:
    """A function of one type. Its statements are kept as trees, written out and run alike."""

    def __init__(self, r, k):
        self.r, self.k = r, k
        self.t = r.choice([*TYPES])
        self.real = TYPES[self.t][0] == 'f'
        self.low = 1 if TYPES[self.t][0] == 'u' else -9
        self.kinds = [r.choice('ooocvv') for _ in range(r.randint(1, 3))]
        self.none = r.randint(20, 40)
        self.body = [self.statement(0) for _ in range(r.randint(1, 5))]
        self.ends = [(j, r.choice('iiivrmc')) for j in range(len(self.kinds)) if r.random() < 0.9]
        r.shuffle(self.ends)

    def ask(self, plain=False):
        # (What was asked of a variable already may not be asked again, so `plain` asks of none.)
        r, j = self.r, self.r.randrange(len(self.kinds))
        return r.choice([*([] if plain else [('null', j), ('null', j), ('held', j)]), ('x', r.choice(['<', '>', '==', '!=']), r.randint(self.low, 9)), ('i', r.choice(['==', '<', '>']), r.randint(0, 6)),
                         ('bits', r.choice([1, 3]), r.randint(0, 1))])

    def statement(self, depth, plain=False):
        r, j = self.r, self.r.randrange(len(self.kinds))
        what = r.random()
        if depth == 0 and what < 0.1:
            return ('turns', r.randint(1, 3), [self.statement(1) for _ in range(r.randint(1, 2))])
        if what < 0.2:
            return ('leave', self.ask(True), r.choice(['continue', 'continue', 'break'])) if depth == 0 else ('clear', self.ask(plain), j)
        if what < 0.4 and not plain:
            return ('add', j)
        if what < 0.5:
            return ('clear', self.ask(plain), j)
        same = [m for m, kind in enumerate(self.kinds) if m != j and kind == self.kinds[j]]
        if same and what < 0.62:
            return ('hand', self.ask(plain), j, r.choice(same))
        if depth == 0 and r.random() < 0.2:
            return ('first', self.ask(True), [('set', None, m, r.choice(['x', 'y', 'more']), None) for m in range(len(self.kinds)) if m == j or r.random() < 0.6])
        other = self.statement(2, True) if depth == 0 and r.random() < 0.3 else None
        return ('set', self.ask(plain), j, r.choice(['x', 'x', 'y', 'more']), other)

    # As text.
    def cond(self, c):
        if c[0] in ('null', 'held'):
            empty = 'null' if self.kinds[c[1]] != 'c' else f'S{self.k}.Empty'
            return f'k{c[1]} {"==" if c[0] == "null" else "!="} {empty}'
        if c[0] == 'x':
            return f'x {c[1]} {self.number(c[2])}'
        return f'i {c[1]} {c[2]}' if c[0] == 'i' else f'(i & {c[1]}) == {c[2]}'

    def number(self, v):
        return f'{v}.0' if self.real else str(v)

    def value(self, how, kind='o'):
        if kind == 'v':
            return {'x': 'z', 'y': 'z[0..1]', 'more': 'z[z.len - 1..]'}[how]
        return how if how != 'more' else 'x + 1.0' if self.real else 'x +% 1'

    def lines(self, s, pad):
        kind = s[0]
        if kind == 'turns':
            return [f'{pad}loop _ in 0..{s[1]} {{', *(t for x in s[2] for t in self.lines(x, pad + '    ')), pad + '}']
        if kind == 'leave':
            return [f'{pad}if {self.cond(s[1])} {{ {s[2]} }}']
        if kind == 'add':
            j = s[1]
            if self.kinds[j] == 'v':
                return [f'{pad}let c{j} = k{j}', f'{pad}if c{j} != null {{ sum = sum *% 5 +% (c{j}[0] as i64) +% c{j}.len }}']
            if self.kinds[j] == 'o':
                return [f'{pad}if k{j} != null {{ sum = sum *% 5 +% (k{j} as i64) }}']
            return [f'{pad}match k{j} {{', f'{pad}    Empty => {{ sum +%= 1 }}', f'{pad}    One(v) => {{ sum = sum *% 5 +% (v as i64) }}', pad + '}']
        if kind == 'first':
            return [f'{pad}if {self.cond(s[1])} {{', *(t for x in s[2] for t in self.lines(x, pad + '    ')), pad + '    continue', pad + '}']
        j = s[2]
        given = {'clear': lambda: 'null' if self.kinds[j] != 'c' else f'S{self.k}.Empty', 'hand': lambda: f'k{s[3]}',
                 'set': lambda: self.value(s[3], self.kinds[j]) if self.kinds[j] != 'c' else f'S{self.k}.One({self.value(s[3])})'}[kind]()
        if s[1] is None:
            return [f'{pad}k{j} = {given}']
        out = [f'{pad}if {self.cond(s[1])} {{', f'{pad}    k{j} = {given}']
        if kind == 'set' and s[4]:
            out += [pad + '} else {', *self.lines(s[4], pad + '    ')]
        return out + [pad + '}']

    def text(self):
        t, k, none = self.t, self.k, self.number(self.none)
        out = [f'type S{k} = | Empty | One({t})', f'fn from{k}(v: ?{t}) -> i64 {{ return if v == null {{ -5 }} else {{ v as i64 }} }}', f'var ask{k}: fn(?{t}) -> i64 = from{k}',
               f'fn keep{k}(p: []{t}, q: []{t}) -> i64 {{', '    var sum: i64 = 1']
        out += [f'    var k{j}: ?[]{t} = null' if kind == 'v' else f'    var k{j}: ?{t} = null' if kind == 'o' else f'    var k{j} = S{k}.Empty' for j, kind in enumerate(self.kinds)]
        out += [f'    let w = [{", ".join(["p"] * 3)}]'] if 'v' in self.kinds and self.r.random() < 0.5 else []
        rows = 'w[i % 3]' if out[-1].startswith('    let w') else 'p'
        out += ['    loop i, x in p {', '        let y = q[i]', *([f'        let z = {rows}[i..]'] if 'v' in self.kinds else []), *(l for s in self.body for l in self.lines(s, '        ')), '        sum = sum *% 3 +% (y as i64)', '    }']
        for n, (j, how) in enumerate(self.ends):
            if self.kinds[j] == 'v':
                out += [f'    if k{j} != null {{ loop v in k{j} {{ sum = sum *% 7 +% (v as i64) }} }} else {{ sum +%= 11 }}']
            elif self.kinds[j] == 'c':
                if how in 'iv':
                    out += [f'    let e{n}: {t} = match k{j} {{ Empty => {none}, One(v) => v }}', f'    sum = sum *% 7 +% (e{n} as i64)']
                else:
                    out += [f'    match k{j} {{', '        Empty => { sum +%= 11 }', '        One(v) => { sum = sum *% 7 +% (v as i64) }', '    }']
            elif how == 'i':
                out += [f'    let e{n}: {t} = if k{j} == null {{ {none} }} else {{ k{j} }}', f'    sum = sum *% 7 +% (e{n} as i64)']
            elif how in 'vm':
                out += [f'    var e{n}: {t} = {none}', f'    if k{j} != null {{ e{n} = k{j} }}', f'    sum = sum *% 7 +% (e{n} as i64)']
            elif how == 'r':
                out += [f'    if k{j} != null && k{j} == {self.number(3)} {{ return sum *% 7 +% (k{j} as i64) }}']
            else:
                out += [f'    sum = sum *% 7 +% ask{k}(k{j})']
        return out + ['    return sum', '}', f'var f{k}: fn([]{t}, []{t}) -> i64 = keep{k}']

    # As run.
    def holds(self, c, i, x, kept):
        if c[0] in ('null', 'held'):
            return (kept[c[1]] is None) == (c[0] == 'null')
        a, op, b = (x, c[1], c[2]) if c[0] == 'x' else (i, c[1], c[2]) if c[0] == 'i' else (i & c[1], '==', c[2])
        return {'<': a < b, '>': a > b, '==': a == b, '!=': a != b}[op]

    def do(self, s, i, x, y, kept, sums):
        kind = s[0]
        if kind == 'first':
            if not self.holds(s[1], i, x, kept):
                return None
            for t in s[2]:
                self.do(t, i, x, y, kept, sums)
            return 'continue'
        if kind == 'turns':
            for _ in range(s[1]):
                for t in s[2]:
                    self.do(t, i, x, y, kept, sums)
        elif kind == 'leave':
            return s[2] if self.holds(s[1], i, x, kept) else None
        elif kind == 'add':
            v = kept[s[1]]
            if self.kinds[s[1]] == 'v':
                sums[0] = sums[0] if v is None else wrap(sums[0] * 5 + v[0] + len(v))
            elif v is not None:
                sums[0] = wrap(sums[0] * 5 + v)
            elif self.kinds[s[1]] == 'c':
                sums[0] = wrap(sums[0] + 1)
        elif s[1] is None or self.holds(s[1], i, x, kept):
            z = self.p[i:]
            kept[s[2]] = {'clear': lambda: None, 'hand': lambda: kept[s[3]], 'set': lambda: {'x': z, 'y': z[:1], 'more': z[-1:]}[s[3]] if self.kinds[s[2]] == 'v' else {'x': x, 'y': y, 'more': x + 1}[s[3]]}[kind]()
        elif kind == 'set' and s[4]:
            self.do(s[4], i, x, y, kept, sums)
        return None

    def run(self, p, q):
        self.p = p
        kept, sums = [None] * len(self.kinds), [1]
        for i, (x, y) in enumerate(zip(p, q)):
            left = None
            for s in self.body:
                left = self.do(s, i, x, y, kept, sums)
                if left:
                    break
            if left == 'break':
                break
            if left is None:
                sums[0] = wrap(sums[0] * 3 + y)
        total = sums[0]
        for j, how in self.ends:
            v = kept[j]
            if self.kinds[j] == 'v':
                total = wrap(total + 11) if v is None else total
                for x in v or []:
                    total = wrap(total * 7 + x)
            elif self.kinds[j] == 'c':
                total = wrap(total * 7 + (self.none if v is None else v)) if how in 'iv' or v is not None else wrap(total + 11)
            elif how in 'ivm':
                total = wrap(total * 7 + (self.none if v is None else v))
            elif how == 'r':
                if v == 3:
                    return wrap(total * 7 + 3)
            else:
                total = wrap(total * 7 + (-5 if v is None else v))
        return total


def program(r, _):
    out, main, want = ['type Joint = distinct i32'], [], []
    for k in range(r.randint(4, 7)):
        f = Keep(r, k)
        out += f.text()
        for c in range(5):
            n = r.choice([0, 1, 2, 3, r.randint(4, MOST)])
            p, q = ([r.randint(f.low, 9) for _ in range(n)] for _ in range(2))
            names = []
            for name, row in (('p', p), ('q', q)):
                main.append(f'    var {name}{k}_{c}: [{max(n, 1)}]{f.t} = [{", ".join(f.number(v) for v in row or [1])}]')
                names.append(f'{name}{k}_{c}[0..{n}]')
            main.append(f'    io.println_i64(f{k}({", ".join(names)}))')
            want.append(f.run(p, q))
    return 'use std.io\n\n' + '\n'.join(out) + '\n\nfn main() {\n' + '\n'.join(main) + '\n}\n', want


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=9101)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('k', a.strata, a.out, a.count, a.seed, program, compare_lines, debug_every=10) else 0)


if __name__ == '__main__':
    main()
