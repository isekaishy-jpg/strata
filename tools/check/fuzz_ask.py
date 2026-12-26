"""Differential fuzzer for what is asked of an answer: functions that compare two numbers several times and
give a constant for each way, asked `< 0` and the like as a value and as a jump, called by name and handed
to a function that is made for them; and lookups that find nothing, one in what another found, asked whether
they are null. Checked against Python."""
import argparse
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import fuzz  # noqa: E402

OPS = {
    '<': lambda a, b: a < b, '<=': lambda a, b: a <= b, '>': lambda a, b: a > b,
    '>=': lambda a, b: a >= b, '==': lambda a, b: a == b, '!=': lambda a, b: a != b,
}
WHOLE = {'i64': (64, True), 'u64': (64, False), 'i32': (32, True), 'u8': (8, False)}
M64 = (1 << 64) - 1


def i64(v):
    v &= M64
    return v - (1 << 64) if v >> 63 else v


def values(rng, t):
    if t in ('f64', 'f32'):
        texts = [('0.0', 0.0), ('-0.0', -0.0), ('1.5', 1.5), ('-2.25', -2.25), ('math.INF', math.inf),
                 ('-math.INF', -math.inf), ('math.NAN', math.nan)]
        return [(f'({s}) as {t}', v) for s, v in rng.sample(texts, 6)] + [(f'math.NAN as {t}', math.nan)]
    bits, signed = WHOLE[t]
    lo, hi = (-(1 << (bits - 1)), (1 << (bits - 1)) - 1) if signed else (0, (1 << bits) - 1)
    some = {0, 1, 2, lo, lo + 1, hi, hi - 1, 1 << (bits - 1) if not signed else -1, rng.randint(lo, hi)}
    # The least `i64` is not written as one number.
    text = lambda v: '-0x7FFFFFFFFFFFFFFF - 1' if v == -(1 << 63) else str(v) if signed else f'0x{v:X}'
    return [(text(v), v) for v in rng.sample(sorted(some), min(7, len(some)))]


def test(rng, t):
    """A comparison of `a` and `b`: its text, and whether it holds."""
    op = rng.choice(list(OPS))
    turned = rng.random() < 0.3
    x, y = ('b', 'a') if turned else ('a', 'b')
    if t in ('i64', 'u64') and rng.random() < 0.2:
        # The same bits compared as the other kind.
        other = 'u64' if t == 'i64' else 'i64'
        as_other = (lambda v: v & M64) if other == 'u64' else i64
        return f'({x} as {other}) {op} ({y} as {other})', lambda a, b: OPS[op](as_other(b if turned else a), as_other(a if turned else b))
    if t in WHOLE and rng.random() < 0.15:
        c = rng.randint(0, 2)
        return f'a {op} {c}', lambda a, b: OPS[op](a, c)
    text, holds = f'{x} {op} {y}', lambda a, b: OPS[op](b, a) if turned else OPS[op](a, b)
    if rng.random() < 0.15:
        return f'!({text})', lambda a, b: not holds(a, b)
    return text, holds


def tree(rng, t, depth, leaves):
    """An expression giving an i64, and what it gives."""
    if depth == 0 or rng.random() < 0.15:
        if rng.random() < 0.12:
            text, holds = test(rng, t)
            return f'(({text}) as i64)', lambda a, b: int(holds(a, b))
        v = rng.choice(leaves)
        return f'({v})', lambda a, b: v
    text, holds = test(rng, t)
    if rng.random() < 0.2:
        more, also = test(rng, t)
        both = rng.random() < 0.5
        first = holds
        text = f'({text}) {"&&" if both else "||"} ({more})'
        holds = (lambda a, b: first(a, b) and also(a, b)) if both else (lambda a, b: first(a, b) or also(a, b))
    (yt, y), (nt, n) = tree(rng, t, depth - 1, leaves), tree(rng, t, depth - 1, leaves)
    return f'if {text} {{ {yt} }} else {{ {nt} }}', lambda a, b: y(a, b) if holds(a, b) else n(a, b)


