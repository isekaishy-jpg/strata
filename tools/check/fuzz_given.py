"""Differential fuzzer for generic functions and types, interface values and functions given to
functions: generic bodies that call one another, made for numbers, floats, rows, records small and
large, optionals and choices; what they are given named, written in place, from a table or chosen while
running; at run time and worked out when compiling, by a Python interpreter as the oracle."""
import argparse
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402


def wrap(v, bits=64, signed=True):
    v &= (1 << bits) - 1
    return v - (1 << bits) if signed and v >> (bits - 1) else v


def f32(x):
    return struct.unpack('f', struct.pack('f', x))[0]


# Each type: its name, how one is made of an `i64`, its digest as an `i64`, and two made into one. The
# floats stay whole and small, so that every sum is exact.
class Kind:
    def __init__(self, name, short, make, digest, mix, text):
        self.name, self.short, self.make, self.digest, self.mix, self.text = name, short, make, digest, mix, text


def small(x):
    return x & 1023


KINDS = [
    Kind('i64', 'i64', lambda x: x, lambda v: v, lambda a, b: wrap(a * 3 - b),
         ('x', 'v', 'a *% 3 -% b')),
    Kind('u8', 'u8', lambda x: x & 255, lambda v: v, lambda a, b: (a * 5 + b) & 255,
         ('(x & 255) as u8', 'v as i64', 'a *% 5 +% b')),
    Kind('i32', 'i32', lambda x: wrap(x, 32), lambda v: v, lambda a, b: wrap(a - b * 7, 32),
         ('(x & 0xFFFF_FFFF) as u32 as i32', 'v as i64', 'a -% b *% 7')),
    Kind('f64', 'f64', lambda x: float(small(x)), lambda v: int(v), lambda a, b: a * 0.5 + b if a % 2 == 0 and abs(a) < 1e6 and abs(b) < 1e6 else 1.0,
         ('(x & 1023) as f64', 'v as i64', 'if a - (a as i64 / 2 * 2) as f64 == 0.0 && math.abs(a) < 1000000.0 && math.abs(b) < 1000000.0 { a * 0.5 + b } else { 1.0 }')),
    Kind('[3]f32', 'row', lambda x: (float(small(x)), 2.0, float(small(x) & 7)), lambda v: int(v[0]) * 100 + int(v[1]) * 10 + int(v[2]),
         lambda a, b: tuple(min(p + q, 5000.0) for p, q in zip(a, b)),
         ('[(x & 1023) as f32, 2.0, (x & 7) as f32]', 'v[0] as i64 * 100 + v[1] as i64 * 10 + v[2] as i64', '[math.min(a.x + b.x, 5000.0), math.min(a.y + b.y, 5000.0), math.min(a.z + b.z, 5000.0)]')),
    Kind('Small', 'small', lambda x: (x & 255, wrap(x + 1)), lambda v: wrap(v[0] * 7 + v[1]), lambda a, b: (a[0] ^ b[0], wrap(a[1] + b[1] * 2)),
         ('Small { a: (x & 255) as u8, b: x +% 1 }', '(v.a as i64 * 7) +% v.b', 'Small { a: a.a ^ b.a, b: a.b +% b.b *% 2 }')),
    Kind('Large', 'large', lambda x: (tuple(wrap(x + i) for i in range(6)), x & 65535), lambda v: wrap(sum(v[0]) + v[1]),
         lambda a, b: ((b[0][1], a[0][0], wrap(a[0][2] + b[0][3]), b[0][4], a[0][5], a[0][3]), (a[1] + b[1]) & 65535),
         ('Large { w: [x, x +% 1, x +% 2, x +% 3, x +% 4, x +% 5], t: (x & 65535) as u16 }', 'v.w[0] +% v.w[1] +% v.w[2] +% v.w[3] +% v.w[4] +% v.w[5] +% v.t as i64',
          'Large { w: [b.w[1], a.w[0], a.w[2] +% b.w[3], b.w[4], a.w[5], a.w[3]], t: a.t +% b.t }')),
    Kind('?i64', 'opt', lambda x: None if x & 3 == 0 else x, lambda v: -1 if v is None else v, lambda a, b: b if a is None else None if b is None else wrap(a + b),
         ('if (x & 3) == 0 { null } else { x }', 'match v { null => -1, k => k }', 'match a { null => b, p => match b { null => null, q => p +% q } }')),
    Kind('Choice', 'choice', lambda x: (0,) if x & 3 == 0 else (1, x) if x & 1 else (2, x & 255, float(small(x))),
         lambda v: 5 if v[0] == 0 else v[1] if v[0] == 1 else wrap(v[1] * 3 + int(v[2])),
         lambda a, b: (1, wrap(a[1] + b[1])) if a[0] == 1 and b[0] == 1 else b if a[0] == 0 else a,
         ('if (x & 3) == 0 { Choice.None } else if (x & 1) == 1 { Choice.One(x) } else { Choice.Two((x & 255) as u8, (x & 1023) as f64) }',
          'match v { None => 5, One(k) => k, Two(k, f) => k as i64 * 3 + f as i64 }', 'match (a, b) { (One(p), One(q)) => Choice.One(p +% q), (None, _) => b, _ => a }')),
    Kind('bool', 'bool', lambda x: x & 2 == 2, lambda v: int(v), lambda a, b: a != b,
         ('(x & 2) == 2', 'v as i64', 'a != b')),
]

