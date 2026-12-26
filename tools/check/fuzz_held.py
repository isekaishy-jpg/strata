"""Differential fuzzer for small values given back in registers (`src/given.rs`): results, choices and
optionals over numbers, records and arrays, made, set again as another kind, changed whole or some bytes
of them through their address, copied, handed on by `try` and given to functions, called by name and by
value; compared bit for bit with Python."""
import argparse
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

SIZES = {'u8': 1, 'i8': 1, 'u16': 2, 'i16': 2, 'u32': 4, 'i32': 4, 'u64': 8, 'i64': 8, 'f32': 4, 'f64': 8}
FAILS = ['Bad', 'Worse', 'Worst']


def wrap(v):
    v &= (1 << 64) - 1
    return v - (1 << 64) if v >> 63 else v


def bits_of(t, k):
    """What `k as t` is, as bits."""
    if t == 'f64':
        return struct.unpack('<Q', struct.pack('<d', float(k)))[0]
    if t == 'f32':
        return struct.unpack('<I', struct.pack('<f', float(k)))[0]
    return k & ((1 << 8 * SIZES[t]) - 1)


class Shape:
    """A type made of numbers: a number itself, a record or an array of a few."""

    def __init__(self, r, name):
        self.name = name
        k = r.random()
        if k < 0.6:
            self.parts, self.kind = [r.choice(list(SIZES))], 'number'
            self.type = self.parts[0]
        elif k < 0.9:
            self.parts, self.kind = [r.choice(list(SIZES)) for _ in range(r.randint(1, 3))], 'record'
            self.type = name
        else:
            self.parts, self.kind = [r.choice(list(SIZES))] * r.randint(1, 3), 'array'
            self.type = f'[{len(self.parts)}]{self.parts[0]}'

    def decl(self):
        return f'type {self.name} = {{ {", ".join(f"p{i}: {t}" for i, t in enumerate(self.parts))} }}\n' if self.kind == 'record' else ''

    def of(self, ks):
        """The value made of the numbers `ks` (text), one for each part."""
        each = [f'({k}) as {t}' for k, t in zip(ks, self.parts)]
        if self.kind == 'number':
            return each[0]
        if self.kind == 'record':
            return f'{self.name} {{ {", ".join(f"p{i}: {e}" for i, e in enumerate(each))} }}'
        return f'[{", ".join(each)}]'

    def address(self, v, i):
        """The address of part `i`, `v` being the whole's."""
        return v if self.kind == 'number' else f'&{v}.p{i}' if self.kind == 'record' else f'&{v}[{i}]'

    def part(self, v, i):
        return v if self.kind == 'number' else f'{v}.p{i}' if self.kind == 'record' else f'{v}[{i}]'


