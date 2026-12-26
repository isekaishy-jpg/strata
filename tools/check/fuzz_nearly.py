"""Differential fuzzer for code that is nearly what the compiler makes faster, and mostly not quite: loops that copy or
clear, bytes put together into a number and taken apart again, loops over items of an odd size, small arrays worked
lane by lane, the same two numbers compared twice, records made of parts of others. Each function begins as the plain
form of one of these and is then changed in up to three places: another step, limit, distance, order, type or
operator, a value kept from the turn before, something written in between. All of it works on one piece of memory, in
which what is read may lie over what is written. Run by Python as the oracle."""
import argparse
import os
import re
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402
from fuzz_arrays import least  # noqa: E402
from fuzz_float import rnd, whole as to_whole  # noqa: E402

SIZE = 1024  # the bytes of the memory, and where `p` and `q` point into it
P, M64 = 320, (1 << 64) - 1
WIDTH = {'u8': 1, 'i8': 1, 'u16': 2, 'i16': 2, 'u32': 4, 'i32': 4, 'u64': 8, 'i64': 8, 'f32': 4, 'f64': 8}
TEXT = {'<': lambda a, b: a < b, '<=': lambda a, b: a <= b, '>': lambda a, b: a > b, '>=': lambda a, b: a >= b, '==': lambda a, b: a == b, '!=': lambda a, b: a != b}
WHOLE = {'+%': lambda a, b: a + b, '-%': lambda a, b: a - b, '*%': lambda a, b: a * b, '&': lambda a, b: a & b, '|': lambda a, b: a | b,
         '^': lambda a, b: a ^ b, '<<': lambda a, b: a << b, '>>': lambda a, b: a >> b}


class Out(Exception):
    """A place outside the memory, or a loop that is too long: the function is not used."""


class Leave(Exception):
    pass


class Next(Exception):
    pass


def cut(v, t):
    if t[0] == 'f':
        return rnd(float(v), t)
    bits = WIDTH[t] * 8
    v &= (1 << bits) - 1
    return v - (1 << bits) if t[0] == 'i' and v >> (bits - 1) else v


# An expression is its text, its type and what works it out from the names' values.
class E:
    def __init__(self, text, t, run):
        self.text, self.t, self.run = text, t, run


def bare(a):
    """Its text without the brackets around it all, where they are its own."""
    deep = 0
    for k, c in enumerate(a.text):
        deep += (c == '(') - (c == ')')
        if deep == 0:
            return a.text[1:-1] if k and k == len(a.text) - 1 and c == ')' else a.text
    return a.text


def num(c, t='i64'):
    return E(f'({c})' if c < 0 else str(c), t, lambda e: c)


def var(name, t='i64'):
    return E(name, t, lambda e: e[name])


def op(o, a, b):
    if o in TEXT:
        return E(f'({a.text} {o} {b.text})', 'bool', lambda e: TEXT[o](a.run(e), b.run(e)))
    if a.t[0] == 'f':
        return E(f'({a.text} {o} {b.text})', a.t, lambda e: rnd({'+': lambda x, y: x + y, '-': lambda x, y: x - y, '*': lambda x, y: x * y}[o](a.run(e), b.run(e)), a.t))
    return E(f'({a.text} {o} {b.text})', a.t, lambda e: cut(WHOLE[o](a.run(e), b.run(e)), a.t))


def to(t, a):
    return a if t == a.t else E(f'({a.text} as {t})', t, lambda e: cut(a.run(e), t))


def load(p, at, more=''):
    """`p[at]`, where `p` is `(name, type of an item, how many of them are one step)`."""
    name, t, n = p
    return E(f'{name}_{n if n > 1 else ""}{t}[{bare(at)}]{more and f"[{more}]"}', t, lambda e: e['room'].get(e[name] + (at.run(e) * n + int(more or 0)) * WIDTH[t], t))


# A statement is its lines and what does it.
def let(name, a, word='let'):
    def do(e):
        e[name] = a.run(e)
    return [f'{word} {name}{": " + a.t if a.text.strip("()-").replace(".", "").isdigit() else ""} = {a.text}'], do


def put(name, a):
    return let(name, a)[0][:0] + [f'{name} = {a.text}'], let(name, a)[1]


def store(p, at, a, more=''):
    place = load(p, at, more)
    name, t, n = p

    def do(e):
        v = a.run(e)
        e['room'].put(e[name] + (at.run(e) * n + int(more or 0)) * WIDTH[t], t, v)
    return [f'{place.text} = {a.text}'], do


def all_of(some):
    def do(e):
        for _, one in some:
            one(e)
    return [x for lines, _ in some for x in lines], do