HEAD = '''use std.io
use std.math

type Small = { a: u8, b: i64 }
type Large = { w: [6]i64, t: u16 }
type Choice =
    | None
    | One(i64)
    | Two(u8, f64)

type Box[T] = { n: i64, v: T, m: u8 }
type Held[T, U, N: i64] = { one: U, all: [N]T, mix: fn(T, T) -> T }

type Sink = interface {
    fn put(self, x: i64) -> i64
    fn sum(self) -> i64
}
type Adds = { s: i64 }
fn Adds.put(self: *Adds, x: i64) -> i64 {
    self.s = self.s *% 31 +% x
    return self.s & 7
}
fn Adds.sum(self: *Adds) -> i64 { return self.s }
type Keeps = { count: i64, last: [4]i64 }
fn Keeps.put(self: *Keeps, x: i64) -> i64 {
    self.last[self.count & 3] = x
    self.count += 1
    return self.count
}
fn Keeps.sum(self: *Keeps) -> i64 { return self.count +% self.last[0] +% self.last[1] *% 2 +% self.last[2] *% 3 +% self.last[3] *% 4 }
// One over another.
type Over = { to: Sink, by: i64 }
fn Over.put(self: *Over, x: i64) -> i64 {
    self.by += 1
    return self.to.put(x ^ self.by)
}
fn Over.sum(self: *Over) -> i64 { return self.to.sum() +% self.by }

fn boxed[T](v: T, n: i64) -> Box[T] { return Box[T] { n: n, v: v, m: (n & 255) as u8 } }
fn first[T](a: T, b: T) -> T { return a }
fn other[T](a: T, b: T) -> T { return b }
'''


class Adds:
    def __init__(self):
        self.s = 7

    def put(self, x):
        self.s = wrap(self.s * 31 + x)
        return self.s & 7

    def sum(self):
        return self.s


class Keeps:
    def __init__(self):
        self.count, self.last = 0, [0] * 4

    def put(self, x):
        self.last[self.count & 3] = x
        self.count += 1
        return self.count

    def sum(self):
        return wrap(self.count + sum(v * (i or 1) + (v if i > 0 else 0) for i, v in enumerate(self.last)))


class Over:
    def __init__(self, to):
        self.to, self.by = to, 0

    def put(self, x):
        self.by += 1
        return self.to.put(x ^ self.by)

    def sum(self):
        return wrap(self.to.sum() + self.by)


PARAMS = 'x: T, y: T, u: U, n: i64, mix: fn(T, T) -> T, dig: fn(T) -> i64, conv: fn(U) -> T, back: fn(T) -> U, o: Sink'