def gen_type(rng, k):
    t = rng.choice(['i64', 'i64', 'u64', 'i32', 'u8', 'f64', 'f64', 'f32'])
    vals = values(rng, t)
    n = len(vals)
    leaves = rng.choice([[-1, 0, 1], [-1, 0, 1], [0, 1], [-9, 2, 7], [-1, 1]])
    out, mains, expect = [], [], []
    cmps = []
    for c in range(rng.randint(1, 3)):
        text, gives = tree(rng, t, rng.randint(1, 3), leaves)
        out.append(f'fn c{k}_{c}(a: {t}, b: {t}) -> i64 {{\n    return {text}\n}}')
        cmps.append((f'c{k}_{c}', gives))
    out.append(f'var V{k}: [{n}]{t} = [{", ".join(s for s, _ in vals)}]')

    def ask(name):
        op, c = rng.choice(list(OPS)), rng.choice([-1, 0, 0, 0, 0, 1])
        swap, left = rng.random() < 0.2, rng.random() < 0.15
        call = f'{name}({"b, a" if swap else "a, b"})'
        text = f'{c} {op} {call}' if left else f'{call} {op} {c}'

        def holds(f, a, b):
            r = f(b, a) if swap else f(a, b)
            return OPS[op](c, r) if left else OPS[op](r, c)
        return text, holds

    def body(names, most=4):
        """Statements on `a`, `b` and `t`, and what they make of `t`, given the functions of those names."""
        lines, steps = [], []
        for _ in range(rng.randint(1, most) if most == 4 else rng.randint(2, most)):
            at = rng.randrange(len(names))
            text, holds = ask(names[at])
            form = rng.randrange(5)
            x = rng.randint(1, 9)
            if form == 0:
                lines.append(f't = t *% 3 +% (({text}) as i64)')
                steps.append(lambda t, a, b, fs, at=at, holds=holds: i64(t * 3 + holds(fs[at], a, b)))
            elif form == 1:
                lines.append(f'if {text} {{ t = t *% 5 +% {x} }}')
                steps.append(lambda t, a, b, fs, at=at, holds=holds, x=x: i64(t * 5 + x) if holds(fs[at], a, b) else t)
            elif form == 2:
                lines.append(f't = t +% (if {text} {{ {x} }} else {{ {x + 1} }})')
                steps.append(lambda t, a, b, fs, at=at, holds=holds, x=x: i64(t + (x if holds(fs[at], a, b) else x + 1)))
            elif form == 3:
                lines.append(f't = t +% ({x} & (0 - (({text}) as i64)))')
                steps.append(lambda t, a, b, fs, at=at, holds=holds, x=x: i64(t + (x if holds(fs[at], a, b) else 0)))
            else:
                more_at = rng.randrange(len(names))
                more, also = ask(names[more_at])
                lines.append(f'if {text} && {more} {{ t = t ^ {x} }} else {{ t = t +% 1 }}')
                steps.append(lambda t, a, b, fs, at=at, holds=holds, x=x, m=more_at, also=also:
                             t ^ x if holds(fs[at], a, b) and also(fs[m], a, b) else i64(t + 1))
        return lines, steps

    # Asked by name.
    names = [name for name, _ in cmps]
    lines, steps = body(names)
    out.append(f'fn direct{k}(a: {t}, b: {t}) -> i64 {{\n    var t: i64 = 0\n    ' + '\n    '.join(lines) + '\n    return t\n}')
    mains.append(f'    loop i in 0..{n} {{ loop j in 0..{n} {{ io.println_i64(direct{k}(V{k}[i], V{k}[j])) }} }}')
    fs = [g for _, g in cmps]
    for _, a in vals:
        for _, b in vals:
            r = 0
            for s in steps:
                r = s(r, a, b, fs)
            expect.append(r)

    # One answer asked two or three times in a short function, so that one test settles the next.
    for m in range(6):
        text, gives = tree(rng, t, rng.choice([1, 2, 2]), rng.choice([[-1, 0, 1], [0, 1], [-1, 1]]))
        out.append(f'fn way{k}_{m}(a: {t}, b: {t}) -> i64 {{\n    return {text}\n}}')
        lines, steps = body([f'way{k}_{m}'], 3)
        out.append(f'fn again{k}_{m}(a: {t}, b: {t}) -> i64 {{\n    var t: i64 = 0\n    ' + '\n    '.join(lines) + '\n    return t\n}')
        mains.append(f'    loop i in 0..{n} {{ loop j in 0..{n} {{ io.println_i64(again{k}_{m}(V{k}[i], V{k}[j])) }} }}')
        for _, a in vals:
            for _, b in vals:
                r = 0
                for s in steps:
                    r = s(r, a, b, [gives])
                expect.append(r)

    # Handed to a function that asks in a loop, named and from a variable.
    takes = rng.randint(1, 2)
    lines, steps = body(['f', 'g'][:takes])
    params = ''.join(f', {p}: fn({t}, {t}) -> i64' for p in 'fg'[:takes])
    leave = rng.random() < 0.3
    stop = '\n        if t > 100 { break }' if leave else ''
    out.append(f'fn each{k}(items: []{t}, b: {t}{params}) -> i64 {{\n    var t: i64 = 0\n    loop a in items {{\n        '
               + '\n        '.join(lines) + stop + '\n    }\n    return t\n}')
    out.append(f'fn through{k}(b: {t}{params}) -> i64 {{\n    return each{k}(V{k}[..], b, {", ".join("fg"[:takes])})\n}}')
    for name, _ in cmps:
        out.append(f'var P{name}: fn({t}, {t}) -> i64 = {name}')
    for _ in range(3):
        picked = [rng.choice(cmps) for _ in range(takes)]
        how = rng.choice(['named', 'named', 'held', 'some'])
        given = [name if how == 'named' or (how == 'some' and i == 0) else f'P{name}' for i, (name, _) in enumerate(picked)]
        call = f'each{k}(V{k}[..], V{k}[j], ' if rng.random() < 0.5 else f'through{k}(V{k}[j], '
        mains.append(f'    loop j in 0..{n} {{ io.println_i64({call}{", ".join(given)})) }}')
        fs = [g for _, g in picked]
        for _, b in vals:
            r = 0
            for _, a in vals:
                for s in steps:
                    r = s(r, a, b, fs)
                if leave and r > 100:
                    break
            expect.append(r)
    return out, mains, expect