def inside(lines):
    return ['    ' + x for x in lines]


def when(cond, yes, no=None):
    (a, fa), (b, fb) = all_of(yes), all_of(no or [])
    return [f'if {bare(cond)} {{'] + inside(a) + (['} else {'] + inside(b) if no else []) + ['}'], lambda e: (fa if cond.run(e) else fb)(e)


def loop(cond, body):
    lines, turn = all_of(body)

    def do(e):
        try:
            while cond.run(e):
                e['fuel'] -= 1
                if e['fuel'] < 0:
                    raise Out
                try:
                    turn(e)
                except Next:
                    pass
        except Leave:
            pass
    return [f'loop {bare(cond)} {{'] + inside(lines) + ['}'], do


def leave(e):
    raise Leave


def goes_on(e):
    raise Next


I, N, X, S = var('i'), var('n'), var('x'), var('s')


def plus(a, c):
    return a if c == 0 else op('+%' if c > 0 else '-%', a, num(abs(c)))


def add(a):
    """`s` takes in a number."""
    return put('s', op('+%', op('*%', S, num(31)), to('i64', a)))


def once(some):
    """A name is made once, however many of the changes want it."""
    names = {}
    for x in some:
        names.setdefault(x[0][0].split(' ')[1].strip(':'), x)
    return list(names.values())


def copying(r):
    """A loop that copies or clears."""
    t = r.choice(['u8', 'u8', 'u16', 'i32', 'u32', 'i64', 'u64'])
    p, q = ('p', t, 1), ('q', t if r.random() < .85 else r.choice([x for x in WIDTH if x[0] != 'f']), 1)
    lim, step, a, b, op_, clears = N, 1, r.choice([0, 0, 0, 1, 5, -2]), r.choice([0, 0, 0, 1, 3, -4]), '<', r.random() < .3
    at = lambda c: plus(I, c)
    value = num(0, t) if clears else to(t, var('v', q[1]))
    first, extra, after, before, where = num(r.choice([0, 0, 0, 1, 3])), [], [], [], 'end'
    for _ in range(r.choice([0, 1, 1, 1, 2, 3])):
        what = r.randrange(16)
        if what == 0:
            op_ = r.choice(['<=', '!=', '>'])
        elif what == 1:
            step = r.choice([2, 3, 4])
        elif what == 2:
            where = r.choice(['first', 'middle'])
        elif what == 3:
            c = r.choice([2, 3])
            at = lambda k, c=c: plus(op('*%', I, num(c)), k)
        elif what == 4:
            at = lambda k: plus(op('-%', op('-%', N, num(1)), I), k)
        elif what == 5:
            at = lambda k: plus(op('&', I, num(7)), k)
        elif what == 6:
            value = to(t, r.choice([op('+%', to('i64', value), num(1)), X, I, num(r.choice([1, 5, 255])), op('^', X, I)]))
        elif what == 8:
            extra.append(add(value))
        elif what == 9:
            before.append(let('last', num(7, t), 'var'))
            extra.append(put('last', value))
            after.append(add(var('last', t)))
        elif what == 10:
            before.append(let('last', num(9, t), 'var'))
            had, value = value, var('last', t)
            extra.append(put('last', had))
        elif what == 11:
            before.append(let('c', num(0), 'var'))
            extra.append(put('c', op('+%', var('c'), num(1))))
            after.append(add(var('c')))
        elif what == 12:
            extra.append(store(p, at(r.randrange(1, 9)), value))
        elif what == 13:
            before.append(let('m', N, 'var'))
            lim = var('m')
            extra.append(put('m', op('-%', lim, r.choice([num(0), num(1), op('&', I, num(1))]))))
        elif what == 14:
            extra.append(when(op('==', op('&', to('i64', value), num(15)), num(r.randrange(16))), [r.choice([(['break'], leave), add(I)])]))
        elif what == 15:
            lim = to('i64', load(('p', 'i64', 1), num(r.choice([-1, 0, 2]))))
            before.append(store(('p', 'i64', 1), num(0), N))
        elif what == 7:
            extra.append(put('x', op('+%', X, to('i64', load(p, at(r.randrange(-3, 4)))))))
            after.append(add(X))
    body = [] if clears else [let('v', load(q, at(b)))]
    body.append(store(p, at(a), value))
    for one in extra:
        body.insert(r.randrange(0 if clears else 1, len(body) + 1), one)
    body.insert({'end': len(body), 'first': 0, 'middle': min(1, len(body))}[where], put('i', plus(I, step)))
    out = [let('i', first, 'var')] + once(before) + [loop(op(op_, I, lim), body)] + after + [add(I)]
    if r.random() < .3:
        out.append(loop(op('<', I, plus(N, r.randrange(1, 9))), [store(p, plus(I, a), num(0, t)), put('i', plus(I, 1))]))
    return out


