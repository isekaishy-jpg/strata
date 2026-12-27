"""Differential fuzzer for the fields a loop works on (M464): random programs go round over the fields of a
record while a call that is seldom made is given that record, or two, or one that is left half way; some
keep its address, give it back, or join it to another. In registers or in memory, what is printed is the same."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import alike, fuzz  # noqa: E402

def program(r, it):
    o = ['use std.fmt', 'use std.vec', 'use std.mem']
    F = [('i64', 'i64')] + [('i64',) * 2 if r.random() < 0.45 else (x,) * 2 for x in (r.choice(['u8', 'i8', 'i16', 'u32', 'f64', 'f32', 'bool', 'i64']) for _ in range(r.randint(2, 6)))]
    F = [('f%d' % i, t[0]) for i, t in enumerate(F)]

    def cast(t, x):
        return {'i64': x, 'bool': '(%s) %% 2 == 0' % x}.get(t, '((%s) & 63) as %s' % (x, t))

    def num(t, x):
        return {'i64': x, 'bool': '(if %s { 5 } else { 2 })' % x}.get(t, '(%s as i64)' % x)
    o.append('type R = {\n' + '\n'.join(('    %s: %s,' % f for f in F)) + '\n}')
    o.append('type Ring = { at: ?*R, n: i64 }\nvar LAST: ?*R = null')
    o.append('fn new(c: i64) -> R {\n    return R { ' + ', '.join(('%s: %s' % (n, cast(t, 'c + %d' % i)) for i, (n, t) in enumerate(F))) + ' }\n}')
    o.append('fn sum(p: *R) -> i64 {\n    return ' + ' + '.join((num(t, 'p.%s' % n) + ' * %d' % (i + 1) for i, (n, t) in enumerate(F))) + '\n}')

    def touch(p, x):
        n, t = r.choice(F)
        if t == 'i64':
            return '%s.%s %s= %s' % (p, n, r.choice(['+', '-', '^']), x)
        return '%s.%s = %s' % (p, n, cast(t, x + (' + ' + num(t, '%s.%s' % (p, n)) if r.random() < 0.6 else '')))

    def read(p):
        n, t = r.choice(F)
        return num(t, '%s.%s' % (p, n))
    o.append('fn R.rare(p: *R, x: i64) {\n    loop i in 0..(x & 3) { %s }\n    %s\n    %s\n}' % (touch('p', 'i + x'), touch('p', 'x'), touch('p', 'x * 3')))
    o.append('fn R.tell(p: *R, x: i64) -> i64 {\n    var s = 0\n    loop i in 0..(x & 7) { s += %s * i }\n    return s + sum(p)\n}' % read('p'))
    o.append('fn R.both(p: *R, q: *R, x: i64) -> i64 {\n    loop i in 0..(x & 1) + 1 { %s\n        %s }\n    return %s\n}' % (touch('p', 'x + i'), touch('q', 'x'), read('q')))
    o.append('fn R.passed(p: *R, x: i64) {\n    if x %% 3 == 0 { p.rare(x)\n        return }\n    loop i in 0..(x & 1) + 1 { %s }\n}' % touch('p', 'x'))
    o.append('fn R.keep(p: *R, x: i64) {\n    loop i in 0..(x & 1) + 1 { %s }\n    LAST = p\n}' % touch('p', 'x'))
    o.append('fn R.itself(p: *R, x: i64) -> *R {\n    loop i in 0..(x & 1) + 1 { %s }\n    return p\n}' % touch('p', 'x'))
    o.append('fn Ring.join(g: *Ring, p: *R) { g.n += 1\n    loop i in 0..g.n { g.n -= i }\n    g.at = p }')
    o.append('fn poke(x: i64) {\n    let l = LAST\n    if l != null { loop i in 0..(x & 1) + 1 { %s } }\n}' % touch('l', 'x'))

    def rare(p, q, x, d):
        k = r.randrange(12)
        m = r.choice([5, 7, 11, 16])
        w = 'if %s %% %d == %d { ' % (x, m, r.randrange(m))
        if k < 4:
            return w + '%s.rare(%s) }' % (p, x)
        if k < 6:
            return w + 's += %s.tell(%s) }' % (p, x)
        if k == 6:
            return w + 's += %s.both(&%s, %s) }' % (p, q, x)
        if k == 7:
            return w + '%s.passed(%s) }' % (p, x)
        if k == 8 and it % 3 == 0:
            return w + '%s.keep(%s) }\n        poke(%s)' % (p, x, x)
        if k == 9 and it % 3 == 0:
            return w + 'let z%d = %s.itself(%s)\n        %s }' % (d, p, x, touch('z%d' % d, x))
        if k == 10 and it % 3 == 0:
            return w + 'g.join(&%s) }\n        let t%d = g.at\n        if t%d != null { %s }' % (p, d, d, touch('t%d' % d, x))
        if k == 11 and d > 0:
            return w + 'break }'
        return w + 'v.push(%s) }' % read(p)
    b = ['    var s = 0', '    var v = vec.Vec.new[i64](&mem.heap)', '    defer v.free()', '    var g = Ring { at: null, n: 0 }', '    var a = new(n)', '    var b = new(n + 5)']
    c = [0]

    def loop(depth, x):
        out = []
        for _ in range(r.randint(2, 6)):
            c[0] += 1
            p, q = r.choice([('a', 'b'), ('b', 'a'), ('a', 'b')])
            k = r.randrange(10)
            y = '(%s + %d)' % (x, r.randint(0, 9))
            if k < 4:
                out.append(touch(p, y))
            elif k < 6:
                out.append('s += ' + read(p))
            elif k == 6:
                out.append('v.push(%s)' % read(p))
            elif k == 7:
                out.append('if v.len > 40 { s ^= v.ptr[v.len - 1]\n        v.clear() }')
            elif k == 8 and depth < 2:
                d = c[0]
                out.append('loop j%d in 0..%d {\n        ' % (d, r.randint(1, 6)) + '\n        '.join(loop(depth + 1, '(%s + j%d)' % (x, d))) + '\n        }')
            else:
                out.append(rare(p, q, x, c[0] if depth else 0))
        if depth == 0:
            d = c[0] = c[0] + 1
            if r.random() < 0.4:
                out.insert(r.randrange(len(out) + 1), 'var c%d = new(%s)\n        loop k in 0..3 { %s\n        if k == %d { c%d.rare(k) } }\n        s += sum(&c%d)' % (d, x, touch('c%d' % d, 'k'), r.randint(0, 4), d, d))
            if r.random() < 0.3:
                out.append('if s %% %d == 3 { return s + sum(&a) }' % r.choice([97, 1001]))
        return out
    for _ in range(r.randint(1, 3)):
        b += ['    loop i in 0..n {\n        ' + '\n        '.join(loop(0, 'i')) + '\n        s = s & 0xFFFFFFFF\n    }']
    b += ['    loop y in v.slice() { s = s * 3 + y\n        s = s & 0xFFFFFFFFFF }', '    LAST = null', '    return s + sum(&a) * 7 + sum(&b)']
    source = '\n'.join(o) + '\nfn work(n: i64) -> i64 {\n' + '\n'.join(b) + '\n}\nfn main() { fmt.println("{} {} {}", work(1), work(37), work(1000)) }\n'
    return source, []


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=46401)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('fields', a.strata, a.out, a.count, a.seed, program, alike, debug_every=1) else 0)


if __name__ == '__main__':
    main()
