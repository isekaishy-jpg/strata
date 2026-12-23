"""Differential fuzzer for statements: locals, an array, a record, loops with break/continue,
ifs (with `&&`, `||`, `!` and stored `bool`s, and with arms short enough to become a choice with no
branch), calls, `x op= e` where `e` changes `x`, loops that count for themselves by a step that changes,
and tests of what an earlier turn kept beside what this one has, run by a Python interpreter as the
oracle."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

TYPES = {'i8': (8, True), 'i16': (16, True), 'i32': (32, True), 'i64': (64, True),
         'u8': (8, False), 'u16': (16, False), 'u32': (32, False), 'u64': (64, False)}


def wrap(v, t):
    bits, signed = TYPES[t]
    v &= (1 << bits) - 1
    if signed and v >= 1 << (bits - 1):
        v -= 1 << bits
    return v


class Break(Exception):
    pass


class Continue(Exception):
    pass


class Prog:
    def __init__(self, rng):
        self.rng = rng
        self.vars = {f'v{k}': rng.choice(list(TYPES)) for k in range(rng.randint(2, 5))}
        self.arr_t = rng.choice(list(TYPES))
        self.fa, self.fb = rng.choice(list(TYPES)), rng.choice(list(TYPES))
        self.loops = []  # loop variable names in scope
        self.bools = ['q0', 'q1']
        self.made = 0

    # --- expressions: (text, type, eval(env)) ---
    def expr(self, t, d):
        r = self.rng
        if d <= 0 or r.random() < 0.3:
            pick = r.random()
            if pick < 0.4:
                v = r.choice(list(self.vars))
                vt = self.vars[v]
                return (v if vt == t else f'({v} as {t})'), lambda env, v=v: wrap(env[v], t)
            if pick < 0.55 and self.loops:
                i = r.choice(self.loops)
                return f'({i} as {t})', lambda env, i=i: wrap(env[i], t)
            if pick < 0.7:
                ix, fx = self.expr('i64', d - 1)
                return (f'(arr[({ix}) & 7] as {t})',
                        lambda env, fx=fx: wrap(env['arr'][fx(env) & 7], t))
            if pick < 0.8:
                f = r.choice(['a', 'b'])
                return f'(rec.{f} as {t})', lambda env, f=f: wrap(env['rec'][f], t)
            if pick < 0.85:
                x, fx = self.expr('i64', d - 1)
                return f'(h({x}) as {t})', lambda env, fx=fx: wrap(h(fx(env)), t)
            bits, signed = TYPES[t]
            c = r.choice([0, 1, 2, 5, 100, (1 << (bits - 1)) - 1])
            return f'({c} as {t})', lambda env, c=c: wrap(c, t)
        op = r.choice(['+%', '-%', '*%', '&', '|', '^', '>>', '<<'])
        a, fa = self.expr(t, d - 1)
        if op in ('<<', '>>'):
            c = r.randrange(TYPES[t][0])
            return (f'({a} {op} {c})',
                    lambda env: wrap(fa(env) << c if op == '<<' else fa(env) >> c, t))
        b, fb = self.expr(t, d - 1)
        f = {'+%': lambda x, y: x + y, '-%': lambda x, y: x - y, '*%': lambda x, y: x * y,
             '&': lambda x, y: x & y, '|': lambda x, y: x | y, '^': lambda x, y: x ^ y}[op]
        return f'({a} {op} {b})', lambda env: wrap(f(fa(env), fb(env)), t)

    def cond(self, d, joined=2):
        r = self.rng
        k = r.random()
        if joined and k < 0.4:
            a, fa = self.cond(min(d, 1), joined - 1)
            b, fb = self.cond(min(d, 1), joined - 1)
            if r.random() < 0.5:
                return f'({a} && {b})', lambda env: fa(env) and fb(env)
            return f'({a} || {b})', lambda env: fa(env) or fb(env)
        if k < 0.48:
            a, fa = self.cond(d, 0)
            return f'!({a})', lambda env: not fa(env)
        if k < 0.6:
            q = r.choice(self.bools)
            return q, lambda env, q=q: env[q]
        if k < 0.75:
            v = r.choice(list(self.vars))
            c = wrap(r.choice([0, 1, 5, 100]), self.vars[v])
            op, f = r.choice([('<', lambda x: x < c), ('==', lambda x: x == c), ('!=', lambda x: x != c), ('>=', lambda x: x >= c)])
            return f'{v} {op} {c}', lambda env, v=v: f(env[v])
        t = self.rng.choice(list(TYPES))
        a, fa = self.expr(t, d)
        b, fb = self.expr(t, d)
        op = self.rng.choice(['<', '<=', '>', '>=', '==', '!='])
        f = {'<': lambda x, y: x < y, '<=': lambda x, y: x <= y, '>': lambda x, y: x > y,
             '>=': lambda x, y: x >= y, '==': lambda x, y: x == y, '!=': lambda x, y: x != y}[op]
        return f'{a} {op} {b}', lambda env: f(fa(env), fb(env))

    # --- statements: (lines, exec(env)) ---
    def stmts(self, depth, n, ind):
        out = []
        for _ in range(n):
            out.append(self.stmt(depth, ind))
        lines = [l for s in out for l in s[0]]
        def run(env, out=out):
            for _, f in out:
                f(env)
        return lines, run

    def compound(self, pad):
        """`x op= e`, half the time with an `e` that changes `x` too: the `x` from before it counts."""
        r = self.rng
        op, f = r.choice([('+%', lambda a, b: a + b), ('-%', lambda a, b: a - b), ('*%', lambda a, b: a * b),
                          ('&', lambda a, b: a & b), ('|', lambda a, b: a | b), ('^', lambda a, b: a ^ b)])
        where = r.choice(['var', 'var', 'arr', 'rec'])
        if where == 'var':
            v = r.choice(list(self.vars))
            t, text, place = self.vars[v], v, lambda env: (env, v)
        elif where == 'arr':
            ix, fx = self.expr('i64', 1)
            t, text, place = self.arr_t, f'arr[({ix}) & 7]', lambda env: (env['arr'], fx(env) & 7)
        else:
            n = r.choice(['a', 'b'])
            t, text, place = self.fa if n == 'a' else self.fb, f'rec.{n}', lambda env: (env['rec'], n)
        e, fe = self.expr(t, 2)
        stirs = r.random() < 0.5

        def run(env):
            held, at = place(env)
            before = held[at]
            x = fe(env)
            if stirs:
                held[at] = wrap(held[at] + x, t)
                x = wrap(held[at] ^ x, t)
            held[at] = wrap(f(before, x), t)
        return [f'{pad}{text} {op}= ' + (f'stir(&{text}, {e})' if stirs else e)], run

    def counted(self, depth, ind):
        """A loop of a few turns or none that adds to its own count, by a step written on the way."""
        r = self.rng
        pad = '    ' * ind
        self.made += 1
        j, d = f'j{self.made}', f'd{self.made}'
        t = r.choice(['i64', 'i64', 'u64', 'i32'])
        first, end = r.choice([0, 0, 1, 2, -2, -3]), r.choice([1, 3, 5, 8])
        first = wrap(first, t)
        op = r.choice(['<', '<', '<', '<='])
        starts, steps = r.choice([1, 2]), r.random() < 0.5
        v = r.choice(list(self.vars))
        early, fearly = self.stmts(depth - 1, r.randint(0, 2), ind + 1)
        late, flate = self.stmts(depth - 1, r.randint(0, 1), ind + 1)
        at = r.randrange(3)
        by = f'({v} & 1) as {t} + 1' if at else str(r.choice([1, 2, 3]))
        told = r.choice(list(self.vars))
        lines = [f'{pad}var {j}: {t} = {first}', f'{pad}var {d}: {t} = {starts}', f'{pad}loop {j} {op} {end} {{']
        if steps:
            lines += [f'{pad}    {d} = {starts}', f'{pad}    {told} = {told} +% ({d} as {self.vars[told]})']
        lines += early
        if steps:
            lines += [f'{pad}    {d} = {by}']
        lines += late + [f'{pad}    {j} = {j} +% {d}', f'{pad}}}', f'{pad}{v} = {v} ^ ({j} as {self.vars[v]})']

        def run(env):
            count, step = first, starts
            while count < end or op == '<=' and count == end:
                if steps:
                    step = starts
                    env[told] = wrap(env[told] + step, self.vars[told])
                fearly(env)
                if steps:
                    step = (env[v] & 1) + 1 if at else int(by)
                flate(env)
                count = wrap(count + step, t)
            env[v] = wrap(env[v] ^ count, self.vars[v])
        return lines, run

    def kept(self, ind):
        """A loop that keeps what one of its turns had, and tests that beside what each turn has."""
        r = self.rng
        pad = '    ' * ind
        self.made += 1
        k = f'kept{self.made}'
        v, n, at, most = r.choice(list(self.vars)), r.choice([3, 5, 9, 12]), r.choice([0, 0, 1, 2]), r.choice([3, 7])
        t = self.vars[v]
        lines = [f'{pad}var {k}: ?i64 = null', f'{pad}loop i in 0..{n} {{', f'{pad}    let cur = h(i) & {most}']
        lines += [f'{pad}    if {k} == null && i >= {at} {{ {k} = cur }}', f'{pad}    match {k} {{', f'{pad}        old => {{']
        tests = [(r.choice(['old', 'old', 'cur']), r.randint(0, most)) for _ in range(r.randint(3, 7))]
        for x, (of, c) in enumerate(tests):
            lines.append(f'{pad}            {"} else " if x else ""}if {of} == {c} {{')
            lines.append(f'{pad}                {v} = {v} *% 3 +% {x + 1}')
        lines += [f'{pad}            }} else {{', f'{pad}                {v} = {v} *% 5', f'{pad}            }}']
        lines += [f'{pad}        }}', f'{pad}        null => {{}}', f'{pad}    }}', f'{pad}}}']

        def run(env):
            old = None
            for i in range(n):
                cur = h(i) & most
                if old is None and i >= at:
                    old = cur
                if old is None:
                    continue
                found = [x for x, (of, c) in enumerate(tests) if (old if of == 'old' else cur) == c]
                env[v] = wrap(env[v] * 3 + found[0] + 1 if found else env[v] * 5, t)
        return lines, run

    def stmt(self, depth, ind):
        r = self.rng
        pad = '    ' * ind
        if depth > 0 and r.random() < 0.1:
            return self.counted(depth, ind) if r.random() < 0.6 else self.kept(ind)
        if r.random() < 0.08:
            return self.compound(pad)
        k = r.random()
        if k < 0.06:
            q = r.choice(self.bools)
            c, fc = self.cond(1)
            def run(env, q=q, fc=fc):
                env[q] = fc(env)
            return [f'{pad}{q} = {c}'], run
        if k < 0.18:
            # One value, a step at most on either way.
            v = r.choice(list(self.vars))
            t = self.vars[v]
            def step():
                how, c = r.randrange(5), r.choice([1, 2, 7])
                w = r.choice(list(self.vars))
                x, fx = (w if self.vars[w] == t else f'({w} as {t})'), lambda env, w=w: wrap(env[w], t)
                if how == 0:
                    return f'{v} = {c}', lambda env: wrap(c, t)
                if how == 1:
                    return f'{v} = {x}', fx
                op, f = r.choice([('+%', lambda a, b: a + b), ('-%', lambda a, b: a - b), ('|', lambda a, b: a | b), ('^', lambda a, b: a ^ b)])
                if how == 2:
                    return f'{v} = {v} {op} {c}', lambda env: wrap(f(env[v], c), t)
                return f'{v} = {v} {op} {x}', lambda env: wrap(f(env[v], fx(env)), t)
            c, fc = self.cond(1)
            a, fa = step()
            b, fb = step() if r.random() < 0.4 else ('', None)
            def run(env, v=v, fc=fc, fa=fa, fb=fb):
                if fc(env):
                    env[v] = fa(env)
                elif fb:
                    env[v] = fb(env)
            return [f'{pad}if {c} {{ {a} }}' + (f' else {{ {b} }}' if b else '')], run
        if k < 0.3 or depth <= 0:
            v = r.choice(list(self.vars))
            e, fe = self.expr(self.vars[v], 3)
            def run(env, v=v, fe=fe):
                env[v] = fe(env)
            return [f'{pad}{v} = {e}'], run
        if k < 0.42:
            ix, fx = self.expr('i64', 2)
            e, fe = self.expr(self.arr_t, 3)
            def run(env, fx=fx, fe=fe):
                i = fx(env) & 7
                env['arr'][i] = fe(env)
            return [f'{pad}arr[({ix}) & 7] = {e}'], run
        if k < 0.5:
            f = r.choice(['a', 'b'])
            e, fe = self.expr(self.fa if f == 'a' else self.fb, 3)
            def run(env, f=f, fe=fe):
                env['rec'][f] = fe(env)
            return [f'{pad}rec.{f} = {e}'], run
        if k < 0.65:
            c, fc = self.cond(2)
            a, fa = self.stmts(depth - 1, r.randint(1, 3), ind + 1)
            b, fb = self.stmts(depth - 1, r.randint(0, 2), ind + 1)
            lines = [f'{pad}if {c} {{'] + a + ([f'{pad}}} else {{'] + b if b else []) + [f'{pad}}}']
            def run(env, fc=fc, fa=fa, fb=fb):
                if fc(env):
                    fa(env)
                else:
                    fb(env)
            return lines, run
        if k < 0.85:
            i = f'i{len(self.loops)}'
            n = r.choice([1, 3, 4, 8])
            self.loops.append(i)
            body = []
            exits = []
            if self.loops and r.random() < 0.5:
                c, fc = self.cond(1)
                kind = r.choice(['break', 'continue'])
                body.append(([f'{pad}    if {c} {{ {kind} }}'], ('exit', kind, fc)))
            inner, finner = self.stmts(depth - 1, r.randint(1, 3), ind + 1)
            self.loops.pop()
            first = body[0] if body else None
            before_inner = r.random() < 0.5
            lines = [f'{pad}loop {i} in 0..{n} {{']
            if first and before_inner:
                lines += first[0]
            lines += inner
            if first and not before_inner:
                lines += first[0]
            lines.append(f'{pad}}}')
            def run(env, i=i, n=n, first=first, before_inner=before_inner, finner=finner):
                for x in range(n):
                    env[i] = x
                    try:
                        if first and before_inner and first[1][2](env):
                            raise Break() if first[1][1] == 'break' else Continue()
                        finner(env)
                        if first and not before_inner and first[1][2](env):
                            raise Break() if first[1][1] == 'break' else Continue()
                    except Continue:
                        continue
                    except Break:
                        break
                env.pop(i, None)
            return lines, run
        v = r.choice(list(self.vars))
        e, fe = self.expr('i64', 2)
        def run(env, v=v, fe=fe):
            env[v] = wrap(env[v] + h(fe(env)), self.vars[v])
        return [f'{pad}{v} = {v} +% (h({e}) as {self.vars[v]})'], run


def h(x):
    return wrap(wrap(x * 3, 'i64') + 1, 'i64')


def program(rng):
    p = Prog(rng)
    lines, run = p.stmts(3, rng.randint(3, 8), 1)
    params = [rng.randint(-1000, 1000) for _ in p.vars]
    env = {v: wrap(x, p.vars[v]) for v, x in zip(p.vars, params)}
    env['q0'], env['q1'] = params[0] % 2 == 0, False
    env['arr'] = [wrap(k * 7 - 20, p.arr_t) for k in range(8)]
    env['rec'] = {'a': wrap(11, p.fa), 'b': wrap(-3, p.fb)}
    run(env)
    expect = [int(env['q0']), int(env['q1'])] + [env[v] for v in p.vars] + env['arr'] + [env['rec']['a'], env['rec']['b']]
    decl = '\n'.join(f'    var {v}: {t} = (P[{k}] as {t})' for k, (v, t) in enumerate(p.vars.items()))
    arr = ', '.join(f'(({k * 7 - 20}) as {p.arr_t})' for k in range(8))
    body = f'''{decl}
    var q0 = P[0] % 2 == 0
    var q1 = false
    var arr: [8]{p.arr_t} = [{arr}]
    var rec = Rec {{ a: (11 as {p.fa}), b: (0 -% (3 as {p.fb})) }}
{chr(10).join(lines)}'''
    ends = ['if q0 { 1 } else { 0 }', 'if q1 { 1 } else { 0 }'] + [f'{v} as i64' for v in p.vars] + [f'arr[{k}] as i64' for k in range(8)] + ['rec.a as i64', 'rec.b as i64']
    prints = '    io.println_i64(if q0 { 1 } else { 0 })\n    io.println_i64(if q1 { 1 } else { 0 })\n' + '\n'.join(f'    io.println_i64({v} as i64)' for v in p.vars)
    src = f'''use std.io

type Rec = {{ a: {p.fa}, b: {p.fb} }}

var P: [{len(params)}]i64 = [{", ".join(map(str, params))}]

fn h(x: i64) -> i64 {{
    return x *% 3 +% 1
}}

fn stir[T](p: *T, by: T) -> T {{
    p.* = p.* +% by
    return p.* ^ by
}}

// The same worked out when compiling, when what a `var` holds is not known.
fn made() -> [{len(ends)}]i64 {{
    let P: [{len(params)}]i64 = [{", ".join(map(str, params))}]
{body}
    return [{", ".join(ends)}]
}}

fn main() {{
{body}
{prints}
    loop k in 0..8 {{ io.println_i64(arr[k] as i64) }}
    io.println_i64(rec.a as i64)
    io.println_i64(rec.b as i64)
    loop i in 0..{len(ends)} {{ io.println_i64($made()[i]) }}
}}
'''
    return src, 2 * [wrap(x, 'i64') for x in expect]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=500)
    ap.add_argument('--seed', type=int, default=5002)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('s', a.strata, a.out, a.count, a.seed, lambda rng, it: program(rng), compare_lines) else 0)


if __name__ == '__main__':
    main()
