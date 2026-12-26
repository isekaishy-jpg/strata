"""Differential fuzzer for ordinary programs, where many things meet: records in lists, with text, choices,
optionals and lists of their own, changed through pointers, by methods, in loops over copies and over the
items themselves, by patterns that point in, and found by maps from text and from numbers; errors handed on
with `try`, and `defer`. A Python model of the same world is the oracle."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

NAMES = ['', 'a', 'b', 'ab', 'ann', 'bob', 'a long name of one', 'a long name of two']


def wrap(v):
    v &= (1 << 64) - 1
    return v - (1 << 64) if v >> 63 else v


def w32(v):
    v &= (1 << 32) - 1
    return v - (1 << 32) if v >> 31 else v


HEAD = '''use std.io
use std.map
use std.mem
use std.sort
use std.str
use std.vec

type Kind =
    | Idle
    | Move(i64, i32)
    | Say(str)
type Pos = { x: i32, y: i64 }
type Item = { name: str, n: i64, kind: Kind, tags: vec.Vec[str], at: ?i64, pos: Pos, on: bool }
type World = { items: vec.Vec[Item], counts: map.StrMap[i64], groups: map.HashMap[i64, vec.Vec[i64]], log: vec.Vec[str], total: i64 }

fn mix(h: i64, x: i64) -> i64 { return h *% 31 +% x }

fn of_text(s: str) -> i64 {
    var h = s.len
    loop c in ^s[..] { h = mix(h, c as i64) }
    return h
}

fn of_kind(k: Kind) -> i64 {
    return match k { Idle => 1, Move(a, b) => a *% 5 +% b as i64, Say(s) => of_text(s) +% 2 }
}

fn or_less(x: ?i64) -> i64 { return match x { null => -1, v => v } }

fn Item.sum(self: *Item) -> i64 {
    var h = mix(mix(of_text(self.name), self.n), of_kind(self.kind))
    loop t in self.tags.slice() { h = mix(h, of_text(t)) }
    h = mix(mix(h, or_less(self.at)), self.pos.x as i64)
    return mix(mix(h, self.pos.y), if self.on { 1 } else { 0 })
}

fn World.sum(self: *World) -> i64 {
    var h = self.total
    loop &it in self.items.slice() { h = mix(h, it.sum()) }
    loop e in self.counts.entries() { h = mix(mix(h, of_text(e.key)), e.value) }
    loop e in self.groups.entries() {
        h = mix(h, e.key)
        loop v in e.value.ptr[0..e.value.len] { h = mix(h, v) }
    }
    loop s in self.log.slice() { h = mix(h, of_text(s)) }
    return h
}

fn World.find(self: *World, name: str) -> ?*Item {
    loop &it in self.items.slice() {
        if it.name == name { return it }
    }
    return null
}

fn World.need(self: *World, name: str) -> *Item ! i64 {
    match self.find(name) {
        null => { return err(name.len) }
        it => { return ok(it) }
    }
}

fn by_number(a: Item, b: Item) -> i64 { return if a.n < b.n { -1 } else if a.n > b.n { 1 } else { 0 } }

'''


class Item:
    def __init__(self, name, n, kind, tags, at, pos, on):
        self.name, self.n, self.kind, self.tags, self.at, self.pos, self.on, self.had = name, n, kind, tags, at, pos, on, len(tags)

    def copy(self):
        return Item(self.name, self.n, self.kind, self.tags, self.at, list(self.pos), self.on)

    def take(self, o):
        self.name, self.n, self.kind, self.tags, self.at, self.pos[:], self.on = o.name, o.n, o.kind, o.tags, o.at, o.pos, o.on


def of_text(s):
    h = len(s)
    for c in s.encode():
        h = wrap(h * 31 + c)
    return h


def of_kind(k):
    return 1 if k[0] == 0 else wrap(k[1] * 5 + k[2]) if k[0] == 1 else wrap(of_text(k[1]) + 2)


def of_item(i):
    h = wrap(wrap(of_text(i.name) * 31 + i.n) * 31 + of_kind(i.kind))
    for t in i.tags:
        h = wrap(h * 31 + of_text(t))
    for x in (-1 if i.at is None else i.at, i.pos[0], i.pos[1], int(i.on)):
        h = wrap(h * 31 + x)
    return h


class World:
    def __init__(self):
        self.items, self.counts, self.groups, self.log, self.total = [], {}, {}, [], 0

    def sum(self):
        h = self.total
        for i in self.items:
            h = wrap(h * 31 + of_item(i))
        for k, v in self.counts.items():
            h = wrap(wrap(h * 31 + of_text(k)) * 31 + v)
        for k, g in self.groups.items():
            h = wrap(h * 31 + k)
            for v in g:
                h = wrap(h * 31 + v)
        for s in self.log:
            h = wrap(h * 31 + of_text(s))
        return h


class Out(Exception):
    pass


class Left(Out):
    def __init__(self, value, bad=False):
        self.value, self.bad = value, bad


class Stop(Out):
    pass


class Next(Out):
    pass


STEPS = [0]


def step():
    STEPS[0] += 1
    if STEPS[0] > 4000:
        raise OverflowError


class Func:
    """`fn NAME(w: *World, al: mem.Allocator, x: i64, s: str) -> i64 ! i64`, or one of an item, without `w`."""

    def __init__(self, rng, name, funcs):
        self.r, self.name, self.funcs, self.n = rng, name, funcs, 0
        self.item = rng.random() < .35
        # Whether it may move the items: then nobody calls it while pointing at one.
        self.moves = False
        self.fails = rng.random() < .5
        self.vars = {'i': ['x'], 's': ['s'], 'p': ['p'] if self.item else [], 'c': [], 'v': [], 'm': []}
        self.fixed = int(self.item)
        self.loops, self.deferring = 0, False
        body, run = self.block(0, 1, rng.randint(2, 6))
        last, f = self.i(2)
        self.run, self.last = run, f
        first = 'p: *Item' if self.item else 'w: *World'
        self.text = f'fn {name}({first}, al: mem.Allocator, x: i64, s: str) -> {"i64 ! i64" if self.fails else "i64"} {{\n' + ''.join(a + '\n' for a in body)
        self.text += f'    return {f"ok({last})" if self.fails else last}\n}}\n\n'

    def call(self, on, x, s):
        step()
        env = {'w': on, 'p': on, 'x': x, 's': s, 'defers': []}
        try:
            self.run(env)
            left = Left(self.last(env))
        except Left as e:
            left = e
        for d in reversed(env['defers']):
            d(env)
        return left

    def new(self, kind):
        self.n += 1
        return f'{kind}{self.n}'

    def pick(self, k):
        return self.r.choice(self.vars[k]) if self.vars[k] else None

    # Values: the text, and what gives the value of the names.
    def i(self, d):
        r = self.r
        c = r.randrange(16)
        if d <= 0 or c < 4:
            v = self.pick('i') if r.random() < .6 else self.pick('m')
            if v and r.random() < .75:
                return v, lambda e: e[v]
            k = r.randint(-4, 12)
            return (f'({k})' if k < 0 else str(k)), lambda e: k
        if c < 7:
            (a, f), (b, g) = self.i(d - 1), self.i(d - 1)
            op = r.choice(['+%', '-%', '*%', '^'])
            return f'({a} {op} {b})', lambda e: wrap({'+%': int.__add__, '-%': int.__sub__, '*%': int.__mul__, '^': int.__xor__}[op](f(e), g(e)))
        if c < 11:
            q = self.pick('p') if r.random() < .6 else self.pick('c')
            if q:
                return [(f'{q}.n', lambda e: e[q].n), (f'{q}.pos.x as i64', lambda e: e[q].pos[0]), (f'{q}.pos.y', lambda e: e[q].pos[1]), (f'or_less({q}.at)', lambda e: -1 if e[q].at is None else e[q].at),
                        (f'of_kind({q}.kind)', lambda e: of_kind(e[q].kind)), (f'{q}.name.len', lambda e: len(e[q].name)), (f'{q}.tags.len', lambda e: e[q].had if q[0] == 'c' else len(e[q].tags))][r.randrange(7)]
        if c == 11:
            t, f = self.s(d - 1)
            return f'of_text({t})', lambda e: of_text(f(e))
        if c == 12 and not self.item:
            t, f = self.s(d - 1)
            return f'or_less(w.counts.get({t}))', lambda e: e['w'].counts.get(f(e), -1)
        if c == 13:
            v = self.pick('v')
            if v:
                return f'{v}.len', lambda e: len(e[v])
        if c == 14:
            (q, h), (a, f), (b, g) = self.b(d - 1), self.i(d - 1), self.i(d - 1)
            return f'(if {q} {{ {a} }} else {{ {b} }})', lambda e: f(e) if h(e) else g(e)
        if self.item:
            return 'p.n', lambda e: e['p'].n
        return r.choice([('w.total', lambda e: e['w'].total), ('w.items.len', lambda e: len(e['w'].items)), ('w.log.len', lambda e: len(e['w'].log))])

    def s(self, d):
        r = self.r
        c = r.randrange(9)
        if c < 3 or d <= 0:
            v = self.pick('s')
            return v, lambda e: e[v]
        if c < 6:
            v = r.choice(NAMES)
            return f'"{v}"', lambda e: v
        q = self.pick('p') or self.pick('c')
        if c < 8 and q:
            return f'{q}.name', lambda e: e[q].name
        t, f = self.s(d - 1)
        return f'str.trim({t})', lambda e: f(e).strip(' ')

    def b(self, d):
        r = self.r
        c = r.randrange(7)
        if c < 3 or d <= 0:
            (a, f), (b, g) = self.i(d - 1), self.i(d - 1)
            op = r.choice(['<', '==', '>='])
            return f'({a} {op} {b})', lambda e: (lambda x, y: x < y if op == '<' else x == y if op == '==' else x >= y)(f(e), g(e))
        if c == 3:
            (a, f), (b, g) = self.s(d - 1), self.s(d - 1)
            return f'({a} == {b})', lambda e: f(e) == g(e)
        q = self.pick('p') or self.pick('c')
        if c == 4 and q:
            return f'{q}.on', lambda e: e[q].on
        if c == 5 and q:
            k, f = self.kind(d - 1)
            return f'({q}.kind == {k})', lambda e: e[q].kind == f(e)
        (a, f), (b, g) = self.b(d - 1), self.b(d - 1)
        return f'({a} && {b})', lambda e: f(e) and g(e)

    def kind(self, d):
        c = self.r.randrange(4)
        if c == 0:
            return 'Kind.Idle', lambda e: (0,)
        if c < 3:
            (a, f), (b, g) = self.i(d - 1), self.i(0)
            return f'Kind.Move({a}, ({b} & 1023) as i32)', lambda e: (1, f(e), g(e) & 1023)
        a, f = self.s(d - 1)
        return f'Kind.Say({a})', lambda e: (2, f(e))

    def made(self):
        (a, f), (b, g), (c, h), (d, k) = self.s(1), self.i(1), self.kind(1), self.i(1)
        at, on = self.r.random() < .5, self.r.random() < .5
        (m, y) = self.i(0)
        return (f'Item {{ name: {a}, n: {b}, kind: {c}, tags: vec.Vec.new[str](al), at: {m if at else "null"}, pos: Pos {{ x: ({d} & 255) as i32, y: {m} }}, on: {str(on).lower()} }}',
                lambda e: Item(f(e), g(e), h(e), [], y(e) if at else None, [k(e) & 255, y(e)], on))

    # Statements.
    def block(self, depth, ind, count=None):
        keep = {k: list(v) for k, v in self.vars.items()}
        lines, runs = [], []
        for _ in range(count or self.r.randint(1, 3)):
            text, run = self.stmt(depth, ind)
            lines += text
            runs.append(run)
        self.vars = keep

        def go(e):
            step()
            for f in runs:
                f(e)
        return lines, go

    def held(self):
        """Whether something here points at an item of the world."""
        return self.fixed > 0

    def inside(self, name, kind, depth, ind):
        """A block with one more name in it."""
        self.vars[kind].append(name)
        got = self.block(depth + 1, ind + 1)
        self.vars[kind].pop()
        return got

    def stmt(self, depth, ind):
        r, pad = self.r, '    ' * ind
        for _ in range(20):
            got = getattr(self, 's_' + r.choice(['let', 'let', 'set', 'field', 'field', 'field', 'if', 'loop', 'loop', 'push', 'drop', 'tag', 'count', 'group', 'kind', 'find', 'need', 'swap', 'call', 'call', 'leave', 'defer', 'list', 'total', 'copy',
                                                 'sort']))(depth, ind, pad)
            if got:
                return got
        a, f = self.i(2)
        n = self.new('i')
        self.vars['i'].append(n)
        return [f'{pad}let {n} = {a}'], lambda e: e.__setitem__(n, f(e))

    def s_let(self, depth, ind, pad):
        r = self.r
        if r.random() < .3:
            a, f = self.s(2)
            n = self.new('s')
            self.vars['s'].append(n)
            return [f'{pad}let {n} = {a}'], lambda e: e.__setitem__(n, f(e))
        a, f = self.i(3)
        n = self.new('i')
        mut = r.random() < .5
        self.vars['m' if mut else 'i'].append(n)
        return [f'{pad}{"var" if mut else "let"} {n}: i64 = {a}'], lambda e: e.__setitem__(n, f(e))

    def s_set(self, depth, ind, pad):
        n = self.pick('m')
        if not n:
            return None
        a, f = self.i(3)
        if self.r.random() < .5:
            return [f'{pad}{n} +%= {a}'], lambda e: e.__setitem__(n, wrap(e[n] + f(e)))
        return [f'{pad}{n} = {a}'], lambda e: e.__setitem__(n, f(e))

    def s_field(self, depth, ind, pad):
        q, r = self.pick('p'), self.r
        if not q:
            return None
        c = r.randrange(8)
        if c == 0:
            a, f = self.s(1)
            return [f'{pad}{q}.name = {a}'], lambda e: setattr(e[q], 'name', f(e))
        if c < 3:
            a, f = self.i(3)
            if r.random() < .5:
                return [f'{pad}{q}.n +%= {a}'], lambda e: (lambda old, v: setattr(e[q], 'n', wrap(old + v)))(e[q].n, f(e))
            return [f'{pad}{q}.n = {a}'], lambda e: setattr(e[q], 'n', f(e))
        if c == 3:
            a, f = self.kind(2)
            return [f'{pad}{q}.kind = {a}'], lambda e: setattr(e[q], 'kind', f(e))
        if c == 4:
            if r.random() < .3:
                return [f'{pad}{q}.at = null'], lambda e: setattr(e[q], 'at', None)
            a, f = self.i(2)
            return [f'{pad}{q}.at = {a}'], lambda e: setattr(e[q], 'at', f(e))
        if c == 5:
            (a, f), (b, g) = self.i(2), self.i(2)

            def put(e):
                x, y = w32(f(e) & 65535), g(e)
                e[q].pos[:] = [x, y]
            return [f'{pad}{q}.pos = Pos {{ x: ({a} & 65535) as i32, y: {b} }}'], put
        if c == 6:
            a, f = self.i(2)
            return [f'{pad}{q}.pos.y = {a}'], lambda e: e[q].pos.__setitem__(1, f(e))
        a, f = self.b(2)
        return [f'{pad}{q}.on = {a}'], lambda e: setattr(e[q], 'on', f(e))

    def s_if(self, depth, ind, pad):
        if depth > 2:
            return None
        a, f = self.b(2)
        t, g = self.block(depth + 1, ind + 1)
        if self.r.random() < .5:
            return [f'{pad}if {a} {{', *t, f'{pad}}}'], lambda e: g(e) if f(e) else None
        u, h = self.block(depth + 1, ind + 1)
        return [f'{pad}if {a} {{', *t, f'{pad}}} else {{', *u, f'{pad}}}'], lambda e: g(e) if f(e) else h(e)

    def s_loop(self, depth, ind, pad):
        r = self.r
        if depth > 2 or self.loops > 1:
            return None
        self.loops += 1
        how = r.randrange(6)
        extra = []
        if how == 0 or (self.item and how < 4):
            k = r.randint(1, 5)
            n = self.new('i')
            head, items, kind = f'loop {n} in 0..{k}', lambda e: list(range(k)), 'i'
        elif how < 4:
            by_name, number = how < 3, r.random() < .3
            n = self.new('p' if by_name else 'c')
            m = self.new('i')
            head = f'loop {m + ", " if number else ""}{"&" if by_name else ""}{n} in w.items.slice()'
            items, kind = lambda e: e['w'].items, n[0]
            if number:
                extra = [m]
        elif self.pick('v') and how == 4:
            v, n = self.pick('v'), self.new('i')
            head, items, kind = f'loop {n} in {v}.slice()', lambda e: e[v], 'i'
        else:
            q = self.pick('p')
            if not q:
                self.loops -= 1
                return None
            n = self.new('s')
            head, items, kind = f'loop {n} in {q}.tags.slice()', lambda e: e[q].tags, 's'
        over_tags = kind == 's'
        # Nothing that is gone through may grow meanwhile.
        self.fixed += 1
        if over_tags or how == 4:
            self.no_tags = getattr(self, 'no_tags', 0) + 1
        self.vars['i'] += extra
        body, run = self.inside(n, kind, depth, ind)
        for x in extra:
            self.vars['i'].remove(x)
        if over_tags or how == 4:
            self.no_tags -= 1
        self.fixed -= 1
        self.loops -= 1

        def loop(e):
            for k, x in enumerate(list(items(e))):
                step()
                e[n] = x.copy() if kind == 'c' else x
                for y in extra:
                    e[y] = k
                try:
                    run(e)
                except Stop:
                    break
                except Next:
                    pass
        return [f'{pad}{head} {{', *body, f'{pad}}}'], loop

    def s_push(self, depth, ind, pad):
        if self.held() or self.item:
            return None
        self.moves = True
        a, f = self.made()

        def push(e):
            if len(e['w'].items) < 12:
                e['w'].items.append(f(e))
        return [f'{pad}if w.items.len < 12 {{ w.items.push({a}) }}'], push

    def s_drop(self, depth, ind, pad):
        if self.held() or self.item or self.r.random() < .5:
            return None
        self.moves = True
        a, f = self.i(1)
        how = self.r.choice(['remove', 'swap_remove'])
        n = self.new('i')

        def drop(e):
            at, items = f(e) & 7, e['w'].items
            if at < len(items):
                gone = items[at]
                if how == 'remove':
                    del items[at]
                else:
                    items[at] = items[-1]
                    items.pop()
                e['w'].total = wrap(e['w'].total + gone.n)
        return [f'{pad}let {n} = {a} & 7', f'{pad}if {n} < w.items.len {{', f'{pad}    let gone = w.items.{how}({n})', f'{pad}    w.total +%= gone.n', f'{pad}}}'], drop

    def s_sort(self, depth, ind, pad):
        if self.held() or self.item or self.r.random() < .6:
            return None
        self.moves = True
        return [f'{pad}sort.stable(w.items.slice(), by_number, al)'], lambda e: e['w'].items.sort(key=lambda i: i.n)

    def s_tag(self, depth, ind, pad):
        q = self.pick('p')
        if not q or getattr(self, 'no_tags', 0):
            return None
        a, f = self.s(1)

        def tag(e):
            if len(e[q].tags) < 6:
                e[q].tags.append(f(e))
        return [f'{pad}if {q}.tags.len < 6 {{ {q}.tags.push({a}) }}'], tag

    def s_count(self, depth, ind, pad):
        if self.item:
            return None
        (a, f), (b, g) = self.s(1), self.i(2)

        def count(e):
            k, m = f(e), e['w'].counts
            m.setdefault(k, 0)
            v = g(e)
            m[k] = wrap(m[k] + v)
        return [f'{pad}w.counts.get_or_insert({a}, 0).* +%= {b}'], count

    def s_group(self, depth, ind, pad):
        if self.item or getattr(self, 'no_tags', 0):
            return None
        (a, f), (b, g) = self.i(1), self.i(2)

        def group(e):
            k = f(e) & 3
            v = g(e)
            e['w'].groups.setdefault(k, []).append(v)
        return [f'{pad}w.groups.get_or_insert({a} & 3, vec.Vec.new[i64](al)).push({b})'], group

    def s_kind(self, depth, ind, pad):
        q = self.pick('p')
        if not q or depth > 2:
            return None
        r = self.r
        a, f = self.i(2)
        n, m, t = self.new('i'), self.new('i'), self.new('s')
        if r.random() < .5:
            b, g = self.i(2)
            return ([f'{pad}match {q}.kind {{', f'{pad}    Move(&{n}, {m}) => {{ {n}.* +%= {a} }}', f'{pad}    Say(&{t}) if {t}.len > 3 => {{ {t}.* = {t}[1..] }}', f'{pad}    Idle => {{ {q}.n = {b} }}', f'{pad}    _ => {{}}', f'{pad}}}'],
                    lambda e: setattr(e[q], 'kind', (1, wrap(e[q].kind[1] + f(e)), e[q].kind[2])) if e[q].kind[0] == 1 else setattr(e[q], 'n', g(e)) if e[q].kind[0] == 0 else setattr(e[q], 'kind', (2, e[q].kind[1][1:])) if len(e[q].kind[1]) > 3 else None)
        one, f1 = self.inside(n, 'i', depth, ind + 1)
        two, f2 = self.inside(t, 's', depth, ind + 1)
        three, f3 = self.block(depth + 1, ind + 2)

        def go(e):
            k = e[q].kind
            if k[0] == 1:
                e[n] = wrap(k[1] + k[2])
                f1(e)
            elif k[0] == 2:
                e[t] = k[1]
                f2(e)
            else:
                f3(e)
        return ([f'{pad}match {q}.kind {{', f'{pad}    Move({n}a, {n}b) => {{', f'{pad}        let {n} = {n}a +% {n}b as i64', *one, f'{pad}    }}', f'{pad}    Say({t}) => {{', *two, f'{pad}    }}', f'{pad}    Idle => {{', *three,
                 f'{pad}    }}', f'{pad}}}'], go)

    def s_find(self, depth, ind, pad):
        if self.item or depth > 2:
            return None
        a, f = self.s(1)
        n = self.new('p')
        self.fixed += 1
        body, run = self.inside(n, 'p', depth, ind + 1)
        self.fixed -= 1
        other, no = self.block(depth + 1, ind + 2)

        def go(e):
            name = f(e)
            e[n] = next((i for i in e['w'].items if i.name == name), None)
            (no if e[n] is None else run)(e)
        return [f'{pad}match w.find({a}) {{', f'{pad}    null => {{', *other, f'{pad}    }}', f'{pad}    {n} => {{', *body, f'{pad}    }}', f'{pad}}}'], go

    def s_need(self, depth, ind, pad):
        if self.item or self.deferring:
            return None
        a, f = self.s(1)
        n = self.new('p')
        m = self.new('i')

        def seek(e):
            name = f(e)
            it = next((i for i in e['w'].items if i.name == name), None)
            if it is None:
                raise Left(len(name.encode()), True)
            return it
        if self.fails:
            b, g = self.i(2)

            def go(e):
                e[n] = seek(e)
                e[n].n = g(e)
            keep = list(self.vars['p'])
            self.vars['p'].append(n)
            b, g = self.i(2)
            self.vars['p'] = keep
            return [f'{pad}{{' if False else f'{pad}let {n} = try w.need({a})', f'{pad}{n}.n = {b}'], go
        self.vars['i'].append(m)

        def caught(e):
            try:
                e[m] = seek(e).n
            except Left as bad:
                e[m] = bad.value
        return [f'{pad}let {m} = match w.need({a}) {{ ok(it) => it.n, err(k) => k }}'], caught

    def s_swap(self, depth, ind, pad):
        if self.item:
            return None
        (a, f), (b, g) = self.i(1), self.i(1)
        n, m = self.new('i'), self.new('i')

        def swap(e):
            i, j, items = f(e) & 3, g(e) & 3, e['w'].items
            if i < len(items) and j < len(items):
                x = items[i].copy()
                items[i].take(items[j].copy())
                items[j].take(x)
        # An item's own list goes with it.
        if getattr(self, 'no_tags', 0):
            return None
        return ([f'{pad}let {n} = {a} & 3', f'{pad}let {m} = {b} & 3', f'{pad}if {n} < w.items.len && {m} < w.items.len {{', f'{pad}    let held = w.items.ptr[{n}]', f'{pad}    w.items.ptr[{n}] = w.items.ptr[{m}]', f'{pad}    w.items.ptr[{m}] = held', f'{pad}}}'], swap)

    def s_call(self, depth, ind, pad):
        r = self.r
        fs = [f for f in self.funcs if (f.item or not self.item) and not (f.moves and self.held()) and not getattr(self, 'no_tags', 0)]
        if not fs or self.deferring:
            return None
        f = r.choice(fs)
        self.moves |= f.moves
        on = self.pick('p') if f.item else 'w'
        if not on:
            return None
        (a, g), (b, h) = self.i(2), self.s(1)
        n = self.new('i')
        call = f'{f.name}({on}, al, {a}, {b})'
        tries = self.fails and r.random() < .6

        def go(e):
            left = f.call(e[on], g(e), h(e))
            if left.bad and tries:
                raise Left(left.value, True)
            e[n] = left.value
        self.vars['i'].append(n)
        if not f.fails:
            return [f'{pad}let {n} = {call}'], go
        if tries:
            return [f'{pad}let {n} = try {call}'], go
        return [f'{pad}let {n} = {call} catch |bad| {{ bad }}'], go

    def s_leave(self, depth, ind, pad):
        if not depth or self.deferring:
            return None
        (q, f), (a, g) = self.b(2), self.i(2)
        c = self.r.randrange(3)
        if c == 0 and self.loops:
            word = self.r.choice(['break', 'continue'])

            def out(e):
                if f(e):
                    raise (Stop if word == 'break' else Next)
            return [f'{pad}if {q} {{ {word} }}'], out
        bad = self.fails and c == 1

        def leave(e):
            if f(e):
                raise Left(g(e), bad)
        return [f'{pad}if {q} {{ return {f"err({a})" if bad else f"ok({a})" if self.fails else a} }}'], leave

    def s_defer(self, depth, ind, pad):
        if depth or self.item or self.deferring:
            return None
        k = self.r.randint(1, 9)
        return ([f'{pad}defer w.total = w.total *% 3 +% {k}'], lambda e: e['defers'].append(lambda e: setattr(e['w'], 'total', wrap(e['w'].total * 3 + k))))

    def s_list(self, depth, ind, pad):
        v = self.pick('v')
        if v and self.r.random() < .7:
            if getattr(self, 'no_tags', 0):
                return None
            a, f = self.i(2)

            def push(e):
                if len(e[v]) < 20:
                    e[v].append(f(e))
            return [f'{pad}if {v}.len < 20 {{ {v}.push({a}) }}'], push
        n = self.new('v')
        self.vars['v'].append(n)
        return [f'{pad}var {n} = vec.Vec.new[i64](al)'], lambda e: e.__setitem__(n, [])

    def s_total(self, depth, ind, pad):
        if self.item:
            return None
        if self.r.random() < .3:
            a, f = self.s(2)

            def log(e):
                if len(e['w'].log) < 20:
                    e['w'].log.append(f(e))
            return [f'{pad}if w.log.len < 20 {{ w.log.push({a}) }}'], log
        a, f = self.i(3)
        return [f'{pad}w.total = {a}'], lambda e: setattr(e['w'], 'total', f(e))

    def s_copy(self, depth, ind, pad):
        q = self.pick('p')
        if not q:
            return None
        n = self.new('c')
        self.vars['c'].append(n)
        return [f'{pad}let {n} = {q}.*'], lambda e: e.__setitem__(n, e[q].copy())


def program(rng, _):
    funcs = []
    for i in range(rng.randint(4, 8)):
        funcs.append(Func(rng, f'f{i}', list(funcs)))
    w, want, calls = World(), [], []
    for i in range(5):
        name, n = rng.choice(NAMES), rng.randint(-3, 9)
        w.items.append(Item(name, n, (1, n, 4) if i % 2 else (0,), [], None, [i, 2], False))
        calls.append(f'    w.items.push(Item {{ name: "{name}", n: {n}, kind: {f"Kind.Move({n}, 4)" if i % 2 else "Kind.Idle"}, tags: vec.Vec.new[str](al), at: null, pos: Pos {{ x: {i}, y: 2 }}, on: false }})\n')
    for _ in range(12):
        f = rng.choice(funcs)
        x, s = rng.randint(-3, 9), rng.choice(NAMES)
        if f.item and not w.items:
            continue
        k = rng.randrange(len(w.items)) if f.item else 0
        STEPS[0] = 0
        left = f.call(w.items[k] if f.item else w, x, s)
        call = f'{f.name}({f"&w.items.ptr[{k}]" if f.item else "&w"}, al, {x}, "{s}")'
        if f.fails:
            call = f'(match {call} {{ ok(v) => v, err(v) => v -% 1000 }})'
        calls.append(f'    io.println_i64({call})\n    io.println_i64(w.sum())\n')
        want += [wrap(left.value - 1000) if left.bad else left.value, w.sum()]
    text = HEAD + ''.join(f.text for f in funcs) + '''fn main() {
    var arena = mem.Arena.pages(1 << 30)
    let al: mem.Allocator = &arena
    var w = World { items: vec.Vec.new[Item](al), counts: map.StrMap.new[i64](al), groups: map.HashMap.new[i64, vec.Vec[i64]](al), log: vec.Vec.new[str](al), total: 0 }
''' + ''.join(calls) + '}\n'
    return text, want


def bounded(rng, it):
    """A program whose run is short."""
    import random
    while True:
        seed = rng.getrandbits(48)
        try:
            return program(random.Random(seed), it)
        except (OverflowError, RecursionError):
            continue


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_world')
    a = ap.parse_args()
    sys.exit(1 if fuzz('w', a.strata, a.out, a.count, a.seed, bounded, compare_lines) else 0)
