"""Differential fuzzer for functions and interfaces that can only be one (M465): random programs keep them in
fields, tables and records inside others, hand them on, and now and then put another in their place, by the
field, by its address, with the record whole, by a name a pattern gives it, as another record that looks the
same, or as the default `std.reflect` sets (BUG 794). Where all that is ever put there is one function the compiler
calls it by name; a release build must print what the `--debug` build does, which never looks."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import alike, fuzz  # noqa: E402

def program(r, it):
    o = ['use std.fmt', 'use std.reflect', 'type F = fn(i64) -> i64', 'type I = interface {\n    fn at(self, x: i64) -> i64\n    fn set(self, x: i64)\n}']
    nf = r.randint(2, 4)
    ni = r.randint(1, 3)
    for i in range(nf):
        o.append('fn f%d(x: i64) -> i64 { return (x * %d + %d) & 0xFFFF }' % (i, r.randint(2, 9), r.randint(0, 99)))
    for i in range(ni):
        o.append('type T%d = { v: i64 }\nfn T%d.at(t: *T%d, x: i64) -> i64 { return (t.v %s x) & 0xFFFF }\nfn T%d.set(t: *T%d, x: i64) { t.v = x + %d }\nvar g%d = T%d { v: %d }' % (i, i, i, r.choice('+-*'), i, i, i, i, i, r.randint(1, 50)))
    few = r.random() < 0.6

    def fv():
        return 'f0' if few and r.random() < 0.85 else 'f%d' % r.randrange(nf)

    def iv():
        return '&g0' if few and r.random() < 0.85 else '&g%d' % r.randrange(ni)

    def v(t):
        return fv() if t == 'F' else iv() if t == 'I' else str(r.randint(1, 40))
    R = []
    for q in range(r.randint(2, 4)):
        f = [('a%d' % i, r.choice(['F', 'I', 'i64', 'F', 'I'])) for i in range(r.randint(1, 4))]
        if not any((t in 'FI' for _, t in f)):
            f.append(('z', r.choice('FI')))
        inner = r.randrange(q) if q and r.random() < 0.5 else None
        R.append((f, inner))
        n = 'R%d' % q
        o.append('type %s = { %s }' % (n, ', '.join(['%s: %s' % x for x in f] + (['inn: R%d' % inner] if inner is not None else []))))
        o.append('fn use%d(p: *%s, x: i64) -> i64 {\n    var s = x\n%s    return s & 0xFFFF\n}' % (q, n, ''.join(('    s = s ^ %s\n' % ('p.%s(s)' % a if t == 'F' else 'p.%s.at(s)' % a if t == 'I' else 'p.%s' % a) for a, t in f)) + ('    s += use%d(&p.inn, s)\n' % inner if inner is not None else '')))
        ps = [(a, t) for a, t in f if t != 'i64']
        made = ', '.join(['%s: %s' % (a, 'i_' + a if t != 'i64' else v(t)) for a, t in f] + (['inn: inn'] if inner is not None else []))
        o.append('fn mk%d(%s) -> %s { return %s { %s } }' % (q, ', '.join(['i_%s: %s' % x for x in ps] + (['inn: R%d' % inner] if inner is not None else [])), n, n, made))
        a, t = r.choice(ps)
        o.append('fn put%d(p: *%s, w: %s) { p.%s = w }' % (q, n, t, a))
        o.append('fn through%d(p: *%s, w: %s) { p.* = w }' % (q, t, t))
        names = [x for x, _ in f] + (['inn'] if inner is not None else [])
        o.append('fn named%d(p: *%s, w: %s) { match p { %s { %s } => { got.* = w } } }' % (q, n, t, n, ', '.join('%s: &got' % x if x == a else x for x in names)))
        o.append('type M%d = { %s }' % (q, ', '.join(['m%s: %s' % x for x in f] + (['minn: R%d' % inner] if inner is not None else []))))
        o.append('fn as_other%d(p: *u8, w: %s) { let m = p as *M%d  m.m%s = w }' % (q, t, q, a))
        o.append('fn of_other%d(p: *u8, x: i64) -> i64 { let m = p as *M%d  return m.m%s(x) }' % (q, q, a if t == 'F' else a + '.at'))
        R[-1] = (f, inner, a, t)
    o.append('type D = { d: F = %s, e: i64 = %d, g: F = %s }' % (fv(), r.randint(1, 40), fv()))
    o.append('fn start(d: *D) { reflect.of(d).start() }')
    o.append('fn twice(f: F, x: i64) -> i64 { return f(f(x)) }\nfn ask(i: I, x: i64) -> i64 { i.set(x & 63)  return i.at(x) }\nfn pick(f: F, x: i64) -> i64 { var h = f  if x %% 3 == 0 { h = %s }  return h(x) }\nfn rec(f: F, i: I, n: i64) -> i64 { if n <= 0 { return f(n) }  return i.at(rec(%s, i, n - 1)) }' % (fv(), r.choice(['f', fv()])))
    tab = r.random() < 0.6
    if tab:
        o.append('type Row = { k: i64, make: ?fn(I, F, i64) -> i64 = null, plain: fn(F, i64) -> i64 }')
        nt = r.randint(1, 3)
        for i in range(nt):
            q = r.randrange(len(R))
            f = R[q][0]
            how = r.randrange(3)
            body = {0: 'return ask(i, x) ^ twice(f, x)', 1: 'return rec(f, i, x & 3)', 2: 'return i.at(f(x))'}[how]
            o.append('fn via%d(i: I, f: F, x: i64) -> i64 { %s }' % (i, body))
            o.append('fn pl%d(f: F, x: i64) -> i64 { return %s }' % (i, r.choice(['twice(f, x)', 'pick(f, x)', 'f(x) + 1'])))
        o.append('let TAB = [%s]' % ', '.join(('Row { k: %d, %splain: pl%d }' % (i, 'make: via%d, ' % r.randrange(nt) if r.random() < 0.8 else '', r.randrange(nt)) for i in range(r.randint(1, 4)))))

    def mk(q):
        f, inner = R[q][:2]
        return 'mk%d(%s)' % (q, ', '.join([v(t) for _, t in f if t != 'i64'] + ([mk(inner)] if inner is not None else [])))
    glob = r.random() < 0.3
    if glob:
        o.append('var kept: ?*R0 = null\nfn keep(p: *R0) { kept = p }')
    b = ['    var s: i64 = 1'] + ['    var r%d = %s' % (q, mk(q)) for q in range(len(R))]
    b.append('    var d = D { d: %s, e: 3, g: %s }' % (fv(), fv()))
    if glob:
        b.append('    keep(&r0)')
    b.append('    loop k in 0..n {')
    for _ in range(r.randint(3, 9)):
        q = r.randrange(len(R))
        f, inner, a, t = R[q]
        w = r.randrange(18)
        every = r.randint(2, 5)
        if w <= 2:
            b.append('        s ^= use%d(&r%d, s + k)' % (q, q))
        elif w == 3:
            b.append('        if k %% %d == 1 { put%d(&r%d, %s) }' % (every, q, q, v(t)))
        elif w == 4 and r.random() < 0.5:
            b.append('        if k %% %d == 1 { through%d(&r%d.%s, %s) }' % (every, q, q, a, v(t)))
        elif w == 5:
            b.append('        s ^= twice(%s, k)' % r.choice([fv()] + ['r%d.%s' % (q, x) for x, y in f if y == 'F']))
        elif w == 6:
            b.append('        s ^= ask(%s, k)' % r.choice([iv()] + ['r%d.%s' % (q, x) for x, y in f if y == 'I']))
        elif w == 7:
            b.append('        s ^= pick(%s, k)' % fv())
        elif w == 8:
            b.append('        s ^= rec(%s, %s, k & 3)' % (fv(), iv()))
        elif w == 9:
            b.append('        if k %% %d == 0 { r%d = %s }' % (every, q, mk(q)))
        elif w == 10 and inner is not None:
            b.append('        r%d.inn = r%d' % (q, inner))
        elif w == 11 and glob:
            b.append('        let p = kept\n        if p != null { put0(p, %s) }' % v(R[0][3])) if 'let p = kept' not in '\n'.join(b) else None
        elif w == 12 and r.random() < 0.6:
            b.append('        if k %% %d == 1 { named%d(&r%d, %s) }' % (every, q, q, v(t)))
        elif w == 13 and r.random() < 0.6:
            b.append('        if k %% %d == 1 { as_other%d((&r%d) as *u8, %s) }' % (every, q, q, v(t)))
        elif w == 14:
            b.append('        s ^= of_other%d((&r%d) as *u8, k)' % (q, q))
        elif w == 15:
            b.append('        s ^= d.d(k) + d.g(d.e)' + ('\n        if k %% %d == 1 { start(&d) }' % every if r.random() < 0.6 else ''))
        elif w == 16:
            b.append('        var t%d: (%s, i64) = (%s, k)\n        let (&u%d, _) = t%d\n        if k %% %d == 1 { u%d.* = %s }\n        s ^= t%d.0%s(k)' % (len(b), t, v(t), len(b), len(b), every, len(b), v(t), len(b), '' if t == 'F' else '.at'))
        else:
            b.append('        var c%d = r%d\n        s ^= use%d(&c%d, k)' % (len(b), q, q, len(b)))
    if tab:
        b.append('        loop t in TAB[..] {\n            let m = t.make\n            if m != null { s ^= m(%s, %s, k) }\n            s ^= t.plain(%s, k & 255)\n        }' % ('&g%d' % r.randrange(ni), 'f%d' % r.randrange(nf), 'f%d' % r.randrange(nf)))
    b += ['        s = s & 0xFFFFFF', '    }', '    return s']
    source = '\n'.join(o) + '\nfn work(n: i64) -> i64 {\n' + '\n'.join(b) + '\n}\nfn main() { fmt.println("{} {}", work(1), work(1000)) }\n'
    return source, []


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=46501)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('always', a.strata, a.out, a.count, a.seed, program, alike, debug_every=1) else 0)


if __name__ == '__main__':
    main()
