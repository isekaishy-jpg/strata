"""Differential fuzzer for what a function does on its way out, and for the ways to call one: `defer` and
`errdefer` in scopes left by `return`, `break`, `continue`, `try`, `loop try` and branches that leave; failures
passed on, caught, matched and held; calls by name, through a function value, an interface and a generic
function, which change what is read beside them; names declared again over those a `defer` holds. Each program
is run as it is, and once more while it is compiled, and checked against Python.
"""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz

M = 100003
HEAD = '''use std.fmt
use std.testing
type E = | Bad | At(i64) | Two(i64, bool)
type S = { t: i64, g: i64, xs: [4]i64 }
type R = { a: i64, b: i64, c: i64 }
type Step = interface {
    fn step(self, s: *S, a: i64, p: *i64) -> i64 ! E
    fn peek(self, a: i64) -> i64
}
type T0 = { n: i64 }
type T1 = { pad: [3]i64, n: i64 }
type T2 = { small: u8, n: i64, more: bool }
type It = { s: *S, at: i64, end: i64, bad: i64 }
fn S.log(s: *S, n: i64) { s.t = (s.t * 31 + n) % 1000003 }
fn S.out(s: *S, n: i64) -> i64 {
    s.log(n)
    s.g = (s.g + n) % 100003
    return (s.t + n) % 100003
}
fn code(e: E) -> i64 { return match e { Bad => 1, At(n) => (n * 3 + 2) % 100003, Two(n, b) => (n * 5 + if b { 3 } else { 4 }) % 100003 } }
fn It.next(it: *It) -> ?i64 ! E {
    it.s.log(it.at)
    if it.at == it.bad { return err(E.At(it.at)) }
    if it.at >= it.end { return ok(null) }
    it.at += 1
    return ok(it.at)
}
'''
STRUCTS = {0: 'T0 {{ n: {} }}', 1: 'T1 {{ pad: [7, 8, 9], n: {} }}', 2: 'T2 {{ small: 200, n: {}, more: true }}'}
RET = {'i': 'i64', 'ie': 'i64 ! E', 've': 'void ! E', 'o': '?i64', 're': 'R ! E', 'oe': '?i64 ! E'}


class Leave(Exception):
    def __init__(self, how, value=None):
        self.how, self.value = how, value


class TooLong(Exception):
    pass


class State:
    def __init__(self):
        self.t, self.g, self.xs, self.fuel = 7, 11, [1, 2, 3, 4], 30000

    def log(self, n):
        self.fuel -= 1
        if self.fuel < 0:
            raise TooLong
        self.t = (self.t * 31 + n) % 1000003

    def out(self, n):
        self.log(n)
        self.g = (self.g + n) % M
        return (self.t + n) % M


def code(e):
    return 1 if e[0] == 'Bad' else (e[1] * 3 + 2) % M if e[0] == 'At' else (e[1] * 5 + (3 if e[2] else 4)) % M


class Cell:
    """A place that a pointer may point to."""

    def __init__(self, v):
        self.v = v


class InState:
    def __init__(self, s, at):
        self.s, self.at = s, at

    def get(self):
        return self.s.g if self.at is None else self.s.xs[self.at]

    def put(self, v):
        if self.at is None:
            self.s.g = v
        else:
            self.s.xs[self.at] = v

    v = property(get, put)


class Fn:
    def __init__(self, name, ret, run):
        self.name, self.ret, self.run = name, ret, run


