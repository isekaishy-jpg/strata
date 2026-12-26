"""Fuzzer for generic functions, interfaces and callbacks. Each random function is written once with type
parameters, and once for every set of types it is called with, with these written in by hand (`f2_m7`).
The program calls both and asserts that they give the same, then sums up a hash of every result, which must
be the same number when the program runs, in either build, and when it is worked out when compiling."""
import argparse
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import fuzz  # noqa: E402

HEAD = '''use std.hash
use std.io

type P = { a: i64, b: u8 }
type Big = { a: [5]i64, s: str, o: ?u8 }
type C = | None | One(i64) | Two(u8, f32)
type K = | X | Y | Z
type D = distinct i32
type G0[T, U] = { t: T, u: U, o: ?T, k: i64 }
type G1[T] = { row: [3]T, two: (T, bool) }
type G2[T, N: i64] = { items: [N]T, n: i64 }
type Tag = interface { fn tag(n: i64) -> i64 }
type Seq[T] = interface { fn nth(i: i64) -> ?T, fn many() -> i64 }
type Hold[T] = { f: fn(T, i64) -> T, s: Seq[T], n: i64 }

fn P.tag(p: *P, n: i64) -> i64 { return p.a +% n * 3 }
fn Big.tag(p: *Big, n: i64) -> i64 { return p.a[2] +% n + p.s.len }
fn G0.tag[T, U](g: *G0[T, U], n: i64) -> i64 { return g.k +% n * sizeof(T) as i64 }
fn G1.nth[T](g: *G1[T], i: i64) -> ?T {
    if i >= 3 { return null }
    return g.row[i]
}
fn G1.many[T](_g: *G1[T]) -> i64 { return 3 }
fn G2.nth[T, N: i64](g: *G2[T, N], i: i64) -> ?T {
    if i >= g.n || i >= N { return null }
    return g.items[i]
}
fn G2.many[T, N: i64](g: *G2[T, N]) -> i64 { return g.n }
'''
BASE = ['i64', 'u8', 'i32', 'f32', 'f64', 'bool', 'str', 'P', 'Big', 'C', 'K', 'D']
# What is only passed on, or used by its parts: never compared, nor made of nothing.
HELD = ('ptr', 'fn', 'seq', 'row', 'hold', 'raw')
I, B = ('c', 'i64'), ('c', 'bool')
RECS = {0: ('G0', ['T', 'U']), 1: ('G1', ['T']), 2: ('G2', ['T', 'N'])}


def fields(t):
    k, a = t[1], t[2]
    if k == 0: return [('t', a[0]), ('u', a[1]), ('o', ('opt', a[0])), ('k', I)]
    if k == 1: return [('row', ('arr', 3, a[0])), ('two', ('tup', (a[0], B)))]
    return [('items', ('arr', a[1], a[0])), ('n', I)]


def subst(t, m):
    if isinstance(t, int): return t
    if t[0] == 'p': return m[t[1]]
    if t[0] == 'c': return t
    if t[0] == 'arr': return ('arr', subst(t[1], m), subst(t[2], m))
    if t[0] in ('tup',): return ('tup', tuple(subst(x, m) for x in t[1]))
    if t[0] == 'rec': return ('rec', t[1], tuple(subst(x, m) for x in t[2]))
    if t[0] == 'fn': return ('fn', tuple(subst(x, m) for x in t[1]), subst(t[2], m))
    return (t[0], subst(t[1], m))


def show(t):
    if isinstance(t, int): return str(t)
    k = t[0]
    if k in 'pc': return t[1]
    if k == 'opt': return '?' + show(t[1])
    if k == 'ptr': return '*' + show(t[1])
    if k == 'row': return '[]' + show(t[1])
    if k == 'arr': return f'[{show(t[1])}]{show(t[2])}'
    if k == 'tup': return '(' + ', '.join(map(show, t[1])) + ')'
    if k == 'fn': return 'fn(' + ', '.join(map(show, t[1])) + ') -> ' + show(t[2])
    if k == 'seq': return f'Seq[{show(t[1])}]'
    if k == 'hold': return f'Hold[{show(t[1])}]'
    if k == 'raw': return '^' + show(t[1])
    return RECS[t[1]][0] + '[' + ', '.join(map(show, t[2])) + ']'


