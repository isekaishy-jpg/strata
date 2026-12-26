"""Differential fuzzer for loops whose count runs up to the ends of its type: ranges, and counts of every whole
number type that go up or down by hand, a few turns long, that start or stop at the least and the largest, at 0,
or where 32 bits end. What a turn works out from the count goes round where the type does. Places in a list are
the count less where it began, or the count itself where the list is led to by a pointer that lies as far before
it, so that the bytes to a place are 2^63 or near it; and an item may be made of the one before. Run by Python as
the oracle."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

TYPES = {'i64': (64, True), 'u64': (64, False), 'i32': (32, True), 'u32': (32, False), 'i16': (16, True), 'u16': (16, False), 'i8': (8, True), 'u8': (8, False)}
LEN = 40


def fit(v, ty):
    bits, signed = TYPES[ty]
    v &= (1 << bits) - 1
    return v - (1 << bits) if signed and v >> (bits - 1) else v


def ends(ty):
    bits, signed = TYPES[ty]
    return (-(1 << (bits - 1)), (1 << (bits - 1)) - 1) if signed else (0, (1 << bits) - 1)


def lit(v, ty):
    """`v` as it is written, the least of a signed type too, and what is over an `i64`."""
    if v < -(1 << 63) + 1:
        return '(-9223372036854775807 - 1)'
    if v >= 1 << 63:
        return f'(9223372036854775807 as u64 + {v - (1 << 63) + 1})'
    return f'({v})' if v < 0 else str(v)


def near(r, ty):
    least, most = ends(ty)
    at = r.choice([least, least, most, most, 0, (least + most) // 2, 1 << 31, -(1 << 31), 1 << 32, 1 << 60, 1 << 60, -(1 << 60)])
    return min(most, max(least, at + r.randrange(-6, 7)))


def expr(r, ty, depth=0):
    """An expression of the count `i`, and what works it out: from the count, the list and the total."""
    k = r.randrange(9 if depth < 2 else 3)
    if k < 2:
        return 'i', lambda i, x, s: i
    if k == 2:
        c = near(r, ty) if r.random() < .5 else r.randrange(0, 9)
        # (Numbers alone are of no type, and worked out as an `i64`.)
        return lit(c, ty) if ty == 'i64' or c >= 1 << 63 else f'({lit(c, ty)} as {ty})', lambda i, x, s: c
    if k == 3:
        return 's', lambda i, x, s: s
    if k == 4:
        by = r.randrange(0, TYPES[ty][0])
        a, f = expr(r, ty, depth + 1)
        return (f'({a} >> {by})', lambda i, x, s: f(i, x, s) >> by) if r.random() < .5 else (f'({a} << {by})', lambda i, x, s: fit(f(i, x, s) << by, ty))
    if k == 5:
        c = r.randrange(2, 9)
        a, f = expr(r, ty, depth + 1)
        if r.random() < .5:
            return f'({a} / {c})', lambda i, x, s: abs(f(i, x, s)) // c * (-1 if f(i, x, s) < 0 else 1)
        return f'({a} % {c})', lambda i, x, s: abs(f(i, x, s)) % c * (-1 if f(i, x, s) < 0 else 1)
    op, f = r.choice([('+%', lambda a, b: a + b), ('-%', lambda a, b: a - b), ('*%', lambda a, b: a * b), ('&', lambda a, b: a & b), ('|', lambda a, b: a | b), ('^', lambda a, b: a ^ b)])
    (a, fa), (b, fb) = expr(r, ty, depth + 1), expr(r, ty, depth + 1)
    return f'({a} {op} {b})', lambda i, x, s: fit(f(fa(i, x, s), fb(i, x, s)), ty)


def test(r, ty):
    a, f = r.choice([('i', lambda i, x, s: i), expr(r, ty, 1)])
    c = near(r, ty)
    op, g = r.choice([('<', lambda a, b: a < b), ('<=', lambda a, b: a <= b), ('>', lambda a, b: a > b), ('>=', lambda a, b: a >= b), ('==', lambda a, b: a == b), ('!=', lambda a, b: a != b)])
    return f'{a} {op} {lit(c, ty)}', lambda i, x, s: g(f(i, x, s), c)


def function(r, k):
    """Function `k`, how it is called, and what it gives."""
    kind = r.choice(['range', 'range', 'range', 'to', 'up', 'up', 'down', 'iter'])
    ty = 'i64' if kind in ('range', 'to', 'iter') else r.choice(list(TYPES))
    least, most = ends(ty)
    turns = r.choice([0, 1, 2, 3, 4, 5, 7, 8, 9, 12, 16, 17, 31, 32])
    by = r.choice([1, 1, 1, 2, 3, 4, 7]) if kind in ('up', 'down') else 1
    a = near(r, ty)
    b = a - turns * by - r.randrange(by) if kind in ('down', 'iter') else a + turns * by - r.randrange(by)
    b = min(most - (kind == 'to'), max(least, b))
    knows = r.choice([(True, True), (False, False), (False, False), (True, False), (False, True)])
    # Each step has to stay in the type, the last one too.
    if kind == 'up':
        b = min(b, most - by + 1)
        counts = list(range(a, b, by))
    elif kind == 'down':
        b = max(b, least + by - 1)
        counts = list(range(a, b, -by))
    elif kind == 'iter':
        counts = list(range(a - 1, b - 1, -1))
    else:
        counts = list(range(a, b + (kind == 'to')))
    if kind == 'range' and knows == (True, True) and b < a or kind == 'to' and knows == (True, True) and b < a:
        knows = (False, False)
    A, B = (lit(v, ty) if known else name for v, known, name in ((a, knows[0], 'a'), (b, knows[1], 'b')))
    base = min(counts) if counts else a
    place = f'(i -% {lit(base, ty) if r.random() < .4 else "base"}) as i64'
    if by > 1 and r.random() < .5:
        place = f'(i -% base) as i64 / {by}'
        where = lambda i: (i - base) // by
    else:
        where = lambda i: i - base
    # (Farther off, the bytes to a place are more than a whole number holds.)
    far = ty == 'i64' and abs(base) <= (1 << 60) + 64 and r.random() < .6
    off = 0
    if far:
        where = lambda i: i - base
        if abs(base) < 1 << 33 and r.random() < .8:
            off = r.choice([1 << 60, -(1 << 60), 1 << 59, 1 << 60]) + r.choice([-1, -1, -1, 0, -2, r.randrange(-12, 13)])
    places = lambda by: (f'far[i{f" + {lit(off + by, ty)}" if off + by else ""}]' if far else f'xs[{place}{f" + {by}" if by else ""}]')
    lines, does = [], []

    def add(line, do):
        lines.append(line)
        does.append(do)

    # (What the count is less where it began has to be in the type as well.)
    room = max((where(i) for i in counts), default=0) < LEN - 1 and max(counts, default=base) - base < 1 << (TYPES[ty][0] - 1)
    for at in range(r.choice([1, 1, 2, 3])):
        what = 'chain' if far and at == 0 and r.random() < .6 else r.choice(['total', 'total', 'read', 'write', 'chain', 'chain', 'count', 'leave', 'skip', 'if'])
        if what in ('read', 'write', 'chain') and not room:
            what = 'total'
        e, f = expr(r, ty)
        t, g = test(r, ty)
        if what == 'total':
            op, h = r.choice([('+%', lambda s, v: s + v), ('^', lambda s, v: s ^ v), ('-%', lambda s, v: s - v)])
            add(f's = s {op} {e}', lambda st, i, f=f, h=h: st.update(s=fit(h(st['s'], f(i, st['x'], st['s'])), ty)))
        elif what == 'read':
            add(f's = s +% {places(0)}', lambda st, i: st.update(s=fit(st['s'] + st['x'][where(i)], ty)))
        elif what == 'write':
            add(f'{places(0)} = {e}', lambda st, i, f=f: st['x'].__setitem__(where(i), f(i, st['x'], st['s'])))
        elif what == 'chain':
            to, of = r.choice([(1, 0), (0, 1)])
            add(f'{places(to)} = {places(of)} +% {e}', lambda st, i, f=f, to=to, of=of: st['x'].__setitem__(where(i) + to, fit(st['x'][where(i) + of] + f(i, st['x'], st['s']), ty)))
        elif what == 'count':
            add(f'if {t} {{ n += 1 }}', lambda st, i, g=g: st.update(n=st['n'] + g(i, st['x'], st['s'])))
        elif what == 'if':
            add(f'if {t} {{ s = {e} }}', lambda st, i, f=f, g=g: g(i, st['x'], st['s']) and st.update(s=f(i, st['x'], st['s'])))
        elif what == 'leave':
            add(f'if {t} {{ break }}', lambda st, i, g=g: 'break' if g(i, st['x'], st['s']) else None)
        elif kind in ('range', 'to', 'iter'):
            add(f'if {t} {{ continue }}', lambda st, i, g=g: 'continue' if g(i, st['x'], st['s']) else None)
    if not lines:
        add('n += 1', lambda st, i: st.update(n=st['n'] + 1))
    body = ''.join(f'        {line}\n' for line in lines)
    if kind in ('range', 'to', 'iter'):
        over = {'range': f'{A}..{B}', 'to': f'{A}..={B}', 'iter': f'iter.down({A}, {B})'}[kind]
        loop, last = f'    loop i in {over} {{\n{body}    }}\n', ''
    else:
        ask = r.choice(['<', '<', '!='] if kind == 'up' else ['>', '>', '!=']) if by == 1 and (b >= a if kind == 'up' else a >= b) else '<' if kind == 'up' else '>'
        loop = f'    var i: {ty} = {A}\n    loop i {ask} {B} {{\n{body}        i {"+" if kind == "up" else "-"}= {by}\n    }}\n'
        last = ' ^ i' if r.random() < .5 else ''
    text = f'fn f{k}(xs: []{ty}, a: {ty}, b: {ty}, base: {ty}{", far: ^i64" if far else ""}) -> ({ty}, i64) {{\n    var s: {ty} = 3\n    var n = 0\n{loop}    return (s{last}, n)\n}}\n\n'
    x = [fit(7 * j + k, ty) for j in range(LEN)]
    st = {'s': 3, 'n': 0, 'x': x}
    i = a
    left = False
    for i in counts:
        for do in does:
            then = do(st, i)
            if then:
                break
        else:
            continue
        if then == 'break':
            left = True
            break
    if last:
        at = a if not counts else i if left else i + (by if kind == 'up' else -by)
        st['s'] = fit(st['s'] ^ at, ty)
    call = f'f{k}'
    main = f'    var x{k}: [{LEN}]{ty} = [0; {LEN}]\n    loop j in 0..{LEN} {{ x{k}[j] = (7 *% j +% {k}) as {ty} }}\n'
    if far:
        main += f'    let p{k} = ^x{k}[0]\n'
    main += f'    let r{k} = {call}(x{k}[..], {lit(a, ty)}, {lit(b, ty)}, {lit(base, ty)}{f", ^p{k}[{lit(-base - off, ty)}]" if far else ""})\n    fmt.print("{{}} {{}}", r{k}.0, r{k}.1)\n    loop v in x{k}[..] {{ fmt.print(" {{}}", v) }}\n    fmt.println("")\n'
    return text, main, ' '.join(map(str, [st['s'], st['n'], *st['x']]))


def program(r, it):
    out, main, lines = 'use std.fmt\nuse std.iter\n\n', '', []
    for k in range(12):
        text, call, line = function(r, k)
        out += text
        main += call
        lines.append(line)
    return out + 'up fn main() {\n' + main + '    loop _ in iter.down(0, 0) { }\n}\n', lines


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=7120)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('ends', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