def joining(r):
    """Bytes put together into a number."""
    w = r.choice([1, 1, 1, 2, 4])
    total = r.choice([k for k in (2, 4, 4, 8) if k > w])
    n = total // w
    whole = r.choice([t for t in ('u16', 'u32', 'u64', 'i64') if WIDTH[t] >= total])
    base = r.choice([num(0), X, I])
    first, turned = r.randrange(-3, 6), r.random() < .4
    parts = [[first + (n - 1 - k if turned else k), k * w * 8, f'u{w * 8}', 'p'] for k in range(n)]
    ops, twice, between = ['|', '|', '+%', '^'], None, []
    for _ in range(r.choice([0, 1, 1, 1, 2])):
        what, one = r.randrange(8), r.choice(parts)
        if what == 0:
            one[0] += r.choice([-1, 1, 2, n])
        elif what == 1:
            one[1] = r.choice([s for s in (0, 1, 7, 8, 9, 16, 24, 32, 40, 48) if s < WIDTH[whole] * 8])
        elif what == 2:
            one[2] = f'i{w * 8}'
        elif what == 3:
            one[3] = 'q'
        elif what == 4:
            ops = ['-%', '&', '|']
        elif what == 5:
            twice = r.randrange(n)
        elif what in (6, 7):
            t = r.choice([one[2], 'u8', 'i64'])
            between.append(store((r.choice('pq'), t, 1), plus(base, r.randrange(-1, 6)) if t != 'i64' else num(r.randrange(-1, 2)), to(t, X)))
    if r.random() < .5:
        r.shuffle(parts)
    out, terms = [], []
    named = bool(between) or r.random() < .5
    for k, (off, up, t, of) in enumerate(parts):
        v = load((of, t, 1), plus(base, off))
        if named:
            out.append(let(f'v{k}', v))
            v = var(f'v{k}', t)
        if twice == k:
            out.append(add(v))
        v = to(whole, v)
        terms.append(op('<<', v, num(up, whole)) if up or r.random() < .1 else v)
    for one in between:
        out.insert(r.randrange(len(out) + 1), one)
    while len(terms) > 1:
        k = r.randrange(len(terms) - 1) if r.random() < .4 else 0
        o = r.choice(ops)
        if r.random() < .8:
            ops = [o]
        terms[k:k + 2] = [op(o, terms[k], terms[k + 1])]
    out += [let('got', terms[0]), add(var('got', whole))]
    if r.random() < .2:
        out.append(add(var('v0', parts[0][2]) if named else X))
    return [let('i', num(r.randrange(4)), 'var')] + ([loop(op('<', I, N), out + [put('i', plus(I, r.choice([1, n])))])] if r.random() < .4 else out)


def parting(r):
    """A number stored byte after byte, or constants."""
    w = r.choice([1, 1, 1, 2, 4])
    total = r.choice([k for k in (2, 4, 4, 8) if k > w])
    n, t = total // w, f'u{w * 8}'
    base = r.choice([num(0), X, I])
    first, turned, constant = r.randrange(-3, 6), r.random() < .4, r.random() < .3
    parts = [[first + (n - 1 - k if turned else k), k * w * 8, 'v', 'p', t] for k in range(n)]
    if turned and r.random() < .8:
        parts.reverse()
    between = []
    for _ in range(r.choice([0, 1, 1, 1, 2])):
        what, one = r.randrange(9), r.choice(parts)
        if what == 0:
            one[0] += r.choice([-1, 1, 2, n])
        elif what == 1:
            one[1] = r.choice([0, 1, 7, 8, 9, 16, 24, 32, 40, 48])
        elif what == 2:
            one[2] = 'x'
        elif what == 3:
            one[3] = 'q'
        elif what == 4:
            one[4] = r.choice(['u8', 'u16', 'u32'])
        elif what == 5:
            r.shuffle(parts)
        elif what == 6:
            between.append(put('v', op('+%', var('v'), num(r.choice([1, 256, 65537])))))
        elif what == 7:
            between.append(add(load((r.choice('pq'), r.choice([t, 'u8', 'i64']), 1), num(r.randrange(-1, 5)))))
        elif what == 8:
            between.append(store((r.choice('pq'), t, 1), plus(base, r.randrange(-1, 6)), to(t, N)))
    out = []
    for off, up, of, where, t in parts:
        v = num(r.choice([0, 0, 1, 127, 128, 255]), t) if constant and r.random() < .95 else to(t, op('>>', var(of), num(up)) if up else var(of))
        out.append(store((where, t, 1), plus(base, off), v))
    for one in between:
        out.insert(r.randrange(len(out) + 1), one)
    got = [let('i', num(r.randrange(4)), 'var'), let('v', op('*%', X, num(r.choice([1, 0x0102030405060708, 0x1122334455667788]))), 'var')]
    return got + ([loop(op('<', I, N), out + [put('i', plus(I, r.choice([1, n])))])] if r.random() < .3 else out)