class Gen:
    """One function: every part is made as its text and a Python function of the frame `f`, a dict."""

    def __init__(self, r, fns, table, ret, selfish=False, steps=False):
        self.r, self.fns, self.table, self.ret = r, fns, table, ret
        self.selfish, self.steps = selfish, steps
        self.count = 0
        self.scopes = [{'a': ('int', 'a')}, {}]  # name -> (kind, key in the frame)
        self.loops = []
        self.deferred = 0
        self.size = r.randint(5, 22)
        self.labels = 0

    def key(self):
        self.count += 1
        return self.count

    def seen(self, *kinds):
        out = {}
        for s in self.scopes:
            out.update(s)
        return [(n, k) for n, (kind, k) in out.items() if kind in kinds]

    def name(self):
        used = self.seen('int', 'let', 'ptr', 'opt', 'res')
        if used and self.r.random() < .2:
            n = self.r.choice(used)[0]
            if n != 'a':
                return n
        return f'v{self.key()}'

    # -------------------------------------------------------- values, all from 0 to M - 1

    def place(self):
        """What may be written to: its text and a function giving its cell."""
        r = self.r
        opts = [('var', x) for x in self.seen('int') if x[0] != 'a'] * 2 + [('ptr', x) for x in self.seen('ptr')]
        opts += [('p', None), ('g', None), ('xs', None)] + ([('self', None)] if self.selfish else [])
        kind, x = r.choice(opts)
        if kind == 'var':
            return x[0], lambda f, k=x[1]: f[k]
        if kind == 'ptr':
            return x[0] + '.*', lambda f, k=x[1]: f[k].v
        if kind == 'p':
            return 'p.*', lambda f: f['p']
        if kind == 'g':
            return 's.g', lambda f: InState(f['s'], None)
        if kind == 'self':
            return 'self.n', lambda f: f['self']
        i = r.randrange(4)
        return f's.xs[{i}]', lambda f: InState(f['s'], i)

    def address(self):
        r = self.r
        t, c = self.place()
        if t == 'p.*' or t.endswith('.*'):
            return t[:-2], c
        return '&' + t, c

    def cond(self, d=1):
        r = self.r
        if r.random() < .2 and d > 0:
            (a, x), (b, y) = self.cond(d - 1), self.cond(d - 1)
            if r.random() < .5:
                return f'({a} && {b})', lambda f: x(f) and y(f)
            return f'({a} || {b})', lambda f: x(f) or y(f)
        a, x = self.value(d)
        k = r.random()
        if k < .4:
            m = r.randint(2, 4)
            n = r.randrange(m)
            return f'{a} % {m} == {n}', lambda f: x(f) % m == n
        b, y = self.value(d)
        return (f'{a} < {b}', lambda f: x(f) < y(f)) if k < .8 else (f'{a} != {b}', lambda f: x(f) != y(f))

    def value(self, d=2):
        r = self.r
        k = r.random()
        if d <= 0 or k < .3:
            k = r.random()
            ints = self.seen('int', 'let')
            if k < .2:
                n = r.choice([0, 1, 2, 3, 100002, r.randrange(M)])
                return str(n), lambda f: n
            if k < .7:
                n, key = r.choice(ints)
                return n, lambda f: f[key].v
            t, c = self.place()
            return t, lambda f: c(f).v
        if k < .6:
            (a, x), (b, y) = self.value(d - 1), self.value(d - 1)
            return f'(({a} * 31 + {b}) % {M})', lambda f: (x(f) * 31 + y(f)) % M
        if k < .7:
            a, x = self.value(d - 1)
            return f's.out({a})', lambda f: f['s'].out(x(f))
        if k < .78:
            (c, z), (a, x), (b, y) = self.cond(d - 1), self.value(d - 1), self.value(d - 1)
            return f'(if {c} {{ {a} }} else {{ {b} }})', lambda f: x(f) if z(f) else y(f)
        if k < .84:
            a, x = self.value(d - 1)
            return f's.xs[{a} % 4]', lambda f: f['s'].xs[x(f) % 4]
        if k < .88 and self.steps:
            a, x = self.value(d - 1)
            return f'x.peek({a})', lambda f: f['x'].peek(x(f))
        if k < .92:
            a, x = self.value(d - 1)
            b, sh = r.randrange(4), r.randrange(3)
            return f'((Bits {{ word: {a} as u32 }}).bytes[{b}] as i64)', lambda f: x(f) >> 8 * b & 255
        c = self.call('i')
        if c:
            return c
        c = None if self.deferred or not self.fails() else self.call('ie')
        if c is None:
            return self.value(d - 1)
        t, run = c
        return f'(try {t})', lambda f: self.passed(run(f))

    def fails(self):
        return self.ret.endswith('e')

    @staticmethod
    def passed(v):
        if v[0] == 'err':
            raise Leave('return', v)
        return v[1]

    def call(self, ret):
        """A call of something that returns a `ret`, or None."""
        r = self.r
        ways = [('fn', x) for x in self.fns if x.ret == ret]
        if ret == 'ie':
            ways += [('table', None)] * (2 if self.table else 0) + [('obj', x) for x in self.seen('obj')] * 2 + [('gen', x) for x in self.seen('obj')]
            ways += [('face', x) for x in self.seen('face')] * 2 + ([('x', None)] * 3 if self.steps else [])
        if not ways:
            return None
        kind, x = r.choice(ways)
        if kind == 'table':
            i, at = self.value(0)
        a, av = self.value(1)
        p, pv = self.address()
        args = f'(s, {a}, {p})'
        if kind == 'fn':
            return x.name + args, lambda f: x.run(f['s'], av(f), pv(f))
        if kind == 'table':
            table = self.table
            return f'TABLE[{i} % {len(table)}]{args}', lambda f: table[at(f) % len(table)].run(f['s'], av(f), pv(f))
        if kind == 'x':
            return f'x.step{args}', lambda f: f['x'].step(f['s'], av(f), pv(f))
        if kind == 'gen' and self.generic:
            g = r.choice(self.generic)
            return f'{g.name}(s, &{x[0]}, {a}, {p})', lambda f: g.run(f['s'], av(f), pv(f), f[x[1]])
        return f'{x[0]}.step{args}', lambda f: f[x[1]].v.step(f['s'], av(f), pv(f)) if kind == 'face' else f[x[1]].step(f['s'], av(f), pv(f))

    def error(self):
        r = self.r
        k = r.randrange(3)
        if k == 0:
            return 'E.Bad', lambda f: ('Bad',)
        a, x = self.value(1)
        if k == 1:
            return f'E.At({a})', lambda f: ('At', x(f))
        c, y = self.cond(0)
        return f'E.Two({a}, {c})', lambda f: ('Two', x(f), y(f))

    def leave(self, err=None):
        """A way out of the function or of a loop."""
        r = self.r
        if self.loops and (self.deferred or r.random() < .6):
            label, mine = r.choice(self.loops)
            how = r.choice(['break', 'continue'])
            if mine is self.loops[-1][1] and r.random() < .6:
                return how, self.raiser(how, mine)
            return f"{how} '{label}", self.raiser(how, mine)
        if self.deferred:
            return None
        t, v = self.result(err)

        def out(f):
            raise Leave('return', v(f))
        return f'return {t}', out

    @staticmethod
    def raiser(how, mine):
        def out(f):
            raise Leave(how, mine)
        return out

    def result(self, err=None):
        r = self.r
        if self.fails():
            if err and r.random() < .5:
                return f'err({err[0]})', lambda f: ('err', f[err[1]])
            if r.random() < .35:
                t, v = self.error()
                return f'err({t})', lambda f: ('err', v(f))
            if r.random() < .3 and self.ret != 'i':
                c = self.call(self.ret)
                if c:
                    return c
        if self.ret == 've':
            return 'ok()', lambda f: ('ok', None)
        if self.ret[0] == 'o' and r.random() < .3:
            return ('ok(null)', lambda f: ('ok', None)) if self.fails() else ('null', lambda f: None)
        a, x = self.value(2)
        if self.ret == 're':
            (b, y), (c, z) = self.value(1), self.value(1)
            return f'ok(R {{ a: {a}, b: {b}, c: {c} }})', lambda f: ('ok', (x(f), y(f), z(f)))
        if self.fails():
            return f'ok({a})', lambda f: ('ok', x(f))
        return a, x

    def scoped(self, kinds, make):
        """What `make` gives, with the names `kinds` in sight."""
        self.scopes.append(dict(kinds))
        out = make()
        self.scopes.pop()
        return out

    def branch(self, names, err=None):
        """A branch's value, or its way out."""
        def make():
            w = self.leave(err) if self.r.random() < .35 else None
            return w or self.value(1)
        return self.scoped(names, make)

    def given(self):
        """What is given to a name: a value, or a way out."""
        r = self.r
        k = r.random()
        if k < .3:
            return self.value(3)
        if k < .45:
            (c, z), (a, x) = self.cond(), self.value(1)
            w = self.leave()
            if w is None:
                return a, x
            if r.random() < .5:
                return f'if {c} {{ {a} }} else {{ {w[0]} }}', lambda f: x(f) if z(f) else w[1](f)
            return f'if {c} {{ {w[0]} }} else {{ {a} }}', lambda f: w[1](f) if z(f) else x(f)
        ret = r.choice(['ie', 'ie', 'ie', 're', 'o', 'oe'])
        held = self.seen('res')
        if held and r.random() < .4:
            n, key = r.choice(held)
            c = n, lambda f, key=key: f[key]
            ret = 'ie'
        else:
            c = self.call(ret)
        if c is None:
            return self.value(2)
        t, run = c
        if ret == 'ie' and r.random() < .5:
            e, key = f'e{self.key()}', self.key()
            names = {e: ('err', key)}
            body, does = [], []
            self.scopes.append(names)
            if r.random() < .4:
                body, does = self.stmts(r.randint(1, 2))
            w = self.leave((e, key)) if r.random() < .4 else None
            w = w or (f'(code({e}) + {(v := self.value(1))[0]}) % {M}', lambda f: (code(f[key]) + v[1](f)) % M)
            self.scopes.pop()
            text = w[0] if not body and w[0].split()[0] in ('return', 'break', 'continue') and r.random() < .5 else '{\n' + '\n'.join(body + [w[0]]) + '\n}'

            def catch(f):
                got = run(f)
                if got[0] == 'ok':
                    return got[1]
                f[key] = got[1]
                return self.scope(f, does, w[1])
            return f'{t} catch |{e}| {text}', catch
        e, ek, v, vk = f'e{self.key()}', self.key(), f'w{self.key()}', self.key()
        bad = self.branch({e: ('err', ek)}, (e, ek))
        good = self.scoped({v: ('let', vk)}, lambda: self.value(1))
        none = self.branch({})
        if ret == 're':
            pat = f'R {{ a: _, b: {v}, c: _ }}' if r.random() < .5 else f'R {{ b: {v}, .. }}'
            arms = [f'ok({pat}) => {good[0]}', f'err({e}) => {bad[0]}']
        elif ret == 'ie':
            arms = [f'ok({v}) => {good[0]}', f'err({e}) => {bad[0]}']
        elif ret == 'o':
            arms = [f'null => {none[0]}', f'{v} => {good[0]}']
        else:
            arms = [f'ok({v}) => match {v} {{ null => {none[0]}, {v} => {good[0]} }}', f'err({e}) => {bad[0]}']

        def match(f):
            got = run(f)
            if ret == 'o':
                got = ('ok', got)
            if got[0] == 'err':
                f[ek] = got[1]
                return bad[1](f)
            if got[1] is None:
                return none[1](f)
            f[vk] = Cell(got[1][1] if ret == 're' else got[1])
            return good[1](f)
        return f'match {t} {{\n' + ',\n'.join(arms) + '\n}', match

    # -------------------------------------------------------- statements

    @staticmethod
    def kept(at):
        at.v %= M

    @staticmethod
    def scope(f, does, value=None):
        """Run a scope, and on every way out what it put off."""
        later, was = [], f.get('later')
        f['later'] = later
        bad = False
        try:
            for d in does:
                d(f)
            got = value(f) if value else None
            bad = isinstance(got, tuple) and got[0] == 'err'
            return got
        except Leave as w:
            bad = w.how == 'return' and isinstance(w.value, tuple) and w.value[0] == 'err'
            raise
        finally:
            if sys.exc_info()[0] is not TooLong:
                for only_bad, run in reversed(later):
                    if bad or not only_bad:
                        run(f)
            f['later'] = was

    def block(self, n, names=(), end=None):
        self.scopes.append(dict(names))
        lines, does = self.stmts(n)
        if end:
            t, d = end()
            lines, does = lines + [t], does + [d]
        self.scopes.pop()
        return '{\n' + '\n'.join(lines) + '\n}', lambda f: self.scope(f, does)

    def stmts(self, n):
        lines, does = [], []
        for _ in range(n):
            if self.size <= 0:
                break
            self.size -= 1
            t, d = self.stmt()
            lines.append(t)
            does.append(d)
        if not lines:
            a, x = self.value(1)
            lines, does = [f's.log({a})'], [lambda f: f['s'].log(x(f))]
        return lines, does

    def declare(self, kind, mk):
        t, v = mk()
        n, key = self.name(), self.key()
        self.scopes[-1][n] = (kind, key)
        return n, key, t, v

    def stmt(self):
        r = self.r
        k = r.random()
        inner = lambda: r.randint(1, 4)
        if k < .1:
            a, x = self.value(2)
            return f's.log({a})', lambda f: f['s'].log(x(f))
        if k < .24:
            how = r.choice(['var', 'let'])
            n, key, t, v = self.declare('int' if how == 'var' else 'let', self.given)

            def let(f):
                got = v(f)
                f[key] = Cell(got)
            return f'{how} {n}: i64 = {t}', let
        if k < .36:
            t, c = self.place()
            if r.random() < .3:
                a, x = self.value(2)

                def add(f):
                    # What `x += e` adds to is read before `e` is worked out.
                    at = c(f)
                    was = at.v
                    at.v = was + x(f) % 50000
                    self.kept(at)
                return f'{t} += {a} % 50000\n{t} = {t} % {M}', add
            a, x = self.given()
            if r.random() < .25:
                i, at = self.value(1)

                def store(f):
                    where = at(f) % 4
                    got = x(f)
                    f['s'].xs[where] = got
                return f's.xs[{i} % 4] = {a}', store

            def put(f):
                got = x(f)
                c(f).v = got
            return f'{t} = {a}', put
        if k < .5:
            if r.random() < .6:
                a, x = self.value(2)
                t, d = f's.log({a})', lambda f: f['s'].log(x(f))
            else:
                was, self.loops = self.loops, []
                self.deferred += 1
                t, d = self.block(inner())
                self.deferred -= 1
                self.loops = was
            if t.startswith('s.log') and 'try' in t:
                return t, d
            bad = self.fails() and not self.deferred and r.random() < .5
            return f'{"errdefer" if bad else "defer"} {t}', lambda f: f['later'].append((bad, d))
        if k < .62:
            c, z = self.cond()
            a, x = self.block(inner(), end=self.leave if r.random() < .4 and (self.loops or not self.deferred) else None)
            if r.random() < .5:
                return f'if {c} {a}', lambda f: x(f) if z(f) else None
            b, y = self.block(inner())
            return f'if {c} {a} else {b}', lambda f: x(f) if z(f) else y(f)
        if k < .78:
            return self.loop()
        if k < .82:
            return self.block(inner())
        if k < .87:
            c = None if self.deferred or not self.fails() else self.call('ve')
            if c:
                t, run = c
                return f'try {t}', lambda f: self.passed(run(f))
            c = self.call('ie')
            if c:
                t, run = c
                return f'_ = {t}', lambda f: run(f) and None
        if k < .92:
            c = self.call('o')
            if c and (self.loops or not self.deferred):
                n, key, t, run = self.declare('null', lambda: c)
                w = self.leave()
                self.scopes[-1][n] = ('let', key)

                def opt(f):
                    got = run(f)
                    if got is None:
                        w[1](f)
                    f[key] = Cell(got)
                return f'let {n} = {t}\nif {n} == null {{ {w[0]} }}', opt
        if k < .96:
            c = self.call('ie')
            if c:
                n, key, t, run = self.declare('res', lambda: c)

                def hold(f):
                    f[key] = run(f)
                return f'let {n} = {t}\nif ({n} catch 5) == 6 {{ s.log(1) }}', lambda f: (hold(f), f['s'].log(1) if f[key] == ('ok', 6) else None)
        t, c = self.address()
        n, key = self.name(), self.key()
        # An address is not held where what it points to is declared again.
        self.scopes[-1][n] = ('ptr', key)

        def ptr(f):
            f[key] = Cell(c(f))
        return f'let {n} = {t}', ptr

    def loop(self):
        r = self.r
        self.labels += 1
        label, mine = f'l{self.labels}', object()
        n, key = self.name(), self.key()
        kind = r.choice(['range', 'range', 'items', 'places', 'try', 'while'])
        if kind == 'try' and (self.deferred or not self.fails()):
            kind = 'while'
        if kind == 'range':
            lo, hi = r.randrange(3), r.randrange(3, 6)
            head, names = f'{n} in {lo}..{hi}', {n: ('let', key)}
            turns = lambda f: (Cell(i) for i in range(lo, hi))
        elif kind == 'items':
            head, names = f'{n} in s.xs[..]', {n: ('let', key)}
            turns = lambda f: (Cell(f['s'].xs[i]) for i in range(4))
        elif kind == 'places':
            head, names = f'&{n} in s.xs[1..]', {n: ('ptr', key)}
            turns = lambda f: (Cell(InState(f['s'], i)) for i in range(1, 4))
        elif kind == 'try':
            end, bad = r.randrange(4), r.randrange(6)
            it = f'it{self.key()}'
            head, names = f'try {n} in {it}', {n: ('let', key)}

            def turns(f):
                at = 0
                while True:
                    f['s'].log(at)
                    if at == bad:
                        raise Leave('return', ('err', ('At', at)))
                    if at >= end:
                        return
                    at += 1
                    yield Cell(at)
        else:
            (c, z), w, most = self.cond(), f'n{self.key()}', r.randint(1, 5)
            head, names = f'{w} < {most} && {c}', {}

            def turns(f):
                i = 0
                while i < most and z(f):
                    i += 1
                    yield None
        self.loops.append((label, mine))
        body, does = self.block(r.randint(1, 4), names)
        self.loops.pop()
        if kind == 'while':
            body = f'{{\n{w} += 1\n' + body[2:]

        def run(f):
            for item in turns(f):
                f['s'].log(0) if False else None
                f['s'].fuel -= 1
                if item is not None:
                    f[key] = item
                try:
                    does(f)
                except Leave as l:
                    if l.how == 'return' or l.value is not mine:
                        raise
                    if l.how == 'break':
                        break
        text = f"'{label}: loop {head} {body}"
        if kind == 'try':
            text = f'var {it} = It {{ s: s, at: 0, end: {end}, bad: {bad} }}\n{text}'
        if kind == 'while':
            text = f'var {w} = 0\n{text}'
        return text, run

    # -------------------------------------------------------- the function

    def make(self, head, generic=()):
        r = self.r
        self.generic = generic
        lines, does = [], []
        if self.table is not None and generic and r.random() < .7:
            for i in range(r.randint(1, 3)):
                kind, n = r.randrange(3), r.randrange(M)
                key = self.key()
                self.scopes[0][f'o{i}'] = ('obj', key)
                lines.append(f'var o{i} = {STRUCTS[kind].format(n)}')
                does.append(lambda f, key=key, kind=kind, n=n: f.__setitem__(key, self.kinds[kind](n)))
            first = r.choice(self.seen('obj'))
            key = self.key()
            lines.append(f'var face: Step = &{first[0]}')
            does.append(lambda f: f.__setitem__(key, Cell(f[first[1]])))
            self.scopes[0]['face'] = ('face', key)
            for n, k in self.seen('obj'):
                if r.random() < .4:
                    c, z = self.cond(1)
                    lines.append(f'if {c} {{ face = &{n} }}')
                    does.append(lambda f, z=z, k=k: setattr(f[key], 'v', f[k]) if z(f) else None)
        a, b = self.stmts(r.randint(2, 7))
        t, v = self.result()
        lines += a + [f'return {t}']
        does += b

        def run(s, a, p, x=None):
            f = {'s': s, 'a': Cell(a), 'p': p, 'x': x, 'self': x}
            s.fuel -= 3
            if s.fuel < 0:
                raise TooLong
            try:
                return self.scope(f, does, v)
            except Leave as w:
                return w.value
        return f'{head} -> {RET[self.ret]} {{\n' + '\n'.join(lines) + '\n}', run


