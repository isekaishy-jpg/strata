"""Differential fuzzer for many values needed at once, more than the processor has registers: each is
worked out from earlier ones, most are read again much later, and all are in the answer. Between them
are calls, some through a variable and some giving a small record. Now and then a constant, or the
address of a local, is written into an array at a place a call gives. Often several things are made of the
same two numbers: both halves of a product, whether it fits, a sum and its carry. Checked against Python."""
import argparse
import math
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402
from fuzz_float import COMPARE, fused, rnd, whole  # noqa: E402

ALL = (1 << 64) - 1


def signed(v):
    return v - (1 << 64) if v >> 63 else v


def swapped(v):
    return int.from_bytes(v.to_bytes(8, 'little'), 'big')


def float_bits(x):
    return 0x7FF8000000000000 if x != x else struct.unpack('<Q', struct.pack('<d', x))[0]


def calm(x, t):
    """A number that stays one through what follows: `x` where it is of a middling size, or else 1.5."""
    return x if abs(x) < 1e9 and abs(x) > 1e-9 else 1.5


HELPERS = '''type Two = { a: u64, b: u64 }
type Mixed = { n: u64, x: f64, y: f32 }
fn calm(x: f64) -> f64 {
    let m = if x < 0.0 { -x } else { x }
    return if m < 1e9 && m > 1e-9 { x } else { 1.5 }
}
fn calm32(x: f32) -> f32 {
    let m = if x < 0.0 { -x } else { x }
    return if (m as f64) < 1e9 && (m as f64) > 1e-9 { x } else { 1.5 }
}
// Each calls itself, so that it stays a call.
fn two(a: u64, b: u64, n: i64) -> Two {
    if n > 0 { return two(b +% 1, a ^ b, n - 1) }
    return Two { a: bits.mul_high(a, b), b: a *% b }
}
fn mixed(a: u64, x: f64, y: f32, n: i64) -> Mixed {
    if n > 0 { return mixed(a +% 3, calm(x * 0.5 + (y as f64)), y, n - 1) }
    return Mixed { n: ~a, x: x, y: calm32(y * 0.25 + (x as f32)) }
}
fn maybe(a: u64, b: u64) -> ?u64 {
    if (a & 1) == 0 { return a -% b }
    return null
}
fn place(a: u64) -> i64 { return ((a *% 3) & 3) as i64 }
var PLACE: fn(u64) -> i64 = place
var TWO: fn(u64, u64, i64) -> Two = two
var MIXED: fn(u64, f64, f32, i64) -> Mixed = mixed
var MAYBE: fn(u64, u64) -> ?u64 = maybe
'''


def two(a, b, n):
    for _ in range(n):
        a, b = (b + 1) & ALL, a ^ b
    return a * b >> 64, a * b & ALL


def mixed(a, x, y, n):
    for _ in range(n):
        a, x = (a + 3) & ALL, calm(x * 0.5 + y, 'f64')
    return a ^ ALL, x, calm(rnd(rnd(y * 0.25, 'f32') + rnd(x, 'f32'), 'f32'), 'f32')