def depth(t):
    if isinstance(t, int) or t[0] in 'pc': return 0
    if t[0] == 'arr': return 1 + depth(t[2])
    if t[0] == 'tup': return 1 + max(map(depth, t[1]))
    if t[0] == 'rec': return 1 + max(map(depth, t[2]))
    if t[0] == 'fn': return 0
    return 1 + depth(t[1])


class Fn:
    pass


class NoWay(Exception):
    """Nothing here is of the type wanted, and nothing makes one."""


class Gen:
    def __init__(self, r):
        self.r, self.fns, self.named, self.tab, self.n, self.inside = r, [], [], [], 0, 0

    def new(self, p='v'):
        self.n += 1
        return f'{p}{self.n}'

    def mark(self, x):
        self.tab.append(x)
        return f'\x01{len(self.tab) - 1}\x02'

    # Types and what is there
    def a_type(self, params, d=2, values=True):
        r = self.r
        if d == 0 or r.random() < .45:
            return r.choice([('p', p) for p in params if p != 'N'] * 3 + [I, ('c', r.choice(BASE))])
        k = r.choice(['opt', 'arr', 'tup', 'rec', 'rec'])
        sub = lambda: self.a_type(params, d - 1)
        if k == 'opt': return ('opt', sub())
        if k == 'arr': return ('arr', ('p', 'N') if 'N' in params and r.random() < .5 else r.randint(1, 4), sub())
        if k == 'tup': return ('tup', tuple(sub() for _ in range(r.randint(2, 3))))
        i = r.randint(0, 2)
        if i == 2: return ('rec', 2, (sub(), ('p', 'N') if 'N' in params and r.random() < .6 else r.randint(1, 4)))
        return ('rec', i, tuple(sub() for _ in RECS[i][1]))

    def paths(self, env, want=None, places=False):
        out = []
        def go(e, t, mut, d):
            if (want is None or t == want) and (mut or not places): out.append((e, t))
            if d == 0: return
            if e.endswith('.*'): e = e[:-2]
            if t[0] == 'rec':
                for f, ft in fields(t): go(f'{e}.{f}', ft, mut, d - 1)
            elif t[0] == 'arr': go(f'{e}[{self.index(t[1])}]', t[2], mut, d - 1)
            elif t[0] == 'tup':
                for i, x in enumerate(t[1]): go(f'{e}.{i}', x, mut, d - 1)
            elif t[0] == 'hold':
                for f, ft in (('f', ('fn', (t[1], I), t[1])), ('s', ('seq', t[1])), ('n', I)): go(f'{e}.{f}', ft, mut and f == 'n', d - 1)
            elif t[0] == 'raw': go(f'{e}[0]', t[1], True, d - 1)
            elif t[0] == 'ptr': go(f'{e}.*', t[1], True, d - 1)
        for name, t, mut in env: go(name, t, mut, 3)
        return out

    def index(self, n):
        s = show(n) if not isinstance(n, int) else str(n)
        if self.loops and self.r.random() < .5: return f'{self.r.choice(self.loops)} % {s}'
        return f'{self.r.randint(0, 5)} % {s}' if not isinstance(n, int) else str(self.r.randrange(n))

    def literal(self, t, env, d):
        r = self.r
        k = t[0]
        if k == 'opt': return 'null' if r.random() < .3 else self.make(t[1], env, d - 1)
        if k == 'arr':
            if not isinstance(t[1], int): return f'[{self.make(t[2], env, d - 1)}; {show(t[1])}]'
            if r.random() < .3: return f'[{self.make(t[2], env, d - 1)}; {t[1]}]'
            return '[' + ', '.join(self.make(t[2], env, d - 1) for _ in range(t[1])) + ']'
        if k == 'tup': return '(' + ', '.join(self.make(x, env, d - 1) for x in t[1]) + ')'
        if k == 'rec': return self.mark(t) + ' { ' + ', '.join(f'{f}: {self.make(x, env, d - 1)}' for f, x in fields(t)) + ' }'
        c = t[1]
        if c == 'i64': return self.number(env, d)
        if c == 'u8': return str(r.randint(0, 255))
        if c in ('i32',): return str(r.randint(0, 9999))
        if c == 'D': return str(r.randint(0, 99))
        if c in ('f32', 'f64'): return r.choice(['0.5', '1.25', '-3.0', '1000.0'])
        if c == 'bool': return self.cond(env) if d > 0 else r.choice(['true', 'false'])
        if c == 'str': return r.choice(['""', '"a"', '"hello"', '"a longer text here"'])
        if c == 'P': return f'P {{ a: {r.randint(-9, 99)}, b: {r.randint(0, 255)} }}'
        if c == 'Big': return f'Big {{ a: [{r.randint(0, 9)}, 2, {r.randint(0, 9)}, 4, 5], s: "{"xyz"[:r.randint(0, 3)]}", o: {r.choice(["null", "7"])} }}'
        if c == 'C': return r.choice(['C.None', f'C.One({r.randint(0, 9)})', f'C.Two({r.randint(0, 9)}, 1.5)'])
        if c == 'K': return r.choice(['K.X', 'K.Y', 'K.Z'])
        raise Exception(t)

    def number(self, env, d):
        r = self.r
        have = self.paths(env, I)
        k = r.random()
        if d > 0 and k < .25: return f'({self.number(env, d - 1)} {r.choice(["+%", "-%", "*%", "^", "&"])} {self.number(env, d - 1)})'
        if d > 0 and k < .33: return f'(sizeof({self.mark(self.a_type(self.params))}) as i64)'
        if have and k < .7: return r.choice(have)[0]
        if self.loops and k < .8: return r.choice(self.loops)
        if 'N' in self.params and k < .88: return 'N'
        return str(r.randint(0, 99))

    def cond(self, env):
        r = self.r
        k = r.random()
        ps = [p for p in self.paths(env) if p[1][0] not in HELD + ('opt',)]
        if k < .5 and ps:
            a = r.choice(ps)
            same = [p for p in ps if p[1] == a[1]]
            if a[1][0] == 'p': self.noopt.add(a[1][1])
            return f'{a[0]} {r.choice(["==", "!="])} {r.choice(same)[0]}'
        opts = [p for p in self.paths(env) if p[1][0] == 'opt' and ('.' in p[0] or '[' in p[0])]  # a name would be known to hold one
        if k < .7 and opts: return f'{r.choice(opts)[0]} {r.choice(["==", "!="])} null'
        bools = self.paths(env, B)
        if k < .85 and bools: return r.choice(bools)[0]
        return f'{self.number(env, 0)} {r.choice(["<", ">=", "=="])} {self.number(env, 0)}'

    def make(self, t, env, d=2):
        r = self.r
        have = self.paths(env, t)
        k = r.random()
        if have and k < .45 or d <= 0 and have: return r.choice(have)[0]
        if d > 0 and k < .55: return f'if {self.cond(env)} {{ {self.make(t, env, d - 1)} }} else {{ {self.make(t, env, d - 1)} }}'
        if d > 0 and k < .65:
            o = self.paths(env, ('opt', t))
            if o:
                v = self.new()
                return f'match {r.choice(o)[0]} {{ null => {self.make(t, env, d - 1)}, {v} => {r.choice([v, v, self.make(t, env + [(v, t, False)], d - 1)])} }}'
        if d > 0 and k < .8:
            fs = [p for p in self.paths(env) if p[1][0] == 'fn' and p[1][2] == t]
            if fs:
                f = r.choice(fs)
                return f'{f[0]}({", ".join(self.make(x, env, d - 1) for x in f[1][1])})'
        if d > 0 and k < .97:
            try: c = self.call(t, env, d)
            except NoWay: c = None
            if c: return c
        if t[0] == 'p':
            if not have: raise NoWay
            return r.choice(have)[0]
        return self.literal(t, env, d)

    # Calls of what is there already
    def call(self, want, env, d):
        r = self.r
        fs = [f for f in self.fns if self.unify(f.ret, want, {}) is not None]
        if not fs: return None
        f = r.choice(fs)
        m = dict(self.unify(f.ret, want, {}))
        for p in f.params:
            if p not in m:
                if p == 'N': m[p] = ('p', 'N') if 'N' in self.params and r.random() < .5 else r.randint(1, 4)
                else: m[p] = self.a_type(self.params, 1)
        if any(depth(x) > 3 for x in m.values()): return None
        if f.bound and not self.bound_ok(m['T']): return None
        if any(m[p][0] == 'opt' for p in f.noopt): return None
        self.noopt |= {m[p][1] for p in f.noopt if m[p][0] == 'p'}
        args = []
        plain = True
        for _, t in f.args:
            at = subst(t, m)
            if at[0] in HELD:
                a = self.special(at, env)
                if a is None: return None
                if at[0] in ('fn', 'seq'): plain = False
            else:
                have = self.paths(env, at)
                a = r.choice(have)[0] if have and r.random() < .7 else None
                if a is None: a, plain = self.make(at, env, d - 1), False
            args.append(a)
        return self.mark(('call', f, m, plain and r.random() < .7)) + '(' + ', '.join(args) + ')'

    def bound_ok(self, t):
        return t[0] == 'c' and t[1] in ('P', 'Big') or t[0] == 'rec' and t[1] == 0 or t[0] == 'p' and t[1] == 'T' and self.bound

    def special(self, t, env):
        have = self.paths(env, t)
        if have and self.r.random() < .6: return self.r.choice(have)[0]
        if t[0] == 'ptr':
            places = self.paths(env, t[1], places=True)
            return '&' + self.r.choice(places)[0] if places else None
        if t[0] == 'raw':
            rows = [p for p in self.paths(env, places=True) if p[1][0] == 'arr' and p[1][2] == t[1]]
            return f'^{self.r.choice(rows)[0]}[0]' if rows else None
        if t[0] == 'hold':
            f, q = self.special(('fn', (t[1], I), t[1]), env), self.special(('seq', t[1]), env)
            return f'{self.mark(t)} {{ f: {f}, s: {q}, n: {self.number(env, 0)} }}' if f and q else None
        if t[0] == 'row':
            rows = [p for p in self.paths(env) if p[1][0] == 'arr' and p[1][2] == t[1]]
            return self.r.choice(rows)[0] + '[..]' if rows else None
        if t[0] == 'seq':
            recs = [p for p in self.paths(env, places=True) if p[1][0] == 'rec' and p[1][1] in (1, 2) and p[1][2][0] == t[1]]
            return '&' + self.r.choice(recs)[0] if recs else None
        if t[0] == 'fn':
            for f in self.r.sample(self.named, len(self.named)):
                m = {}
                if len(f.args) == len(t[1]) and all(self.unify(a, b, m) is not None for (_, a), b in zip(f.args, t[1])) and self.unify(f.ret, t[2], m) is not None \
                        and all(q in m for q in f.params) and not (f.bound and not self.bound_ok(m['T'])) and not any(m[q][0] == 'opt' for q in f.noopt):
                    self.noopt |= {m[q][1] for q in f.noopt if m[q][0] == 'p'}
                    return self.mark(('call', f, m, False))
            if self.inside > 1: return None
            ns = [self.new('q') for _ in t[1]]
            saved, self.loops = self.loops, []
            saved_fns = self.fns
            self.inside += 1
            try: body = self.make(t[2], [(n, x, False) for n, x in zip(ns, t[1])], 1)
            except NoWay: body = None
            self.inside -= 1
            self.loops, self.fns = saved, saved_fns
            if body is None: return None
            return 'fn(' + ', '.join(f'{n}: {self.mark(x)}' for n, x in zip(ns, t[1])) + f') -> {self.mark(t[2])} {{ return {body} }}'

    def can(self, t, given):
        """Whether a `t` can be made of what is given: every type parameter in it is there by itself."""
        if isinstance(t, int): return True
        if t[0] == 'p': return t in given
        if t[0] == 'c': return True
        if t[0] == 'arr': return self.can(t[2], given)
        if t[0] in ('tup',): return all(self.can(x, given) for x in t[1])
        if t[0] == 'rec': return all(self.can(x, given) for x in t[2] if not isinstance(x, int) and x != ('p', 'N'))
        return self.can(t[1], given)

    def unify(self, a, b, m):
        if isinstance(a, int) or isinstance(b, int):
            if a == b: return m
            if not isinstance(a, int) and a == ('p', 'N') and m.get('N', b) == b: m['N'] = b; return m
            return None
        if a[0] == 'p':
            if a[1] == 'N': return m if m.setdefault('N', b) == b else None
            return m if m.setdefault(a[1], b) == b else None
        if a[0] != b[0]: return None
        if a[0] == 'c': return m if a == b else None
        if a[0] == 'arr': return m if self.unify(a[1], b[1], m) is not None and self.unify(a[2], b[2], m) is not None else None
        if a[0] == 'tup': return m if len(a[1]) == len(b[1]) and all(self.unify(x, y, m) is not None for x, y in zip(a[1], b[1])) else None
        if a[0] == 'rec': return m if a[1] == b[1] and all(self.unify(x, y, m) is not None for x, y in zip(a[2], b[2])) else None
        return m if self.unify(a[1], b[1], m) is not None else None

    # Statements
    def block(self, env, ind, depth_, n):
        r, out, env = self.r, [], list(env)
        pad = '    ' * ind
        for _ in range(n):
            k = r.random()
            if k < .4:
                t = self.a_type(self.params)
                v = self.new()
                mut = r.random() < .6
                e = self.make(t, env, 2)
                out.append(f'{pad}{"var" if mut else "let"} {v}: {self.mark(t)} = {e}')
                env.append((v, t, mut))
            elif k < .65:
                ps = [p for p in self.paths(env, places=True) if p[1][0] not in HELD]
                if ps:
                    e, t = r.choice(ps)
                    out.append(f'{pad}{e} = {self.make(t, env, 2)}')
            elif k < .69:
                t = ('hold', self.a_type(self.params, 1))
                e = self.special(t, env)
                if e:
                    v = self.new('h')
                    out.append(f'{pad}let {v}: {self.mark(t)} = {e}')
                    env.append((v, t, False))
            elif k < .8 and depth_:
                out.append(f'{pad}if {self.cond(env)} {{')
                out += self.block(env, ind + 1, depth_ - 1, r.randint(1, 2))
                if r.random() < .5:
                    out.append(f'{pad}}} else {{')
                    out += self.block(env, ind + 1, depth_ - 1, r.randint(1, 2))
                out.append(pad + '}')
            elif k < .88 and depth_:
                rows = [p for p in self.paths(env) if p[1][0] in ('arr', 'row')]
                seqs = [p for p in self.paths(env) if p[1][0] == 'seq']
                i = self.new('i')
                if seqs and r.random() < .5:
                    s, st = r.choice(seqs)
                    v = self.new()
                    out.append(f'{pad}loop {i} in 0..{s}.many() {{')
                    out.append(f'{pad}    let {v} = {s}.nth({i})')
                    self.loops.append(i)
                    out += self.block(env + [(v, ('opt', st[1]), False)], ind + 1, depth_ - 1, r.randint(1, 2))
                elif rows and r.random() < .6:
                    e, t = r.choice(rows)
                    v = self.new()
                    out.append(f'{pad}loop {i}, {v} in {e}{"[..]" if t[0] == "arr" else ""} {{')
                    self.loops.append(i)
                    out += self.block(env + [(v, t[2] if t[0] == 'arr' else t[1], False)], ind + 1, depth_ - 1, r.randint(1, 2))
                else:
                    out.append(f'{pad}loop {i} in 0..{"N" if "N" in self.params and r.random() < .5 else r.randint(1, 5)} {{')
                    self.loops.append(i)
                    out += self.block(env, ind + 1, depth_ - 1, r.randint(1, 2))
                self.loops.pop()
                out.append(pad + '}')
            elif self.bound:
                ns = [p for p in self.paths(env, I, places=True)]
                xs = [p for p in self.paths(env, ('p', 'T'), places=True)]
                if ns and xs:
                    v = self.new()
                    if r.random() < .5: out.append(f'{pad}{r.choice(ns)[0]} +%= {r.choice(xs)[0]}.tag({r.randint(0, 9)})')
                    else: out.append(f'{pad}let {v}: Tag = &{r.choice(xs)[0]}\n{pad}{r.choice(ns)[0]} +%= {v}.tag({r.randint(0, 9)})')
        self.env = env
        return out

    def function(self, i):
        r = self.r
        f = Fn()
        f.name = f'f{i}'
        f.params = ['T'] + (['U'] if r.random() < .5 else []) + (['N'] if r.random() < .4 else [])
        f.bound = self.bound = r.random() < .25
        self.noopt = f.noopt = set()
        self.params, self.loops = f.params, []
        f.args = [(f'x{i}', ('p', 'T'))]
        if 'U' in f.params: f.args.append((f'u{i}', ('p', 'U')))
        if 'N' in f.params: f.args.append((f'n{i}', ('arr', ('p', 'N'), ('p', 'T'))))
        small = r.random() < (.6 if i == 0 else .2)
        for _ in range(0 if small else r.randint(0, 3)):
            t = self.a_type(f.params)
            k = r.random()
            if k < .25: t = ('ptr', t)
            elif k < .5: t = ('fn', tuple(self.a_type(f.params, 1) for _ in range(r.randint(1, 2))), self.a_type(f.params, 1))
            elif k < .62: t = ('seq', self.a_type(f.params, 1))
            elif k < .72: t = ('row', t)
            elif k < .8: t = ('hold', self.a_type(f.params, 1))
            elif k < .88: t = ('raw', t)
            f.args.append((self.new('p'), t))
        f.ret = self.a_type(f.params)
        if small and 'N' not in f.params:
            f.args = f.args[:1] + [(self.new('p'), I)]
            f.params, f.ret = ['T'], ('p', 'T')
            self.params = f.params
        env = [(n, t, False) for n, t in f.args]
        w = self.new('w')
        body = [f'    var {w}: {self.mark(f.ret)} = {self.make(f.ret, env, 1)}', f'    var c{i} = {r.randint(0, 9)}']
        body += self.block(env + [(w, f.ret, True), (f'c{i}', I, True)], 1, 2, r.randint(2, 6))
        body.append(f'    return {r.choice([w, w, self.make(f.ret, self.env, 1)])}')
        f.body = '\n'.join(body)
        return f

    # Writing it out
    def write(self, text, m, mono):
        def one(k):
            x = self.tab[int(k.group(1))]
            if x[0] == 'call':
                _, f, targs, plain = x
                if m is None:
                    return f.name if plain else f.name + '[' + ', '.join(show(targs[p]) for p in f.params) + ']'
                full = {p: subst(t, m) if not isinstance(t, int) else t for p, t in targs.items()}
                return self.instance(f, full) if mono else f.name + ('' if plain else '[' + ', '.join(show(full[p]) for p in f.params) + ']')
            return show(x if m is None else subst(x, m))
        return re.sub('\x01(\\d+)\x02', one, text)

    def head(self, f, name, m):
        s = (lambda t: show(t)) if m is None else (lambda t: show(subst(t, m)))
        ps = '' if m is not None else '[' + ', '.join('N: i64' if p == 'N' else 'T: Tag' if p == 'T' and f.bound else p for p in f.params) + ']'
        return f'fn {name}{ps}(' + ', '.join(f'{n}: {s(t)}' for n, t in f.args) + f') -> {s(f.ret)} {{\n'

    def instance(self, f, m):
        key = (f.name, tuple(m[p] for p in f.params))
        if key not in self.made:
            name = f'{f.name}_m{len(self.made)}'
            self.made[key] = name
            n = re.sub(r'\bN\b', str(m.get('N')), self.write(f.body, m, True)) if 'N' in f.params else self.write(f.body, m, True)
            self.out.append(self.head(f, name, m) + n + '\n}\n')
        return self.made[key]