def stepping(r):
    """A loop over items whose size no address can be multiplied by."""
    t = r.choice(['u8', 'u16', 'i32', 'i64'])
    n = r.choice([3, 5, 6, 7, 12])
    p, q = ('p', t, n), ('q', t, n)
    item = lambda of=p, c=0: load(of, plus(I, c), str(r.randrange(of[2])))
    lim, before, after, tail = N, [], [], [put('i', plus(I, 1))]
    body = [add(item()), when(op('>', to('i64', item(q)), num(40)), [store(p, I, to(t, S), str(r.randrange(n)))])]
    for _ in range(r.choice([0, 1, 1, 2, 3])):
        what = r.randrange(12)
        if what == 0:
            body.append(when(op('==', op('&', S, num(3)), num(1)), [put('i', plus(I, r.choice([1, 2])))]))
        elif what == 1:
            body.append(add(I))
        elif what == 2:
            q = ('q', t, r.choice([3, 5, 7, 2]))
            body.append(add(item(q)))
        elif what == 3:
            lim = var('m')
            before.append(let('m', N, 'var'))
            body.append(when(op('==', op('&', S, num(7)), num(2)), [put('m', plus(lim, r.choice([-1, 1])))]))
        elif what == 4:
            before.append(let('k', num(0), 'var'))
            body.insert(0, add(load(p, var('k'), str(r.randrange(n)))))
            body.append(put('k', I))
        elif what == 5:
            after.append(add(item(p, -1)))
        elif what == 6:
            body.append(when(op('==', op('&', S, num(15)), num(3)), [r.choice([(['break'], leave), (['i += 1', 'continue'], lambda e: (e.__setitem__('i', e['i'] + 1), goes_on(e)))])]))
        elif what == 7:
            tail = r.choice([[put('i', plus(I, 2))], tail + [add(item())]])
        elif what == 8:
            body.append(add(item(p, r.choice([-1, 1, 2]))))
        elif what == 9:
            before.append(let('at', E(f'^p_{n}{t}[0]', 'p', lambda e: e['p'])))
            body.append(add(E(f'at[i][{0}]', t, lambda e: e['room'].get(e['p'] + e['i'] * n * WIDTH[t], t))))
        elif what == 10:
            name = f'j{len(body)}'
            j = var(name)
            body.append(all_of([let(name, num(0), 'var'), loop(op('<', j, num(r.randrange(1, 4)) if r.random() < .5 else plus(I, 1)), [add(load(p, j, '0')), put(name, plus(j, 1))])]))
        elif what == 11:
            body.append(add(op('*%', I, num(n * WIDTH[t]))))
    whole = [loop(op('<', I, lim), body + tail)]
    if r.random() < .3:
        whole += r.choice([[], [put('i', num(0))]]) + [loop(op('<', I, plus(N, 2)), [add(item(p)), when(op('>', S, num(9)), [store(p, I, to(t, I), '1')]), put('i', plus(I, 1))])]
    return [let('i', num(r.choice([0, 0, 1, 2])), 'var')] + once(before) + whole + after + [add(I)]