class Body:
    """A generic function's body: every value in it is of `T`, of `U` or an `i64`."""

    def __init__(self, rng, index, before):
        self.rng, self.index, self.before = rng, index, before
        self.t, self.u, self.i = ['x', 'y'], ['u'], ['n']
        self.arrays, self.names = [], 0

    def name(self, what):
        self.names += 1
        return f'{what}{self.names}'

    def of_t(self, d):
        r = self.rng
        k = r.randrange(12) if d > 0 else 0
        if k <= 1 or (k == 2 and not self.arrays):
            v = r.choice(self.t)
            return v, lambda e: e[v]
        if k == 2:
            a = r.choice(self.arrays)
            i, fi = self.of_i(d - 1)
            return f'{a}[({i} & 7) % N]', lambda e: e[a][(fi(e) & 7) % e['N']]
        if k in (3, 4, 5):
            (a, fa), (b, fb) = self.of_t(d - 1), self.of_t(d - 1)
            return f'mix({a}, {b})', lambda e: (lambda p, q: e['mix'](p, q))(fa(e), fb(e))
        if k == 6:
            a, fa = self.of_u(d - 1)
            return f'conv({a})', lambda e: e['conv'](fa(e))
        if k == 7:
            (a, fa), (b, fb) = self.of_t(d - 1), self.of_i(d - 1)
            return f'boxed({a}, {b}).v', lambda e: (fa(e), fb(e))[0]
        if k == 8:
            (c, fc), (a, fa), (b, fb) = self.of_i(d - 1), self.of_t(d - 1), self.of_t(d - 1)
            return f'(if ({c} & 1) == 0 {{ {a} }} else {{ {b} }})', lambda e: fa(e) if fc(e) & 1 == 0 else fb(e)
        if k == 9:
            (a, fa), (b, fb) = self.of_t(d - 1), self.of_u(d - 1)
            return f'({b}, {a}).1', lambda e: (fb(e), fa(e))[1]
        if k == 10:
            f = r.choice(['first', 'other'])
            (a, fa), (b, fb) = self.of_t(d - 1), self.of_t(d - 1)
            return f'{f}({a}, {b})', lambda e: (fa(e), fb(e))[f == 'other']
        return self.call(d, 'T')

    def of_u(self, d):
        r = self.rng
        k = r.randrange(4) if d > 0 else 0
        if k <= 1:
            v = r.choice(self.u)
            return v, lambda e: e[v]
        if k == 2:
            a, fa = self.of_t(d - 1)
            return f'back({a})', lambda e: e['back'](fa(e))
        (a, fa), (b, fb) = self.of_u(d - 1), self.of_i(d - 1)
        return f'boxed({a}, {b}).v', lambda e: (fa(e), fb(e))[0]

    def of_i(self, d):
        r = self.rng
        k = r.randrange(10) if d > 0 else r.randrange(2)
        if k == 0:
            c = r.randint(0, 9)
            return str(c), lambda e: c
        if k == 1:
            v = r.choice(self.i + ['N'])
            return v, lambda e: e[v]
        if k in (2, 3):
            a, fa = self.of_t(d - 1)
            return f'dig({a})', lambda e: e['dig'](fa(e))
        if k in (4, 5):
            a, fa = self.of_i(d - 1)
            return f'o.put({a})', lambda e: e['o'].put(fa(e))
        if k == 6:
            return 'o.sum()', lambda e: e['o'].sum()
        if k == 7:
            (a, fa), (b, fb) = self.of_i(d - 1), self.of_i(d - 1)
            op, f = r.choice([('+%', lambda p, q: p + q), ('*%', lambda p, q: p * q), ('^', lambda p, q: p ^ q)])
            return f'({a} {op} {b})', lambda e: wrap(f(fa(e), fb(e)))
        if k == 8:
            (a, fa), (b, fb) = self.of_u(d - 1), self.of_i(d - 1)
            f = r.choice('nm')
            return f'(boxed({a}, {b}).{f} as i64)', lambda e: (lambda v, n: n if f == 'n' else n & 255)(fa(e), fb(e))
        return self.call(d, 'i64')

    def call(self, d, what):
        """An earlier generic, for the same types, or for one of them twice."""
        r = self.rng
        able = [g for g in self.before if g.gives == what]
        if not able:
            return self.of_t(0) if what == 'T' else self.of_i(0)
        g = r.choice(able)
        (x, fx), (y, fy), (n, fn) = self.of_t(d - 1), self.of_t(d - 1), self.of_i(d - 1)
        mix, fm = r.choice([('mix', lambda e: e['mix']), ('mix', lambda e: e['mix']), ('first[T]', lambda e: lambda a, b: a), ('other[T]', lambda e: lambda a, b: b),
                            ('fn(a: T, b: T) -> T { return b }', lambda e: lambda a, b: b)])
        # The last value is how many turns: another number, or the caller's.
        size, fs = r.choice([('N', lambda e: e['N']), ('2', lambda e: 2), ('5', lambda e: 5)])
        if r.random() < 0.7:
            u, fu = self.of_u(d - 1)
            return f'g{g.index}[T, U, {size}]({x}, {y}, {u}, {n}, {mix}, dig, conv, back, o)', lambda e: g.run(fs(e), fx(e), fy(e), fu(e), fn(e), fm(e), e['dig'], e['conv'], e['back'], e['o'])
        u, fu = self.of_t(d - 1)
        same = 'fn(a: T) -> T { return a }'
        return (f'g{g.index}[T, T, {size}]({x}, {y}, {u}, {n}, {mix}, dig, {same}, {same}, o)',
                lambda e: g.run(fs(e), fx(e), fy(e), fu(e), fn(e), fm(e), e['dig'], lambda a: a, lambda a: a, e['o']))

    def stmts(self, count, pad, depth):
        r = self.rng
        lines, runs = [], []
        held = [list(v) for v in (self.t, self.u, self.i, self.arrays)]
        for _ in range(count):
            k = r.randrange(9)
            if k <= 1:
                v = self.name('t')
                x, f = self.of_t(2)
                word = r.choice(['let', 'var'])
                lines.append(f'{pad}{word} {v}: T = {x}')
                runs.append(lambda e, v=v, f=f: e.__setitem__(v, f(e)))
                self.t.append(v)
            elif k == 2:
                v = self.name('i')
                x, f = self.of_i(2)
                lines.append(f'{pad}let {v} = {x}')
                runs.append(lambda e, v=v, f=f: e.__setitem__(v, f(e)))
                self.i.append(v)
            elif k == 3:
                v = self.name('u')
                x, f = self.of_u(2)
                lines.append(f'{pad}let {v}: U = {x}')
                runs.append(lambda e, v=v, f=f: e.__setitem__(v, f(e)))
                self.u.append(v)
            elif k == 4:
                v = self.name('a')
                x, f = self.of_t(1)
                if r.random() < 0.5:
                    lines.append(f'{pad}var {v}: [N]T = [{x}; N]')
                    runs.append(lambda e, v=v, f=f: e.__setitem__(v, [f(e)] * e['N']))
                    self.arrays.append(v)
                else:
                    y, fy = self.of_u(1)
                    lines.append(f'{pad}var {v} = Held[T, U, N] {{ one: {y}, all: [{x}; N], mix: mix }}')

                    def hold(e, v=v, f=f, fy=fy):
                        one = fy(e)
                        e[f'{v}.all'], e[f'{v}.one'] = [f(e)] * e['N'], one
                    runs.append(hold)
                    self.arrays.append(f'{v}.all')
                    self.u.append(f'{v}.one')
            elif k == 5 and self.arrays:
                a = r.choice(self.arrays)
                (i, fi), (x, fx) = self.of_i(1), self.of_t(2)

                def store(e, a=a, fi=fi, fx=fx):
                    at = (fi(e) & 7) % e['N']
                    e[a][at] = fx(e)
                lines.append(f'{pad}{a}[({i} & 7) % N] = {x}')
                runs.append(store)
            elif k in (6, 7) and depth > 0:
                v = self.name('k')
                self.i.append(v)
                inner, run = self.stmts(r.randint(1, 3), pad + '    ', depth - 1)
                self.i.remove(v)
                lines += [f'{pad}loop {v} in 0..N {{', *inner, f'{pad}}}']

                def turns(e, v=v, run=run):
                    for i in range(e['N']):
                        e[v] = i
                        run(e)
                runs.append(turns)
            else:
                x, f = self.of_i(2)
                lines.append(f'{pad}_ = o.put({x})')
                runs.append(lambda e, f=f: e['o'].put(f(e)))
        if depth < 2:
            self.t, self.u, self.i, self.arrays = held
        return lines, lambda e: [f(e) for f in runs]