def program(r):
    g = Gen(r)
    for i in range(r.randint(3, 6)):
        g.fns.append(g.function(i))
        g.named.append(g.fns[-1])
    g.made, g.out = {}, []
    tests = []
    fns = g.fns
    for j in range(r.randint(6, 12)):
        f = r.choice(fns)
        g.params, g.loops, g.bound, g.noopt = [], [], False, set()
        m = {p: r.randint(1, 4) if p == 'N' else g.a_type([], r.choice([0, 0, 1, 2])) for p in f.params}
        for p in f.noopt:
            while m[p][0] == 'opt': m[p] = m[p][1]
        if f.bound: m['T'] = r.choice([('c', 'P'), ('c', 'Big'), ('rec', 0, (g.a_type([], 1), g.a_type([], 1)))])
        if sum(map(lambda t: depth(t) if not isinstance(t, int) else 0, m.values())) > 3: continue
        g.fns = []
        lines, args, after, plain = [], ([], []), [], True
        for n, t in f.args:
            t = subst(t, m)
            v = g.new('a')
            if t[0] == 'ptr':
                e = g.make(t[1], [], 2)
                lines += [f'        var {v}{s}: {show(t[1])} = {e}' for s in 'gm']
                args[0].append(f'&{v}g'); args[1].append(f'&{v}m')
                if t[1][0] != 'opt': after.append(f'{v}g == {v}m')
                continue
            if t[0] == 'fn':
                w = g.special(t, []); plain = False
                if w is None: break
                a = v; lines.append(f'        let {v}: {show(t)} = {w}')
            elif t[0] == 'seq':
                k = r.choice([('rec', 1, (t[1],)), ('rec', 2, (t[1], r.randint(1, 4)))]); plain = False
                a = f'&{v}'; lines.append(f'        var {v}: {show(k)} = {g.make(k, [], 2)}')
                if k[1] == 2: lines.append(f'        {v}.n = {r.randint(0, k[2][1])}')
            elif t[0] == 'raw':
                k = ('arr', r.randint(1, 5), t[1]); a = v
                e = g.make(k, [], 2)
                lines += [f'        var {v}{q}: {show(k)} = {e}' for q in 'gm']
                args[0].append(f'^{v}g[0]'); args[1].append(f'^{v}m[0]')
                if t[1][0] != 'opt': after.append(f'{v}g == {v}m')
                continue
            elif t[0] == 'hold':
                w = g.special(('fn', (t[1], I), t[1]), []); plain = False
                if w is None: break
                a = f'{v}h'
                lines.append(f'        var {v}: G1[{show(t[1])}] = {g.make(("rec", 1, (t[1],)), [], 2)}')
                lines.append(f'        let {a}: {show(t)} = {show(t)} {{ f: {w}, s: &{v}, n: {r.randint(0, 9)} }}')
            elif t[0] == 'row':
                k = ('arr', r.randint(1, 5), t[1]); a = f'{v}[..]'; lines.append(f'        let {v}: {show(k)} = {g.make(k, [], 2)}')
            else:
                a = v; lines.append(f'        let {v}: {show(t)} = {g.make(t, [], 2)}')
            args[0].append(a); args[1].append(a)
        else:
            g.fns = fns
            targs = '' if plain and r.random() < .5 else '[' + ', '.join(show(m[p]) for p in f.params) + ']'
            tests.append('    {\n' + '\n'.join(g.write(l, {}, False) for l in lines) + '\n')
            tests.append(f'        let g = {f.name}{targs}({", ".join(args[0])})\n')
            tests.append(f'        let m = {g.instance(f, m)}({", ".join(args[1])})\n')
            res = subst(f.ret, m)
            if res[0] == 'opt':
                tests.append('        assert((g == null) == (m == null))\n')
                if res[1][0] != 'opt': tests.append('        if g != null && m != null { assert(g == m) }\n')
            else: tests.append('        assert(g == m)\n')
            if res[0] == 'opt': tests.append('' if res[1][0] == 'opt' else '        sum = sum *% 31 +% match g { null => 7, hv => hash.of(&hv) }\n')
            else: tests.append('        sum = sum *% 31 +% hash.of(&g)\n')
            tests.append(''.join(f'        assert({a})\n        sum = sum *% 31 +% hash.of(&{a.split()[0]})\n' for a in after) + '    }\n')
        g.fns = fns
    general = '\n'.join(g.head(f, f.name, None) + g.write(f.body, None, False) + '\n}\n' for f in fns)
    src = f'''{HEAD}
{general}
{chr(10).join(g.out)}
fn all() -> u64 {{
    var sum: u64 = 1
{''.join(tests)}    return sum
}}

let WHEN_COMPILING: u64 = all()

fn main() {{
    io.println_i64(all() as i64)
    io.println_i64(WHEN_COMPILING as i64)
}}
'''
    return src.replace('.*[..]', '[..]'), None


def compare(stdout, rc, stderr, _):
    lines = stdout.split()
    if rc == 0 and len(lines) == 2 and lines[0] == lines[1]:
        return None
    return f'rc={rc} {lines} {stderr.strip()[:300]}'


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=150)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_generic')
    a = ap.parse_args()
    sys.exit(1 if fuzz('general', a.strata, a.out, a.count, a.seed, lambda rng, _: program(rng), compare) else 0)