def lanes(r):
    """A small array worked item by item, all alike or nearly, or the bits of as many comparisons."""
    t = r.choice(['f32', 'f64'])
    n, asks = r.choice([2, 3, 4, 4, 5, 8]), r.random() < .4
    bits = f'(math.{t}_to_bits(%s) as i64)'
    out, k = [], [0]

    def side(deep=0):
        """One text for each lane."""
        if deep < 2 and r.random() < .5:
            a, b, o = side(deep + 1), side(deep + 1), r.choice('+-*')
            all_ = [o] * n
            if r.random() < .15:
                all_[r.randrange(n)] = r.choice('+-*')
            return [op(o, x, y) for o, x, y in zip(all_, a, b)]
        if deep < 2 and r.random() < .3:
            # One operation of `std.math` on each lane, a choice for each, or whole numbers made floats.
            how = r.choice(['abs', 'floor', 'min', 'max', 'choose', 'whole', 'whole'])
            if how == 'whole':
                w, of, first = r.choice(['u8', 'i8', 'u16', 'i16', 'i32', 'u32']), r.choice('pq'), r.randrange(-2, 5)
                all_ = [w] * n
                if r.random() < .2:
                    all_[r.randrange(n)] = r.choice(['u8', 'i8', 'u16', 'i16', 'i32', 'u32'])
                skip = r.randrange(n) if r.random() < .15 else n
                return [to(t, load((of, w, 1), num(first + c + (c >= skip)))) for c, w in enumerate(all_)]
            a, b = side(deep + 1), side(deep + 1)
            if how == 'choose':
                yes, no, o = side(2), side(2), r.choice(list(TEXT))
                all_ = [o] * n
                if r.random() < .2:
                    all_[r.randrange(n)] = r.choice(list(TEXT))
                return [E(f'(if {bare(op(o, a, b))} {{ {bare(y)} }} else {{ {bare(z)} }})', t, lambda e, c=op(o, a, b), y=y, z=z: (y if c.run(e) else z).run(e)) for o, a, b, y, z in zip(all_, a, b, yes, no)]
            all_ = [how] * n
            if r.random() < .2:
                all_[r.randrange(n)] = r.choice(['abs', 'floor'] if how in ('abs', 'floor') else ['min', 'max'])
            if how in ('abs', 'floor'):
                return [E(f'math.{f}({bare(x)})', t, lambda e, f=f, x=x: abs(x.run(e)) if f == 'abs' else to_whole(x.run(e), 'floor')) for f, x in zip(all_, a)]
            return [E(f'math.{f}({bare(x)}, {bare(y)})', t, lambda e, x=x, y=y, by=1.0 if f == 'min' else -1.0: least(x.run(e), y.run(e), by)) for f, x, y in zip(all_, a, b)]
        if r.random() < .15:
            return [var('f', t)] * n
        of, first = r.choice('pq'), r.randrange(-2, 5)
        at = [first + c for c in range(n)]
        if r.random() < .2:
            at[r.randrange(n)] += r.choice([-1, 1])
        items = [load((of, t, 1), num(c)) for c in at]
        if r.random() < .4:
            k[0] += 1
            for c, x in enumerate(items):
                out.append(let(f'v{k[0]}_{c}', x))
            return [var(f'v{k[0]}_{c}', t) for c in range(n)]
        return items

    def written():
        return r.choice([store((r.choice('pq'), t, 1), num(r.randrange(-1, 5)), var('f', t)), put('f', load(('q', t, 1), num(r.randrange(-1, 4))))])
    before = [let('f', load(('p', t, 1), num(0)), 'var')]
    for _ in range(r.choice([1, 2, 3])):
        if r.random() < .3:
            out.append(written())
        a = side()
        if asks:
            b, o = side(), r.choice(list(TEXT))
            all_ = [o] * n
            if r.random() < .25:
                all_[r.randrange(n)] = r.choice(list(TEXT))
            k[0] += 1
            each = [op(o, x, y) for o, x, y in zip(all_, a, b)]
            if r.random() < .2:
                each[r.randrange(n)] = each[0]
            if r.random() < .5:
                for c, x in enumerate(each):
                    out.append(let(f'b{k[0]}_{c}', x))
                    if r.random() < .08:
                        out.append(written())
                each = [var(f'b{k[0]}_{c}', 'bool') for c in range(n)]
            out.append(add(E(f'(bits.mask([{", ".join(x.text for x in each)}]) as i64)', 'i64', lambda e, each=each: sum(1 << c for c, x in enumerate(each) if x.run(e)))))
            continue
        k[0] += 1
        name = f'r{k[0]}'

        def row(e, name=name, a=a):
            e[name] = [x.run(e) for x in a]
        out.append(([f'let {name}: [{n}]{t} = [{", ".join(x.text for x in a)}]'], row))
        if r.random() < .3:
            out.append(written())
        of, first = r.choice('pq'), r.randrange(-2, 5)
        for c in range(n) if r.random() < .9 else r.sample(range(n), n):
            place = first + c + (r.choice([-1, 1]) if r.random() < .04 else 0)
            out.append(store((of, t, 1), num(place), E(f'{name}[{c}]', t, lambda e, c=c, name=name: e[name][c])))
            if r.random() < .04:
                out.append(written())
    out.append(add(E(bits % 'f', 'i64', lambda e: cut(int.from_bytes(struct.pack('<' + t[1:].replace('32', 'f').replace('64', 'd'), e['f']), 'little'), 'i64' if t == 'f64' else 'u32'))))
    return before + [let('i', num(0), 'var')] + ([loop(op('<', I, num(2)), out + [put('i', plus(I, 1))])] if r.random() < .3 else out + [add(I)])


