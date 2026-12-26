"""Differential fuzzer for a function's last call, which is made as a jump where nothing can still point into the
frame it gives up: addresses of locals go through choices, arithmetic, arrays, records, rows and the heap, and on to
a call at the end of the function, by name, through a value or to itself, which writes over the stack below it before
it reads what they lead to. Checked against Python.
"""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz

HEAD = '''use std.atomic
use std.fmt
use std.mem
use std.testing
type R = { a: i64, b: i64, c: i64, d: i64 }
type Held = { n: i64, p: *i64, q: *i64 }
type Far = { ps: [64]*i64, at: u64, n: i64 }
type Big = { p: *i64, xs: [12]i64, q: *i64, n: i64 }
type Use = fn(*i64, i64, i64) -> i64
fn same(p: *i64) -> *i64 { return p }
fn far() -> *Far { return &mem.alloc_array[Far](&mem.heap, 1)[0] }
fn over(n: i64) {
    var room: [300]i64 = [n + 1000; 300]
    testing.keep(&room)
}
fn use_p(p: *i64, n: i64, deep: i64) -> i64 {
    var room: [40]i64 = [n + 2000; 40]
    testing.keep(&room)
    if deep > 0 { return use_p(p, n, deep - 1) + room[deep] - n - 2000 }
    over(n)
    return p.* + room[1] - n - 2000
}
fn use_q(p: *i64, n: i64, deep: i64) -> i64 { return use_p(p, n, deep) * 3 }
fn use_o(p: *i64, n: i64, deep: i64) -> ?i64 { return use_p(p, n, deep) }
fn use_r(p: *i64, n: i64, deep: i64) -> R {
    let v = use_p(p, n, deep)
    return R { a: v, b: n, c: v + n, d: deep }
}
fn use_held(h: Held, n: i64) -> i64 {
    over(n)
    return use_p(h.p, n, 1) + use_p(h.q, n, 0) * 7 + h.n
}
fn use_far(k: *Far, n: i64) -> i64 {
    var room: [80]i64 = [n + 3000; 80]
    testing.keep(&room)
    over(n)
    var s: i64 = 0
    loop i in 0..k.n { s += k.ps[i].* * (i + 1) }
    return s + room[k.n] - n - 3000
}
fn use_at(k: *Far, n: i64) -> i64 { return use_p(atomic.load(&k.at, atomic.Order.SeqCst) as *i64, n, 1) }
fn down(p: *i64, q: *i64, n: i64) -> i64 {
    if n <= 0 { return use_p(p, n, 1) * 5 + use_p(q, n, 0) }
    var x = p.* % 1000 + n
    var y = q.* % 1000 + n * 2
    if n % 3 == 0 { return down(&y, p, n - 1) }
    return down(&x, &y, n - 1)
}
'''

# A record given to the function itself, which holds addresses of locals: what they lead to is only
# asked about, so that nothing worked out from it is given on.
TURN = '''fn turn{k}(b: Big, n: i64, sum: i64) -> i64 {{
    if n <= 0 {{ return sum }}
    var x = n * {c}
    var ys = [n; {size}]
    ys[n % {size}] = n + {d}
    if b.p.* % {m} == {r} {{ return turn{k}(Big {{ p: {one}, xs: b.xs, q: {two}, n: n }}, n - 1, sum * 3 % 1000003 + 1) }}
    if b.q.* % 2 == 0 && b.xs[n % 12] % 3 != 1 {{ return turn{k}(Big {{ p: {two}, xs: [n; 12], q: {one}, n: n }}, n - 1, sum * 5 % 1000003 + 2) }}
    return turn{k}({plain}, n - 1, sum * 7 % 1000003 + 3)
}}
'''


def turn(rng, k):
    """`turn<k>`, and what it gives for the two numbers its first record leads to and `n`."""
    c, d, size, m = rng.randrange(1, 40), rng.randrange(1, 40), rng.choice([2, 3, 8, 16]), rng.randrange(2, 5)
    r = rng.randrange(m)
    cells = [('&x', lambda n: n * c), (f'&ys[n % {size}]', lambda n: n + d), ('&ys[0]', lambda n: n + d if n % size == 0 else n)]
    (one, first), (two, second) = rng.choice(cells), rng.choice(cells)
    # The record as it came leads to what it led to, and one that holds nothing of the frame is as good.
    same = rng.random() < .5
    plain = 'b' if same else f'Big {{ p: b.p, xs: [n * 3; 12], q: {two}, n: n }}'

    def value(p, q, n):
        xs, s = list(range(12)), 1
        while n > 0:
            if p % m == r:
                p, q, s = first(n), second(n), s * 3 % 1000003 + 1
            elif q % 2 == 0 and xs[n % 12] % 3 != 1:
                p, q, xs, s = second(n), first(n), [n] * 12, s * 5 % 1000003 + 2
            else:
                s = s * 7 % 1000003 + 3
                if not same:
                    q, xs = second(n), [n * 3] * 12
            n -= 1
        return s
    return TURN.format(k=k, c=c, d=d, size=size, m=m, r=r, one=one, two=two, plain=plain), value