class Prog:
    def __init__(self, r):
        self.r = r
        self.kind = r.choice(['result', 'result', 'result', 'choice', 'choice', 'optional'])
        self.fail = r.choice(['', ': u8', ': i32', ': u16'])
        self.shapes = [Shape(r, f'P{i}') for i in range({'result': 1, 'choice': r.randint(2, 3), 'optional': 1}[self.kind])]
        # A result's error may hold a number as well.
        self.told = Shape(r, 'Told') if self.kind == 'result' and r.random() < 0.35 else None
        if self.told and self.told.kind == 'array':
            self.told = None
        self.made = 0

    def decls(self):
        out = ''.join(s.decl() for s in self.shapes)
        if self.kind == 'result':
            out += f'type Fail{self.fail} = {" ".join("| " + f for f in FAILS)}\n'
            if self.told:
                out += self.told.decl()
                out += f'type Err = | Told({self.told.type}) | Plain(Fail)\n'
        if self.kind == 'choice':
            out += f'type Held = {" ".join(f"| K{i}({s.type})" for i, s in enumerate(self.shapes))} | Nothing\n'
        return out

    def held(self):
        s = self.shapes[0].type
        return {'result': f'{s} ! {"Err" if self.told else "Fail"}', 'choice': 'Held', 'optional': f'?{s}'}[self.kind]

    # A value of the type: (text, state), a state being (kind, bits of each part).
    def value(self, k):
        """One made of `k`, the function's own number, and constants."""
        r = self.r
        pick = r.random()

        def filled(s):
            adds = [r.choice([0, 1, 7, 200, 300, 70000, -5]) for _ in s.parts]
            small = [a if SIZES[t] > 2 or t[0] == 'f' else a % 40 for a, t in zip(adds, s.parts)]
            # (A number that does not fit is cut, by `as`.)
            return s.of([f'{k} + {a}' if a >= 0 else f'{k} - {-a}' for a in small]), lambda e: [bits_of(t, e + a) for a, t in zip(small, s.parts)]
        if self.kind == 'result':
            if pick < 0.55:
                text, f = filled(self.shapes[0])
                return f'ok({text})', lambda e: ('ok', f(e))
            if self.told and pick < 0.8:
                text, f = filled(self.told)
                return f'err(Err.Told({text}))', lambda e: ('told', f(e))
            i = r.randrange(len(FAILS))
            text = f'Fail.{FAILS[i]}'
            return (f'err(Err.Plain({text}))' if self.told else f'err({text})'), lambda e: ('fail', [i])
        if self.kind == 'choice':
            i = r.randrange(len(self.shapes) + 1)
            if i == len(self.shapes):
                return 'Held.Nothing', lambda e: ('none', [])
            text, f = filled(self.shapes[i])
            return f'Held.K{i}({text})', lambda e: (f'K{i}', f(e))
        if pick < 0.75:
            text, f = filled(self.shapes[0])
            return text, lambda e: ('ok', f(e))
        return 'null', lambda e: ('none', [])

    def arms(self):
        """Each kind that holds parts: (kind, pattern with `{}` for the name, shape)."""
        if self.kind == 'choice':
            return [(f'K{i}', f'K{i}({{}})', s) for i, s in enumerate(self.shapes)]
        if self.kind == 'optional':
            return [('ok', '{}', self.shapes[0])]
        out = [('ok', 'ok({})', self.shapes[0])]
        return out + [('told', 'err(Told({}))', self.told)] if self.told else out

    def patch(self, c, k, pad):
        """Some of what `c` holds changed through its address, if it is of the kind asked for."""
        r = self.r
        kind, pattern, s = r.choice(self.arms())
        v = f'v{self.made}'
        self.made += 1
        lines, acts = [], []
        for _ in range(r.choice([1, 1, 2])):
            i = r.randrange(len(s.parts))
            size = SIZES[s.parts[i]]
            w = r.choice([x for x in (1, 2, 4, 8) if x <= size])
            at = r.randrange(size // w)
            c1 = r.choice([0, 1, 90, 255, 0xBEEF, 0x3FC00000])
            t = r.choice([f'u{8 * w}', f'i{8 * w}'])
            lines.append(f'{pad}        ({s.address(v, i)} as ^{t})[{at}] = ({k} + {c1}) as {t}')

            def act(st, e, i=i, w=w, at=at, c1=c1):
                mask = ((1 << 8 * w) - 1) << 8 * w * at
                st[1][i] = st[1][i] & ~mask | (e + c1 << 8 * w * at) & mask
            acts.append(act)

        def run(st, e):
            if st[0] == kind:
                for a in acts:
                    a(st, e)
        if self.kind == 'optional':
            return [f'{pad}match {c} {{', f'{pad}    null => {{}}', f'{pad}    &{v} => {{', *lines, f'{pad}    }}', f'{pad}}}'], run
        return [f'{pad}match &{c} {{', f'{pad}    {pattern.format("&" + v)} => {{', *lines, f'{pad}    }}', f'{pad}    _ => {{}}', f'{pad}}}'], run

    def function(self, n):
        """`fn make{n}(k: i64) -> held`: what is done to a value, and what it gives."""
        r = self.r
        text, f = self.value('k')
        lines, acts = [f'    var c: {self.held()} = {text}'], [lambda st, e, f=f: f(e)]
        for _ in range(r.randint(1, 5)):
            p = r.random()
            pad = '    '
            x = r.randint(0, 6)
            when = r.random() < 0.35
            if when:
                pad = '        '
            if p < 0.5:
                body, run = self.patch('c', 'k', pad)
                act = (lambda st, e, run=run: (run(st, e), st)[1])
            elif p < 0.75:
                text, f = self.value('k')
                body, act = [f'{pad}c = {text}'], (lambda st, e, f=f: f(e))
            elif p < 0.85 and n:
                m = r.randrange(n)
                body, act = [f'{pad}c = {r.choice(["make", "kept"])}{m}(k - 1)'], (lambda st, e, m=m: self.runs[m](e - 1))
            elif p < 0.92 and n and self.kind == 'result':
                # Handed on where it fails; the value is made one again.
                m = r.randrange(n)
                body = [f'{pad}let t{self.made} = try make{m}(k + 1)', f'{pad}c = ok(t{self.made})']
                self.made += 1

                def act(st, e, m=m):
                    got = self.runs[m](e + 1)
                    if got[0] != 'ok':
                        raise Given(got)
                    return got
            else:
                body, act = [f'{pad}c = same(c)'], lambda st, e: st
            if when:
                body = [f'    if k > {x} {{', *body, '    }']
                act = (lambda st, e, act=act, x=x: act(st, e) if e > x else st)
            lines += body
            acts.append(act)
        if r.random() < 0.4:
            text, f = self.value('k')
            x = r.randint(0, 8)
            lines.append(f'    if k == {x} {{ return {text} }}')
            acts.append(lambda st, e, f=f, x=x: f(e) if e == x else st)

        def run(e):
            st = None
            try:
                for a in acts:
                    st = a(st, e)
            except Given as g:
                return g.args[0]
            return (st[0], list(st[1]))
        return [f'fn make{n}(k: i64) -> {self.held()} {{', *lines, '    return c', '}', f'var kept{n}: fn(i64) -> {self.held()} = make{n}', ''], run

    def see(self):
        """A function that makes one number of all that a value holds."""
        out = []
        if self.kind == 'result':
            out = ['fn rank(e: Fail) -> i64 {', '    return match e {', *[f'        {f} => {i},' for i, f in enumerate(FAILS)], '    }', '}', '']
        out += [f'fn see(c: {self.held()}) -> i64 {{', '    var s: i64 = 7', '    match c {']
        if self.kind == 'optional':
            out.append('        null => {}')
        for j, (_, pattern, s) in enumerate(self.arms()):
            out.append(f'        {pattern.format("v")} => {{')
            out.append(f'            s = {j + 1}')
            for i, t in enumerate(s.parts):
                w = SIZES[t] * 8
                out.append(f'            var p{i} = {s.part("v", i)}')
                out.append(f'            s = s *% 1000003 +% ((&p{i} as ^u{w})[0] as i64)')
            out.append('        }')
        if self.kind == 'result':
            out.append('        err(Plain(e)) => { s = 100 + rank(e) }' if self.told else '        err(e) => { s = 100 + rank(e) }')
        elif self.kind == 'choice':
            out.append('        Nothing => {}')
        out += ['    }', '    return s', '}', '']
        return out

    def seen(self, st):
        for j, (kind, _, _) in enumerate(self.arms()):
            if st[0] == kind:
                s = j + 1
                for b in st[1]:
                    s = wrap(s * 1000003 + b)
                return s
        return 100 + st[1][0] if st[0] == 'fail' else 7


class Given(Exception):
    pass


def program(rng):
    p = Prog(rng)
    p.runs = []
    fns = []
    for n in range(rng.randint(2, 4)):
        lines, run = p.function(n)
        fns += lines
        p.runs.append(run)
    src = 'use std.io\n\n' + p.decls() + '\n' + '\n'.join(p.see()) + f'\nfn same(c: {p.held()}) -> {p.held()} {{ return c }}\n\n' + '\n'.join(fns)
    src += '\nfn main() {\n'
    want = []
    # (Each number a record holds fits its type, which `--debug` does not ask of `as`.)
    for n, run in enumerate(p.runs):
        for k in rng.sample(range(0, 11), 3):
            src += f'    io.println_i64(see(make{n}({k})))\n    io.println_i64(see(kept{n}({k})))\n'
            want += [p.seen(run(k))] * 2
        # Changed once more by the one that has it.
        k = rng.randint(0, 10)
        lines, patch = p.patch(f'm{n}', str(k), '    ')
        src += f'    var m{n} = kept{n}({k})\n' + '\n'.join(lines) + f'\n    io.println_i64(see(m{n}))\n'
        st = run(k)
        patch(st, k)
        want.append(p.seen(st))
    return src + '}\n', want


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_held')
    a = ap.parse_args()
    sys.exit(1 if fuzz('p', a.strata, a.out, a.count, a.seed, lambda rng, _: program(rng), compare_lines) else 0)