def asking(r):
    """The same two numbers compared twice, one of them or the answer changed in between."""
    p, q = ('p', 'i32', 1), ('q', 'i32', 1)
    a, b = var('a'), var('b')
    more = [put(r.choice('ab'), op(r.choice(['+%', '-%', '^']), r.choice([a, b]), num(r.randrange(1, 4)))) for _ in range(2)]
    first, second = (op(r.choice(list(TEXT)), *r.choice([(a, b), (a, b), (b, a), (a, num(r.randrange(-2, 3)))])) for _ in range(2))
    ends = lambda: r.choice([add(num(r.choice([1, 1, 2, 3]))), put('i', plus(I, 1)), store(p, I, to('i32', a)), add(b), put('a', b), put('b', num(1))])
    inner = [when(second, [ends()], [ends()] if r.random() < .8 else None)]
    if r.random() < .3:
        inner.insert(0, more[0])
    if r.random() < .5:
        body = [let('t', first)] + [x for x in more if r.random() < .5] + [when(var('t', 'bool'), *([[ends()], inner] if r.random() < .5 else [inner, [ends()]]))]
    else:
        body = [when(first, *([[ends()], inner] if r.random() < .5 else [inner, [ends()]]))]
    body += [when(op(r.choice(list(TEXT)), a, b), [ends()])] if r.random() < .5 else []
    of = op('&', to('i64', load(p, I)), num(3)), op('&', to('i64', load(q, I)), num(3))
    if r.random() < .5:
        # The two go on from turn to turn.
        first = [let('a', of[0], 'var'), let('b', of[1], 'var'), let('i', num(0), 'var')]
        first = first[2:] + first[:2]
        change = [put(r.choice('ab'), r.choice(of)) for _ in range(r.randrange(3))]
        return first + [loop(op('<', I, N), body + [add(a), add(b)] + change + [put('i', plus(I, 1))])]
    return [let('i', num(0), 'var'), loop(op('<', I, N), [let('a', of[0], 'var'), let('b', of[1], 'var')] + body + [add(a), add(b), put('i', plus(I, 1))])]


def counting(r):
    """A loop of a few turns whose number is known, or nearly, and tests of one number against constants."""
    c, end = var('c'), r.randrange(1, 12)
    first, step, o = r.choice([0, 0, 1, -2, end]), r.choice([1, 1, 2, 3, -1, 0]), r.choice(['<', '<', '<=', '!=', '>', '>='])
    limit = r.choice([num(end), num(end), var('m')])
    body = [r.choice([add(c), add(load(('p', 'u8', 1), c)), store(('p', 'u8', 1), c, to('u8', S))]) for _ in range(r.randrange(1, 3))]
    # What each of some numbers gives, for one or two names, not the same names for all.
    asked, some = r.choice([c, op('&', X, num(7)), op('&', S, num(7)), op('+%', c, X)]), r.sample(range(-1, 9), r.randrange(3, 8))
    arms = {k: r.sample('uvw', r.choice([1, 1, 1, 2])) if r.random() < .3 else ['u'] for k in some}
    arms = {k: [(name, r.choice([k * 3, r.randrange(-5, 300), 7])) for name in names] for k, names in arms.items()}

    def matched(e):
        for name, v in arms.get(asked.run(e), []):
            e[name] = v
    if r.random() < .5:
        lines = [f'match {bare(asked)} {{'] + [f'    {k} => {{ {"  ".join(f"{a} = {v}" for a, v in arm)} }}' if len(arm) == 1 else f'    {k} => {{\n            {arm[0][0]} = {arm[0][1]}\n            {arm[1][0]} = {arm[1][1]}\n        }}' for k, arm in arms.items()] + ['    _ => { }', '}']
        pick = lines, matched
    else:
        pick = ([], lambda e: None)
        for k, arm in arms.items():
            pick = when(op('==', asked, num(k)), [put(a, num(v)) for a, v in arm], [pick] if pick[0] else None)
    body += [pick, add(op('+%', var('u'), op('^', var('v'), var('w'))))]
    if limit.text == 'm' and r.random() < .5:
        body.append(put('m', plus(limit, r.choice([-1, 1]))))
    if r.random() < .3:
        body.insert(r.randrange(len(body)), when(op('==', op('&', S, num(7)), num(3)), [r.choice([(['break'], leave), put('c', plus(c, r.choice([1, 2])))])]))
    body.insert(len(body) if r.random() < .8 else 0, put('c', op('+%', c, num(step)) if step < 0 else plus(c, step)))
    if step <= 0 or o in ('!=', '>', '>='):
        body.append(put('i', plus(I, 1)))
        body.append(when(op('>', I, num(r.randrange(1, 9))), [(['break'], leave)]))
    return [let('i', num(0), 'var'), let('c', num(first), 'var'), let('m', num(end), 'var'), let('u', num(1), 'var'), let('v', num(2), 'var'), let('w', num(3), 'var'), loop(op(o, c, limit), body)] + r.choice([[], [add(c)]]) + [add(var('v'))]