def function(r, number):
    """One function, and what it gives for the four numbers it is called with."""
    start = {'n0': 'u64', 'n1': 'u64', 'x0': 'f64', 'y0': 'f32'}
    of = {'u64': ['n0', 'n1'], 'f64': ['x0'], 'f32': ['y0']}
    lines, steps = [], []
    count = 0

    def name(t):
        nonlocal count
        count += 1
        v = f'{ {"u64": "n", "f64": "x", "f32": "y"}[t] }{count + 1}'
        of[t].append(v)
        return v

    def pick(t):
        # As often an old one as a new one.
        return r.choice(of[t]) if r.random() < 0.6 else of[t][-1 - r.randrange(min(3, len(of[t])))]

    def let(t, text, work):
        v = name(t)
        lines.append(f'    let {v} = {text}')
        steps.append(lambda env: env.__setitem__(v, work(env)))

    def passes(op, t, a, b, c, k=None):
        """The number `a` (or `k`) and `b` make where it fits, and `c` where it does not."""
        f = {'add': lambda p, q: p + q, 'sub': lambda p, q: p - q, 'mul': lambda p, q: p * q}[op]
        first = a if k is None else str(k)
        v = name('u64')
        lines.append(f'    let r{v} = math.checked_{op}[{t}]({first} as {t}, {b} as {t})\n    let {v} = if r{v} != null {{ r{v} as u64 }} else {{ {c} }}')

        def work(env):
            p, q = env[a] if k is None else k, env[b]
            exact = f(p, q) if t == 'u64' else f(signed(p), signed(q))
            fits = 0 <= exact <= ALL if t == 'u64' else -(1 << 63) <= exact < 1 << 63
            env[v] = exact & ALL if fits else env[c]
        steps.append(work)

    def of_the_same(a, b, c):
        """Several things made of the same two numbers, which the compiler may work out together."""
        if r.random() < 0.6:
            # Numbers whose product is about as long as a register, on either side of fitting.
            m, n = r.choice([(31, 33), (32, 32), (33, 32), (1, 60), (40, 24)])
            for_a, for_b = a, b
            a, b = (name('u64') for _ in range(2))
            sign = r.choice(['', ' as i64'])
            for v, of_v, by in ((a, for_a, m), (b, for_b, n)):
                lines.append(f'    let {v} = ({of_v}{sign} >> {by}){" as u64" if sign else ""}')
                steps.append(lambda env, v=v, of_v=of_v, by=by, sign=sign: env.__setitem__(v, (signed(env[of_v]) >> by if sign else env[of_v] >> by) & ALL))
        made = {
            'high': (f'bits.mul_high({a}, {b})', lambda env: env[a] * env[b] >> 64),
            'high signed': (f'bits.mul_high_signed({a} as i64, {b} as i64) as u64', lambda env: signed(env[a]) * signed(env[b]) >> 64 & ALL),
            'low': (f'{a} *% {b}', lambda env: env[a] * env[b] & ALL),
            'sum': (f'{a} +% {b}', lambda env: env[a] + env[b] & ALL),
            'less': (f'{a} -% {b}', lambda env: env[a] - env[b] & ALL),
            'over': (f'{a} / ({b} | 1)', lambda env: env[a] // (env[b] | 1)),
            'rest': (f'{a} % ({b} | 1)', lambda env: env[a] % (env[b] | 1)),
            'carry': (f'{c} +% (if {a} < {b} {{ 1 as u64 }} else {{ 0 as u64 }})', lambda env: env[c] + (env[a] < env[b]) & ALL),
            'borrow': (f'{c} -% (if {b} < {a} {{ 1 as u64 }} else {{ 0 as u64 }})', lambda env: env[c] - (env[b] < env[a]) & ALL),
            'smaller': (f'if {a} < {b} {{ {a} }} else {{ {b} }}', lambda env: min(env[a], env[b])),
        }
        asked = [(op, t) for op in ('add', 'sub', 'mul', 'mul') for t in ('u64', 'i64')]
        for what in r.sample(list(made) + asked, r.randint(2, 7)):
            p, q = r.choice([(a, b), (a, b), (b, a)])
            if isinstance(what, tuple):
                passes(*what, p, q, c)
            else:
                let('u64', *made[what])

    floats = r.choice([0.1, 0.5, 0.9])
    for _ in range(r.randint(1, 8) if r.random() < 0.2 else r.randint(12, 60)):
        if r.random() < 0.08:
            # Neither what is written nor the place is kept in a register for long.
            a, b, c, p = pick('u64'), pick('u64'), pick('u64'), name('u64')
            if r.random() < 0.5:
                k = r.choice([0xFFFFFFFF, r.getrandbits(63) | 1 << 40])
                lines.append(f'    var s{p}: [4]u64 = [{b}; 4]\n    s{p}[PLACE({a})] = {k}\n    let {p} = s{p}[0] ^ s{p}[1]')
            else:
                k = None
                lines.append(f'    var o{p} = {b}\n    var h{p} = {c}\n    var s{p}: [4]*u64 = [&o{p}; 4]\n    s{p}[PLACE({a})] = &h{p}\n    let {p} = s{p}[0].* ^ s{p}[1].*')

            def placed(env, a=a, b=b, c=c, k=k, p=p):
                row = [env[b]] * 4
                row[env[a] * 3 & 3] = env[c] if k is None else k
                env[p] = row[0] ^ row[1]
            steps.append(placed)
        elif r.random() < 0.1:
            a, b, x, y, n = pick('u64'), pick('u64'), pick('f64'), pick('f32'), r.randrange(3)
            kind = r.choice(['two', 'mixed', 'maybe'])
            by = r.choice([kind, kind.upper()])
            if kind == 'two':
                p, q = name('u64'), name('u64')
                lines.append(f'    let r{p} = {by}({a}, {b}, {n})\n    let {p} = r{p}.a\n    let {q} = r{p}.b')
                steps.append(lambda env, a=a, b=b, n=n, p=p, q=q: env.update(zip((p, q), two(env[a], env[b], n))))
            elif kind == 'mixed':
                p, q, s = name('u64'), name('f64'), name('f32')
                lines.append(f'    let r{p} = {by}({a}, {x}, {y}, {n})\n    let {p} = r{p}.n\n    let {q} = r{p}.x\n    let {s} = r{p}.y')
                steps.append(lambda env, a=a, x=x, y=y, n=n, p=p, q=q, s=s: env.update(zip((p, q, s), mixed(env[a], env[x], env[y], n))))
            else:
                p = name('u64')
                lines.append(f'    let r{p} = {by}({a}, {b})\n    let {p} = if r{p} != null {{ r{p} }} else {{ {b} }}')
                steps.append(lambda env, a=a, b=b, p=p: env.__setitem__(p, env[b] if env[a] & 1 else (env[a] - env[b]) & ALL))
        elif r.random() < floats:
            t = r.choice(['f64', 'f64', 'f32'])
            # One name for f32 and f64: an f32's argument says it is one.
            end, keep = ('', 'calm32') if t == 'f32' else ('', 'calm')
            as_t = (lambda e: f'({e} as f32)') if t == 'f32' else (lambda e: e)
            a, b, c = pick(t), pick(t), pick(t)
            how = r.choice(['+', '-', '*', '/', 'fma', 'sqrt', 'abs', 'floor', 'ceil', 'trunc', 'round', 'round_even', 'copysign', 'choose', 'cast', 'of whole'])
            if how in '+-*/':
                f = {'+': lambda p, q: p + q, '-': lambda p, q: p - q, '*': lambda p, q: p * q, '/': lambda p, q: p / q}[how]
                let(t, f'{keep}({a} {how} {b})', lambda env, f=f, a=a, b=b, t=t: calm(rnd(f(env[a], env[b]), t), t))
            elif how == 'fma':
                if t == 'f32':
                    a, b, c, t, end, keep = pick('f64'), pick('f64'), pick('f64'), 'f64', '', 'calm'
                if r.random() < 0.3:
                    c = '0.75'
                at = lambda env, v: env[v] if v in env else float(v)
                let(t, f'{keep}(math.fma({a}, {b}, {c}))', lambda env, a=a, b=b, c=c: calm(fused(env[a], env[b], at(env, c)), 'f64'))
            elif how == 'sqrt':
                let(t, f'math.sqrt(math.abs({as_t(a)}))', lambda env, a=a, t=t: rnd(math.sqrt(abs(env[a])), t))
            elif how == 'abs':
                let(t, f'math.abs({as_t(a)})', lambda env, a=a: abs(env[a]))
            elif how == 'copysign':
                let(t, f'math.copysign({as_t(a)}, {b})', lambda env, a=a, b=b: math.copysign(env[a], env[b]))
            elif how == 'choose':
                # One of two numbers, a constant as often as not.
                cmp = r.choice(list(COMPARE))
                p, q = (r.choice([0.5, -2.0, 3.25, 100.0]) if r.random() < 0.5 else v for v in (b, c))
                chosen = lambda env, v: env[v] if v in env else v
                let(t, f'if {a} {cmp} {b} {{ {p}{"" if p == b else f" as {t}"} }} else {{ {q} }}',
                    lambda env, a=a, b=b, p=p, q=q, cmp=cmp: chosen(env, p) if COMPARE[cmp](env[a], env[b]) else chosen(env, q))
            elif how == 'cast':
                o = 'f64' if t == 'f32' else 'f32'
                a = pick(o)
                let(t, f'{a} as {t}', lambda env, a=a, t=t: rnd(env[a], t))
            elif how == 'of whole':
                a = pick('u64')
                let(t, f'{keep}(({a} >> 40) as {t})', lambda env, a=a, t=t: calm(rnd(float(env[a] >> 40), t), t))
            else:
                let(t, f'{keep}(math.{how}({as_t(a)}))', lambda env, a=a, t=t, how=how: calm(whole(env[a], how), t))
        else:
            a, b, c = pick('u64'), pick('u64'), pick('u64')
            how = r.choice(['+%', '-%', '*%', '^', '&', '|', '>>', '<<', 'wide', 'wide', 'wide signed', 'high', 'div', 'rem', 'swap', 'count', 'rotate', 'carry', 'choose', 'passes', 'big', '/', 'of the same', 'of the same'])
            ops = {'+%': lambda p, q: p + q, '-%': lambda p, q: p - q, '*%': lambda p, q: p * q, '^': lambda p, q: p ^ q, '&': lambda p, q: p & q, '|': lambda p, q: p | q}
            if how in ops:
                let('u64', f'{a} {how} {b}', lambda env, a=a, b=b, f=ops[how]: f(env[a], env[b]) & ALL)
            elif how == 'of the same':
                of_the_same(a, b, c)
            elif how == 'big':
                k = r.getrandbits(63) | 1 << 40
                op = r.choice(list(ops))
                let('u64', f'{k} {op} {a}', lambda env, a=a, k=k, f=ops[op]: f(k, env[a]) & ALL)
            elif how == '/':
                let('u64', f'{a} / ({b} | 1)', lambda env, a=a, b=b: env[a] // (env[b] | 1))
            elif how in ('<<', '>>'):
                let('u64', f'{a} {how} ({b} & 63)', lambda env, a=a, b=b, how=how: (env[a] << (env[b] & 63) if how == '<<' else env[a] >> (env[b] & 63)) & ALL)
            elif how.startswith('wide'):
                # The two halves, in either order.
                if how == 'wide':
                    high = (f'bits.mul_high({a}, {b})', lambda env, a=a, b=b: env[a] * env[b] >> 64)
                else:
                    high = (f'bits.mul_high_signed({a} as i64, {b} as i64) as u64', lambda env, a=a, b=b: signed(env[a]) * signed(env[b]) >> 64 & ALL)
                low = (f'{a} *% {b}', lambda env, a=a, b=b: env[a] * env[b] & ALL)
                for text, work in r.sample([high, low], 2):
                    let('u64', text, work)
            elif how == 'high':
                let('u64', f'bits.mul_high({a}, {b})', lambda env, a=a, b=b: env[a] * env[b] >> 64)
            elif how in ('div', 'rem'):
                p, q = name('u64'), name('u64')
                lines.append(f'    let ({p}, {q}) = math.div_wide({a} % ({c} | 1), {b}, {c} | 1)')
                steps.append(lambda env, a=a, b=b, c=c, p=p, q=q: env.update(zip((p, q), divmod((env[a] % (env[c] | 1)) << 64 | env[b], env[c] | 1))))
            elif how == 'swap':
                let('u64', f'bits.swap_bytes({a})', lambda env, a=a: swapped(env[a]))
            elif how == 'count':
                of_bits = {'popcnt': lambda v: bin(v).count('1'), 'clz': lambda v: 64 - v.bit_length(), 'ctz': lambda v: (v & -v).bit_length() - 1 if v else 64}
                which = r.choice(list(of_bits))
                let('u64', f'bits.{which}({a}) as u64', lambda env, a=a, f=of_bits[which]: f(env[a]))
            elif how == 'rotate':
                k = r.randrange(64)
                let('u64', f'bits.rotl({a}, {k})', lambda env, a=a, k=k: (env[a] << k | env[a] >> (64 - k)) & ALL)
            elif how == 'carry':
                op, s = r.choice([('+%', 1), ('-%', -1)])
                let('u64', f'{a} {op} (if {b} < {c} {{ 1 as u64 }} else {{ 0 as u64 }})', lambda env, a=a, b=b, c=c, s=s: env[a] + s * (env[b] < env[c]) & ALL)
            elif how == 'choose':
                cmp = r.choice(list(COMPARE))
                let('u64', f'if {a} {cmp} {b} {{ {b} }} else {{ {c} }}', lambda env, a=a, b=b, c=c, cmp=cmp: env[b] if COMPARE[cmp](env[a], env[b]) else env[c])
            else:
                k = r.choice([None, r.getrandbits(62) | 1])
                passes(r.choice(['add', 'sub', 'mul']), r.choice(['u64', 'i64']), a, b, c, k)
    # Every value is in the answer, in an order of its own.
    ends = [(v, t) for t in of for v in of[t]]
    r.shuffle(ends)
    for i, (v, t) in enumerate(ends):
        lines.append(f'    {"out" if t == "u64" else "outf"}[{i}] = {v}{" as f64" if t == "f32" else ""}')
    params = ', '.join(f'{v}: {t}' for v, t in start.items())
    text = f'fn f{number}({params}, out: ^u64, outf: ^f64) -> void {{\n' + '\n'.join(lines) + '\n}'

    def run(args):
        env = dict(zip(start, args))
        for s in steps:
            s(env)
        return [env[v] if t == 'u64' else float_bits(env[v]) for v, t in ends]
    return text, len(ends), run


def program(r, _):
    fns, mains, expect = [], [], []
    globals_ = ['var OUT: [400]u64 = [0; 400]']
    for f in range(r.randint(1, 3)):
        text, n, run = function(r, f)
        fns.append(text)
        rows = []
        for _ in range(3):
            ints = [r.choice([0, 1, ALL, 1 << 63, r.getrandbits(64), r.getrandbits(32), r.getrandbits(64)]) for _ in range(2)]
            rows.append(ints + [r.uniform(-1e4, 1e4), rnd(r.uniform(-1e3, 1e3), 'f32')])
        for j, t in enumerate(['u64', 'u64', 'f64', 'f64']):
            globals_.append(f'var A{f}_{j}: [3]{t} = [{", ".join(repr(row[j]) for row in rows)}]')
        mains.append(f'    loop i in 0..3 {{\n        f{f}(A{f}_0[i], A{f}_1[i], A{f}_2[i], A{f}_3[i] as f32, ^OUT[0], ^OUT[0] as ^f64)\n'
                     f'        loop k in 0..{n} {{ io.println_i64(OUT[k] as i64) }}\n    }}')
        for row in rows:
            expect += [signed(v) for v in run(row)]
        # The first again, worked out when compiling, when a `var` holding a function has none.
        named = text.replace(f'fn f{f}(', f'fn g{f}(')
        for held in ('TWO', 'MIXED', 'MAYBE', 'PLACE'):
            named = named.replace(held + '(', held.lower() + '(')
        fns.append(named + f'\n\nfn made{f}() -> [400]u64 {{\n    var out: [400]u64 = [0; 400]\n'
                   f'    g{f}({", ".join(map(repr, rows[0]))}, ^out[0], ^out[0] as ^f64)\n    return out\n}}')
        mains.append(f'    loop k in 0..{n} {{ io.println_i64($made{f}()[k] as i64) }}')
        expect += expect[-3 * n:][:n]
    src = 'use std.bits\nuse std.io\nuse std.math\n\n' + HELPERS + '\n'.join(globals_) + '\n\n' + '\n\n'.join(fns) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
    return src, expect


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=400)
    ap.add_argument('--seed', type=int, default=6001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('m', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