class Generic:
    def __init__(self, rng, index, before):
        body = Body(rng, index, before)
        self.index = index
        self.gives = rng.choice(['T', 'T', 'i64'])
        lines, self.body = body.stmts(rng.randint(2, 5), '    ', 2)
        x, self.last = body.of_t(2) if self.gives == 'T' else body.of_i(2)
        self.src = f'fn g{index}[T, U, N: i64]({PARAMS}) -> {self.gives} {{\n' + '\n'.join(lines) + f'\n    return {x}\n}}\n'

    def run(self, n_, x, y, u, n, mix, dig, conv, back, o):
        e = dict(N=n_, x=x, y=y, u=u, n=n, mix=mix, dig=dig, conv=conv, back=back, o=o)
        self.body(e)
        return self.last(e)


def program(rng):
    generics = []
    for i in range(rng.randint(2, 4)):
        generics.append(Generic(rng, i, list(generics)))
    kinds = rng.sample(KINDS, rng.randint(2, 4))
    fns, turned, tables = [], [], []
    for k in kinds:
        make, digest, mix = k.text
        fns.append(f'fn make_{k.short}(x: i64) -> {k.name} {{ return {make} }}\nfn dig_{k.short}(v: {k.name}) -> i64 {{ return {digest} }}\nfn mix_{k.short}(a: {k.name}, b: {k.name}) -> {k.name} {{ return {mix} }}')
        tables.append(f'let MIXES_{k.short}: [3]fn({k.name}, {k.name}) -> {k.name} = [mix_{k.short}, first[{k.name}], other[{k.name}]]')
        for j in kinds:
            turned.append(f'fn {j.short}_to_{k.short}(v: {j.name}) -> {k.name} {{ return make_{k.short}(dig_{j.short}(v)) }}')
    lines, want = [], []
    adds, keeps = Adds(), Keeps()
    over = Over(adds)
    sinks = [('&adds', adds), ('&keeps', keeps), ('&over', over)]
    for i in range(rng.randint(4, 7)):
        g, k, j = rng.choice(generics), rng.choice(kinds), rng.choice(kinds)
        size = rng.choice([1, 2, 3, 4, 9])
        a, b, c, n = (rng.choice([0, 1, 2, 3, 255, 256, 70000, -1, -5, rng.getrandbits(40)]) for _ in range(4))
        how = rng.randrange(4)
        named = [k.mix, lambda p, q: p, lambda p, q: q]
        if how == 0:
            mix, fm = f'mix_{k.short}', k.mix
        elif how == 1:
            at = rng.randrange(3)
            mix, fm = f'MIXES_{k.short}[{at}]', named[at]
        elif how == 2:
            # Chosen by what is known only while it runs.
            mix, at = f'MIXES_{k.short}[adds.s & 1]', None
            fm = None
        else:
            mix, fm = f'fn(a: {k.name}, b: {k.name}) -> {k.name} {{ return mix_{k.short}(b, a) }}', lambda p, q, k=k: k.mix(q, p)
        if fm is None:
            fm = named[adds.s & 1]
        o, po = rng.choice(sinks)
        got = g.run(size, k.make(a), k.make(b), j.make(c), n, fm, k.digest, lambda v: k.make(j.digest(v)), lambda v: j.make(k.digest(v)), po)
        call = f'g{g.index}[{k.name}, {j.name}, {size}](make_{k.short}({a}), make_{k.short}({b}), make_{j.short}({c}), {n}, {mix}, dig_{k.short}, {j.short}_to_{k.short}, {k.short}_to_{j.short}, {o})'
        lines.append(f'    out[{2 * i}] = {f"dig_{k.short}({call})" if g.gives == "T" else call}')
        lines.append(f'    out[{2 * i + 1}] = adds.s ^ keeps.sum() ^ over.by')
        want += [k.digest(got) if g.gives == 'T' else got, adds.s ^ keeps.sum() ^ over.by]
    total = len(want)
    nl = '\n'
    src = f'''{HEAD}
{nl.join(fns + turned)}
{nl.join(tables)}

{nl.join(g.src for g in generics)}
fn all() -> [{total}]i64 {{
    var out: [{total}]i64 = [0; {total}]
    var adds = Adds {{ s: 7 }}
    var keeps = Keeps {{ count: 0, last: [0; 4] }}
    var over = Over {{ to: &adds, by: 0 }}
{nl.join(lines)}
    return out
}}

let WHEN_COMPILING: [{total}]i64 = all()

fn main() {{
    let now = all()
    loop i in 0..{total} {{ io.println_i64(now[i]) }}
    loop i in 0..{total} {{ io.println_i64(WHEN_COMPILING[i]) }}
}}
'''
    return src, want + want


def bounded(rng, _):
    """A program whose run is short: calls inside loops inside calls soon grow long."""
    while True:
        seed = rng.getrandbits(48)
        count = [0]
        put = Adds.put, Keeps.put

        def counted(f):
            def g(self, x):
                count[0] += 1
                if count[0] > 20000:
                    raise OverflowError
                return f(self, x)
            return g
        Adds.put, Keeps.put = map(counted, put)
        steps = [0]

        def watch(*_):
            steps[0] += 1
            if steps[0] > 60000:
                raise OverflowError
        sys.setprofile(watch)
        try:
            import random
            return program(random.Random(seed))
        except OverflowError:
            continue
        finally:
            sys.setprofile(None)
            Adds.put, Keeps.put = put


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_given')
    a = ap.parse_args()
    sys.exit(1 if fuzz('g', a.strata, a.out, a.count, a.seed, bounded, compare_lines) else 0)