def making(r):
    """A record or an array of parts that are copied from another, in their places or not quite."""
    t = r.choice(['i64', 'i32', 'u8'])
    a, b = r.choice([(3, 5), (4, 4), (9, 7), (2, 16)])
    n = a + b
    kind = f'Q{t}_{a}_{b}'
    out, rows = [], []
    for k in range(r.choice([1, 2, 2])):
        of, at = r.choice('pq'), r.choice([I, num(0), num(1)])
        one, two = (of, at, 0), (of, at, a)
        for _ in range(r.choice([0, 1, 1, 2])):
            what = r.randrange(4)
            if what == 0:
                two = (r.choice('pq'), at, a)
            elif what == 1:
                two = (of, r.choice([I, num(0), num(1)]), a)
            elif what == 2 and a == b:
                one, two = r.choice([(two, one), (one, one), (two, two)])
            elif what == 3 and rows:
                one = (rows[-1], None, 0)
        part = lambda x, f: f'{x[0]}_{kind}[{x[1].text}].{f}' if x[1] else f'{x[0]}.{f}'
        name = f'r{k}'
        writes = two[1] is not None and r.random() < .3
        c, where = r.randrange(n), r.choice('pq')

        def made(e, one=one, two=two, name=name, writes=writes, c=c, where=where):
            def get(x, count):
                if x[1] is None:
                    return e[x[0]][x[2]:x[2] + count]
                return [e['room'].get(e[x[0]] + (x[1].run(e) * n + x[2] + k) * WIDTH[t], t) for k in range(count)]
            first = get(one, a)
            if writes:
                e['room'].put(e[where] + c * WIDTH[t], t, 77)
            e[name] = first + get(two, b)
        text = part(two, 'b' if two[2] else 'a')
        out.append(([f'let {name} = {kind} {{ a: {part(one, "b" if one[2] else "a")}, b: {f"poked_{kind}(^{where}_{kind}[0], {c}, &{text})" if writes else text} }}'], made))
        rows.append(name)
        for _ in range(r.randrange(3)):
            c = r.randrange(n)
            field = lambda c: f'a[{c}]' if c < a else f'b[{c - a}]'
            if r.random() < .5:
                out.append(([f'{of}_{kind}[{at.text}].{field(c)} = 5'], lambda e, of=of, at=at, c=c: e['room'].put(e[of] + (at.run(e) * n + c) * WIDTH[t], t, 5)))
            out.append(add(E(f'{name}.{field(c)}', t, lambda e, c=c, name=name: e[name][c])))
    for name in rows:
        out.append(add(E(f'sum_{kind}(&{name})', 'i64', lambda e, name=name: cut(sum((k + 1) * v for k, v in enumerate(e[name])), 'i64'))))
    types = f'type {kind} = {{ a: [{a}]{t}, b: [{b}]{t} }}\n\n'
    types += f'fn sum_{kind}(q: *{kind}) -> i64 {{\n    var s = 0\n    loop i in 0..{a} {{ s = s +% (i + 1) *% (q.a[i] as i64) }}\n    loop i in 0..{b} {{ s = s +% (i + {a + 1}) *% (q.b[i] as i64) }}\n    return s\n}}\n\n'
    types += f'fn poked_{kind}(p: ^{kind}, c: i64, from: *[{b}]{t}) -> [{b}]{t} {{\n    (p as ^{t})[c] = 77\n    return from.*\n}}\n\n'
    return [let('i', num(0), 'var')] + ([loop(op('<', I, num(3)), out + [put('i', plus(I, 1))])] if r.random() < .6 else out + [add(I)]), kind, types