def down(p, q, n):
    """What `down` gives, its locals living on."""
    while n > 0:
        x, y = p % 1000 + n, q % 1000 + n * 2
        p, q = (y, p) if n % 3 == 0 else (x, y)
        n -= 1
    return p * 5 + q


def function(rng, k):
    """`fn f<k>(n: i64) -> ..` and what it gives for `n`."""
    lines, cells = [], []
    for i in range(rng.randrange(1, 4)):
        a, b = rng.randrange(1, 50), rng.randrange(0, 900)
        lines.append(f'var v{i} = n * {a} + {b}')
        cells.append((f'&v{i}', lambda n, a=a, b=b: n * a + b))
    size = rng.choice([2, 3, 4, 8, 16, 64])
    c, d = rng.randrange(1, 40), rng.randrange(1, 40)
    lines.append(f'var xs: [{size}]i64 = [0; {size}]')
    lines.append(f'loop i in 0..{size} {{ xs[i] = n * {c} + i * {d} }}')
    m, s = rng.randrange(1, 9), rng.randrange(0, size)
    cells.append((f'&xs[{s}]', lambda n: n * c + s * d))
    cells.append((f'&xs[(n * {m} + {s}) % {size}]', lambda n: n * c + (n * m + s) % size * d))
    count = [0]

    def named(text, ty):
        count[0] += 1
        lines.append(f'let t{count[0]}: {ty} = {text}')
        return f't{count[0]}'

    def pointer(depth):
        """An expression for a `*i64`, and what it leads to."""
        if depth <= 0 or rng.random() < .2:
            return rng.choice(cells)
        how = rng.randrange(13)
        e, v = pointer(depth - 1)
        if how == 0:
            f, w = pointer(depth - 1)
            z = rng.randrange(1, 6)
            return f'(if n % {z + 1} < {z} {{ {e} }} else {{ {f} }})', lambda n: v(n) if n % (z + 1) < z else w(n)
        if how == 1:
            f, w = pointer(depth - 1)
            g, u = pointer(depth - 1)
            return f'(match n % 5 {{ 0 | 3 => {e}, 1 => {f}, _ => {g} }})', lambda n: v(n) if n % 5 in (0, 3) else w(n) if n % 5 == 1 else u(n)
        if how == 2:
            key = rng.randrange(1, 1 << 40)
            return f'(((({e}) as u64) ^ {key} ^ {key}) as *i64)', v
        if how == 3:
            return f'(((({e}) as u64) * 3 / 3) as *i64)', v
        if how == 4:
            return f'((~(~(({e}) as u64))) as *i64)', v
        if how == 5:
            t = named(f'({e}) as u64', 'u64')
            r = rng.randrange(1, 9)
            return f'(({t} << {r} >> {r}) as *i64)', v
        if how == 6:
            f, w = pointer(depth - 1)
            t = named(f'[{e}, {f}]', '[2]*i64')
            return f'{t}[n % 2]', lambda n: v(n) if n % 2 == 0 else w(n)
        if how == 7:
            f, w = pointer(depth - 1)
            t = named(f'Held {{ n: n, p: {e}, q: {f} }}', 'Held')
            return rng.choice([(f'{t}.p', v), (f'{t}.q', w)])
        if how == 8:
            return f'same({e})', v
        if how == 9:
            t = named(e, '?*i64')
            return f'(match {t} {{ null => &v0, p => p }})', v
        if how == 10:
            t = named(f'({e}) as u64', 'u64')
            return f'((if {t} > {t} / 2 {{ {t} }} else {{ {t} / 2 }}) as *i64)', v
        if how == 11:
            count[0] += 1
            t = f't{count[0]}'
            f, w = pointer(depth - 1)
            z = rng.randrange(1, 5)
            lines.append(f'var {t} = {e}')
            lines.append(f'if n % {z + 1} == {z} {{ {t} = {f} }}')
            return t, lambda n: w(n) if n % (z + 1) == z else v(n)
        t = named(f'[({e}) as u64; 8]', '[8]u64')
        o = named(f'{t} + 8', '[8]u64')
        return f'(({o}[n % 8] - 8) as *i64)', v

    end = rng.randrange(11)
    before = ''
    e, v = pointer(rng.randrange(1, 4))
    deep = rng.randrange(0, 4)
    ret, show = 'i64', '{}'
    if end == 0:
        last, value = f'use_p({e}, n, {deep})', v
    elif end == 1:
        f = rng.choice(['use_p', 'use_q'])
        lines.append(f'var by: Use = if n % 4 == 1 {{ use_q }} else {{ {f} }}')
        last, value = f'by({e}, n, {deep})', lambda n: v(n) * (3 if n % 4 == 1 or f == 'use_q' else 1)
    elif end == 2:
        ret, last, value = '?i64', f'use_o({e}, n, {deep})', v
    elif end == 3:
        ret, last, value = 'R', f'use_r({e}, n, {deep})', lambda n: v(n) * 7 + n * 11 + (v(n) + n) * 13 + deep
    elif end == 4:
        f, w = pointer(2)
        last, value = f'use_held(Held {{ n: n * 2, p: {e}, q: {f} }}, n)', lambda n: v(n) + w(n) * 7 + n * 2
    elif end == 5:
        f, w = pointer(1)
        last, value = f'down({e}, {f}, n)', lambda n: down(v(n), w(n), n)
    elif end >= 9:
        before, of = turn(rng, k)
        f, w = pointer(1)
        last = f'turn{k}(Big {{ p: {e}, xs: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11], q: {f}, n: n }}, n, 1)'
        value = lambda n: of(v(n), w(n), n)
    elif end == 6:
        lines += ['let k = far()', f'atomic.store(&k.at, ({e}) as u64, atomic.Order.SeqCst)']
        last, value = 'use_at(k, n)', v
    else:
        # Many addresses to memory of another's, one at a time or as rows.
        many = rng.choice([3, 8, 16, 33, 64])
        lines += ['let k = far()', f'k.n = {many}', 'let to = (&k.ps[0]) as ^u64']
        step = rng.randrange(0, size)
        way = rng.randrange(5)
        if way == 0:
            lines += [f'var at: [64]u64 = [({e}) as u64; 64]', 'loop i in 0..64 { to[i] = at[i] }']
            each = lambda n, i: v(n)
        elif way == 1:
            lines += ['var at: [64]u64 = [(&xs[0]) as u64; 64]', f'loop i in 0..64 {{ at[i] += (i * {step} % {size}) as u64 * 8 }}', 'loop i in 0..64 { to[i] = at[i] }']
            each = lambda n, i: n * c + i * step % size * d
        elif way == 2:
            lines += [f'loop i in 0..64 {{ k.ps[i] = &xs[(i + {step}) % {size}] }}']
            each = lambda n, i: n * c + (i + step) % size * d
        elif way == 3:
            lines += [f'var at: [64]*i64 = [{e}; 64]', f'loop i in 0..64 {{ if i % 3 == 1 {{ at[i] = &xs[i % {size}] }} }}', 'k.ps = at']
            each = lambda n, i: n * c + i % size * d if i % 3 == 1 else v(n)
        else:
            lines += [f'let base = ({e}) as u64', 'loop i in 0..64 { to[i] = base }']
            each = lambda n, i: v(n)
        last, value = 'use_far(k, n)', lambda n: sum(each(n, i) * (i + 1) for i in range(many))
    body = ''.join(f'    {line}\n' for line in lines)
    src = f'{before}fn f{k}(n: i64) -> {ret} {{\n{body}    return {last}\n}}\n'
    call = f'f{k}(n)'
    if ret == '?i64':
        call = f'(match {call} {{ null => 0 - 1, v => v }})'
    if ret == 'R':
        src += f'fn g{k}(n: i64) -> i64 {{\n    let r = f{k}(n)\n    return r.a * 7 + r.b * 11 + r.c * 13 + r.d\n}}\n'
        call = f'g{k}(n)'
    return src, call, value


def program(rng, it):
    parts = [function(rng, k) for k in range(8)]
    src = HEAD + ''.join(p[0] for p in parts) + 'up fn main() {\n    loop n in 1..12 {\n'
    src += ''.join(f'        fmt.println("{{}}", {call})\n' for _, call, _ in parts) + '    }\n}\n'
    return src, [value(n) for n in range(1, 12) for _, _, value in parts]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=7001)
    ap.add_argument('--out', default='target/checkpoint/fuzz_last', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('last', a.strata, a.out, a.count, a.seed, program, compare_lines) else 0)


if __name__ == '__main__':
    main()