def gen_lookups(rng, k):
    """A tree of nodes, functions that look in it and give an address or a record or nothing, and functions
    that look several times, each time in what was found before."""
    keys = 4
    size = rng.choice([1, 2, 2, 3, 4])
    fields = 'abcd'[:size]
    kinds = [rng.choice(['i64', 'i64', 'i32', 'u8']) for _ in fields]
    # Each node's key, whether it has a record, the record, its number, and where its children are.
    nodes, todo = [(0, 1, [rng.randint(0, 9) for _ in fields], 5)], [(0, 3)]
    kids = {}
    while todo:
        at, deep = todo.pop(0)
        picked = rng.sample(range(keys), rng.randint(1, 3)) if deep else []
        kids[at] = (len(nodes), len(picked))
        for key in picked:
            todo.append((len(nodes), deep - 1))
            nodes.append((key, int(rng.random() < 0.7), [rng.randint(0, 9) for _ in fields], rng.randint(-3, 3)))
    rec = lambda v: f'R{k} {{ ' + ', '.join(f'{f}: {x}' for f, x in zip(fields, v)) + ' }'
    text = ',\n    '.join(f'N{k} {{ key: {n[0]}, has: {n[1]}, r: {rec(n[2])}, num: {n[3]}, from: {kids[i][0]}, n: {kids[i][1]} }}' for i, n in enumerate(nodes))
    out = [f'type R{k} = {{ ' + ', '.join(f'{f}: {t}' for f, t in zip(fields, kinds)) + ' }',
           f'type N{k} = {{ key: i64, has: i64, r: R{k}, num: i64, from: i64, n: i64 }}',
           f'var ALL{k}: [{len(nodes)}]N{k} = [\n    {text},\n]',
           f'type E{k} =\n    | Less\n    | More(i64)',
           f'fn find{k}(v: ?*N{k}, key: i64) -> ?*N{k} {{\n    if v == null {{ return null }}\n    loop i in v.from..v.from + v.n {{\n'
           f'        if ALL{k}[i].key == key {{ return &ALL{k}[i] }}\n    }}\n    return null\n}}',
           f'fn rec{k}(v: ?*N{k}) -> ?R{k} {{\n    if v == null {{ return null }}\n    if v.has == 1 {{ return v.r }}\n    return null\n}}',
           f'fn num{k}(v: ?*N{k}, key: i64, missing: i64) -> i64 {{\n    let c = find{k}(v, key)\n    if c == null {{ return missing }}\n    return c.num\n}}']
    find = lambda at, key: None if at is None else next((i for i in range(kids[at][0], sum(kids[at])) if nodes[i][0] == key), None)
    num = lambda at, key, missing: missing if find(at, key) is None else nodes[find(at, key)][3]
    has = lambda at: None if at is None or not nodes[at][1] else nodes[at][2]
    mains, expect = [], []
    for c in range(2):
        lines, steps = [f'let v0 = find{k}(root, key)'], []
        seen, asked = 1, set()

        def place(seen):
            """Where to look: what was found before, or what is found in it."""
            v = rng.randrange(seen)
            if rng.random() < 0.3:
                key = rng.randrange(keys)
                return f'find{k}(v{v}, {key})', lambda s: find(s['v'][v], key)
            return f'v{v}', lambda s: s['v'][v]

        for n in range(rng.randint(2, 5)):
            (where, at), key, form = place(seen), rng.randrange(keys), rng.randrange(6)
            x, f = rng.randint(0, 9), rng.randrange(size)
            if form == 0:
                lines.append(f'let v{seen} = find{k}({where}, {key})')
                steps.append(lambda s, at=at, key=key: s['v'].append(find(at(s), key)))
                seen += 1
            elif form == 1:
                lines.append(f't = t *% 3 +% num{k}({where}, {key}, {x})')
                steps.append(lambda s, at=at, key=key, x=x: s.update(t=i64(s['t'] * 3 + num(at(s), key, x))))
            elif form == 2 and where not in asked:
                # Asked twice, the second is an error: it is known by then.
                asked.add(where)
                lines.append(f'if {where} == null {{ return t +% {x} }}')
                steps.append(lambda s, at=at, x=x: s.update(done=i64(s['t'] + x)) if at(s) is None else None)
            else:
                # A record or another in its place, and perhaps a third by what is in it.
                other = [rng.randint(0, 9) for _ in fields]
                lines.append(f'let p{n} = rec{k}(find{k}({where}, {key}))')
                lines.append(f'var r{n} = if p{n} == null {{ {rec(other)} }} else {{ p{n} }}')
                then = None
                if rng.random() < 0.6:
                    (where2, at2), key2 = place(seen), rng.randrange(keys)
                    lines.append(f'if r{n}.{fields[f]} == {x} {{\n        let q = rec{k}(find{k}({where2}, {key2}))\n        if q != null {{ r{n} = q }}\n        t = t +% 1\n    }}')
                    then = (at2, key2)
                lines.append(f't = t *% 7 +% ' + ' +% '.join(f'(r{n}.{g} as i64) *% {i + 1}' for i, g in enumerate(fields)))

                def step(s, at=at, key=key, other=other, then=then, f=f, x=x):
                    p = has(find(at(s), key))
                    r = other if p is None else p
                    if then and r[f] == x:
                        q = has(find(then[0](s), then[1]))
                        r = r if q is None else q
                        s['t'] = i64(s['t'] + 1)
                    s['t'] = i64(s['t'] * 7 + sum(v * (i + 1) for i, v in enumerate(r)))
                steps.append(step)
        # A function of its own, written in after the rest.
        limit = rng.randint(-3, 3)
        lines.append(f'let kept = fn(v: ?*N{k}, key: i64) -> i64 ! E{k} {{\n        let n = num{k}(v, key, 1)\n'
                     f'        if n < {limit} {{ return err(E{k}.Less) }}\n        return ok(n)\n    }}')
        k1, k2, x = rng.randrange(keys), rng.randrange(keys), rng.randint(10, 20)
        lines.append(f'let one = kept(v{seen - 1}, {k1}) catch {{ return t }}')
        lines.append(f'return t +% one +% (kept(v0, {k2}) catch {{ {x} }})')
        out.append(f'fn look{k}_{c}(root: *N{k}, key: i64) -> i64 {{\n    var t: i64 = 0\n    ' + '\n    '.join(lines) + '\n}')
        mains.append(f'    loop i in 0..{keys} {{ io.println_i64(look{k}_{c}(&ALL{k}[0], i)) }}')
        for key in range(keys):
            s = {'v': [find(0, key)], 't': 0, 'done': None}
            for step in steps:
                step(s)
                if s['done'] is not None:
                    break
            if s['done'] is None:
                one, two = num(s['v'][seen - 1], k1, 1), num(s['v'][0], k2, 1)
                s['done'] = s['t'] if one < limit else i64(s['t'] + one + (x if two < limit else two))
            expect.append(s['done'])
    return out, mains, expect


def gen(rng):
    decls, mains, expect = [], [], []
    for k in range(rng.randint(1, 3)):
        d, m, e = gen_lookups(rng, k)
        decls += d
        mains += m
        expect += e
    for k in range(rng.randint(2, 6)):
        d, m, e = gen_type(rng, k)
        decls += d
        mains += m
        expect += e
    src = 'use std.io\nuse std.math\n\n' + '\n\n'.join(decls) + '\n\nfn main() {\n' + '\n'.join(mains) + '\n}\n'
    return src, expect


def compare(stdout, rc, stderr, expected):
    got = [int(line) for line in stdout.split()]
    if rc == 0 and got == expected:
        return None
    at = next((i for i, (a, b) in enumerate(zip(got, expected)) if a != b), min(len(got), len(expected)))
    return f'rc={rc} at line {at}: got {got[at:at + 1]} want {expected[at:at + 1]}'


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=7001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('p', a.strata, a.out, a.count, a.seed, lambda rng, it: gen(rng), compare, debug_every=10) else 0)


if __name__ == '__main__':
    main()