class Memory:
    def __init__(self):
        self.all = bytearray((i * 37 + i // 7 + 11) & 255 if i % 5 else 0 for i in range(SIZE))
        # (Whole numbers that are small floats too: no NaN, whose bits a sum need not keep.)

    def get(self, at, t):
        if not 0 <= at <= SIZE - WIDTH[t]:
            raise Out
        b = bytes(self.all[at:at + WIDTH[t]])
        if t[0] == 'f':
            return struct.unpack('<' + 'fd'[WIDTH[t] == 8], b)[0]
        return int.from_bytes(b, 'little', signed=t[0] == 'i')

    def put(self, at, t, v):
        if not 0 <= at <= SIZE - WIDTH[t]:
            raise Out
        self.all[at:at + WIDTH[t]] = struct.pack('<' + 'fd'[WIDTH[t] == 8], v) if t[0] == 'f' else (v & ((1 << WIDTH[t] * 8) - 1)).to_bytes(WIDTH[t], 'little')


def program(r, it):
    text = 'use std.bits\nuse std.fmt\nuse std.math\n\nvar room: [%d]u64 = [0; %d]\n\n' % (SIZE // 8, SIZE // 8)
    text += 'fn fill() {\n    let b = ^room[0] as ^u8\n    loop i in 0..%d { b[i] = if i %% 5 == 0 { 0 } else { ((i * 37 + i / 7 + 11) & 255) as u8 } }\n}\n\n' % SIZE
    text += 'fn fill_f32() {\n    let b = ^room[0] as ^f32\n    loop i in 0..%d { b[i] = ((i * 37) %% 101 - 40) as f32 / 4.0 }\n}\n\n' % (SIZE // 4)
    text += 'fn fill_f64() {\n    let b = ^room[0] as ^f64\n    loop i in 0..%d { b[i] = ((i * 37) %% 101 - 40) as f64 / 4.0 }\n}\n\n' % (SIZE // 8)
    text += 'fn look() -> i64 {\n    var h = 7\n    loop x in room[..] { h = ((h ^ (x as i64)) *% 1099511628211) +% 1 }\n    return h\n}\n\n'
    main, lines, k, kinds = '    let b = ^room[0] as ^u8\n', [], 0, set()
    while k < 12:
        what = r.choice([copying, copying, joining, parting, stepping, lanes, lanes, asking, counting, making])
        made = what(r)
        types, kind = '', None
        if what is making:
            made, kind, types = made
        some, run = all_of(made)
        n, x, far = r.choice([0, 1, 5, 17, 33, 40]), r.randrange(0, 6), r.choice([0, 1, 1, 2, 3, 4, 8, 9, 16, -1, -3, -8, -16, 30])
        # Each type `p` and `q` are read as is a name of its own: `p_u8`, `q_5i32` for five at a step.
        seen = sorted(set(re.findall(r'\b([pq])_(\d*)(\w+)', '\n'.join(some))))
        of = lambda n, t: f'^[{n}]{t}' if n else f'^{t}'
        unit = max([WIDTH.get(t) or WIDTH[t[1:].split('_')[0]] for _, _, t in seen], default=1)
        t = next(t for t in ('f32', 'f64') if t in some[0]) if what is lanes else ''
        q = P + far * unit
        e = {'room': Memory(), 'p': P, 'q': q, 'n': n, 'x': x, 's': 0, 'fuel': 300}
        if what is lanes:
            for c in range(SIZE // unit):
                e['room'].put(c * unit, t, ((c * 37) % 101 - 40) / 4)
        try:
            run(e)
        except Out:
            continue
        if kind and kind not in kinds:
            kinds.add(kind)
            text += types
        text += f'fn f{k}(p: ^u8, q: ^u8, given: i64, n: i64) -> i64 {{\n    var x = given\n    var s = 0\n'
        text += ''.join(f'    let {name}_{n}{t} = {name} as {of(n, t)}\n' for name, n, t in seen) + ''.join(f'    {l}\n' for l in some)
        text += f'    if x == s {{ s += 1 }}\n    return s\n}}\n\nvar calls{k}: fn(^u8, ^u8, i64, i64) -> i64 = f{k}\n\n'
        main += f'    fill{t and "_" + t}()\n    let s{k} = calls{k}(^b[{P}], ^b[{q}], {x}, {n})\n    fmt.println("{{}}", s{k} ^ look())\n'
        h = 7
        for c in range(0, SIZE, 8):
            h = ((h ^ int.from_bytes(e['room'].all[c:c + 8], 'little')) * 1099511628211 + 1) & M64
        s = e['s'] + (e['x'] == e['s'])
        lines.append(cut(s ^ h, 'i64'))
        k += 1
    return text + 'up fn main() {\n' + main + '}\n', lines


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=250)
    ap.add_argument('--seed', type=int, default=7550)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('nearly', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