def attempt(r):
    text = [HEAD.replace('type R =', 'type Bits = union { word: u32, bytes: [4]u8 }\ntype R =')]
    fns, kinds = [], {}
    args = 's: *S, a: i64, p: *i64'

    def add(name, ret, table=None, generic=()):
        g = Gen(r, list(fns), table, ret)
        g.kinds = kinds
        t, run = g.make(f'fn {name}({args})', generic)
        text.append(t)
        fns.append(Fn(name, ret, run))
    for i in range(r.randint(2, 4)):
        add(f'f{i}', r.choice(['ie', 'ie', 've', 'o', 'i', 're', 'oe']))
    add('last', 'ie')
    for i in range(3):
        g = Gen(r, list(fns), None, 'ie', selfish=True)
        t, run = g.make(f'fn T{i}.step(self: *T{i}, {args})')
        text.append(t)
        mul = r.randrange(1, 50)
        text.append(f'fn T{i}.peek(self: *T{i}, a: i64) -> i64 {{ return (self.n * {mul} + a) % {M} }}')

        class Thing(Cell):
            step = (lambda run: lambda self, s, a, p: run(s, a, p, self))(run)
            peek = (lambda mul: lambda self, a: (self.v * mul + a) % M)(mul)
        kinds[i] = Thing
    table = [f for f in fns if f.ret == 'ie']
    text.append(f'let TABLE: [{len(table)}]fn(*S, i64, *i64) -> i64 ! E = [{", ".join(f.name for f in table)}]')
    generic = []
    for i in range(2):
        g = Gen(r, list(fns), table, 'ie', steps=True)
        t, run = g.make(f'fn g{i}[X: Step](s: *S, x: *X, a: i64, p: *i64)')
        text.append(t)
        generic.append(Fn(f'g{i}', 'ie', run))
    for i in range(r.randint(1, 3)):
        add(f'h{i}', r.choice(['ie', 'ie', 'i', 'o', 've']), table, generic)
    add('top', 'ie', table, generic)
    text.append('''fn total(a: i64) -> i64 {
    var s = S { t: 7, g: 11, xs: [1, 2, 3, 4] }
    var y = 5
    let r = match top(&s, a, &y) { ok(v) => v, err(e) => code(e) + 200000 }
    return ((s.t * 7 + s.g) * 11 + y) * 13 + r + s.xs[0] + s.xs[1] * 3 + s.xs[2] * 5 + s.xs[3] * 7
}''')

    def total(a):
        s, y = State(), Cell(5)
        got = fns[-1].run(s, a, y)
        v = got[1] if got[0] == 'ok' else code(got[1]) + 200000
        return ((s.t * 7 + s.g) * 11 + y.v) * 13 + v + s.xs[0] + s.xs[1] * 3 + s.xs[2] * 5 + s.xs[3] * 7
    given = [r.randrange(M) for _ in range(4)]
    want = [total(a) for a in given] + [total(given[0])]
    lines = [f'    var a{i} = {a}\n    testing.keep(&a{i})\n    fmt.println("{{}}", total(a{i}))' for i, a in enumerate(given)]
    text.append('up fn main() {\n' + '\n'.join(lines) + f'\n    fmt.println("{{}}", $total({given[0]}))\n}}\n')
    return '\n'.join(text), want


def program(r):
    while True:
        try:
            return attempt(r)
        except TooLong:
            pass


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=6001)
    ap.add_argument('--out', default='target/checkpoint/fuzz_leave', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('leave', a.strata, a.out, a.count, a.seed, lambda rng, it: program(rng), compare_lines) else 0)


if __name__ == '__main__':
    main()
