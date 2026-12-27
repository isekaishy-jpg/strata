"""Differential fuzzer for records and choices given back by value (M462, M463): random programs make
records of numbers and of other records, hand them on as `?T`, `T ! E` and choices, write to a field here
and to one by its address there, or make small choices, some null, and keep them in arrays. A release build,
where each lives in registers, must print what the `--debug` build does."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import alike, fuzz  # noqa: E402

TY = ['i64', 'i32', 'u8', 'i16', 'f32', 'f64', 'bool', 'u32']


def val(r, t, k):
    return {'bool': '(%s) %% 2 == 0' % k, 'f32': '(%s) as f32' % k, 'f64': '(%s) as f64' % k}.get(t, '((%s) & 63) as %s' % (k, t))


def num(t, e):
    return '(if %s { 1 } else { 0 })' % e if t == 'bool' else '(%s as i64)' % e


def records(r, it):
    o = ['use std.fmt', 'fn bump(p: *i64, n: i64) { loop i in 0..(n & 7) { p.* += i } }', 'type E =\n    | Bad\n    | Worse']
    R = []
    for q in range(r.randint(2, 4)):
        f = [('f%d' % i, r.choice(TY)) for i in range(r.randint(1, 7))]
        inner = r.choice(R) if R and r.random() < 0.5 else None
        if inner is not None:
            f.insert(r.randint(0, len(f)), ('inn', inner[0]))
        R.append(('R%d' % q, f))
        n = 'R%d' % q
        o.append('type %s = { %s }' % (n, ', '.join(('%s: %s' % x for x in f))))
        o.append('fn mk%d(k: i64) -> %s { return %s { %s } }' % (q, n, n, ', '.join(('%s: %s' % (a, 'mk%s(k + %d)' % (t[1:], i) if t[0] == 'R' else val(r, t, 'k * %d + %d' % (r.randint(1, 9), i))) for i, (a, t) in enumerate(f)))))
        o.append('fn sum%d(x: %s) -> i64 { return %s }' % (q, n, ' + '.join(('%d * %s' % (i + 1, 'sum%s(x.%s)' % (t[1:], a) if t[0] == 'R' else num(t, 'x.' + a)) for i, (a, t) in enumerate(f)))))
        o.append('fn may%d(p: *%s, k: i64) -> ?%s { if k %% %d == 0 { return null }  return p.* }' % (q, n, n, r.randint(2, 5)))
        o.append('fn try%d(p: *%s, k: i64) -> %s ! E { if k %% %d == 1 { return err(E.Bad) }  if k %% 7 == 3 { return err(E.Worse) }  return ok(p.*) }' % (q, n, n, r.randint(2, 5)))
        o.append('fn poke%d(p: *%s, k: i64) { loop i in 0..(k & 3) { p.%s = %s } }' % (q, n, f[0][0], 'mk%s(k + i)' % f[0][1][1:] if f[0][1][0] == 'R' else val(r, f[0][1], 'k + i')))
        o.append('type C%d =\n    | None\n    | One(%s)\n    | Two(i32, %s)' % (q, n, n))
        o.append('fn ch%d(p: *%s, k: i64) -> C%d { if k %% 3 == 0 { return C%d.None }  if k %% 3 == 1 { return C%d.One(p.*) }  return C%d.Two(k as i32, p.*) }' % (q, n, q, q, q, q))
    b = ['    var s: i64 = 0'] + (['    var z = 7', '    loop k in 0..n { z += k & s  s += z }', '    bump(&z, n)', '    s += z'] if r.random() < 0.5 else []) + ['    loop k in 0..n {']
    for q, (n, f) in enumerate(R):
        b.append('        var a%d = mk%d(k + %d)' % (q, q, q))

    def one(q, e):
        a, t = r.choice(R[q][1])
        return 'sum%s(%s.%s)' % (t[1:], e, a) if t[0] == 'R' else num(t, e + '.' + a)
    for i in range(r.randint(3, 8)):
        q = r.randrange(len(R))
        v = 'v%d' % i
        w = r.randint(0, 9)
        m = r.randint(2, 99)
        use = one(q, v) if r.random() < 0.7 else 'sum%d(%s)' % (q, v)
        if w == 0:
            b.append('        let %s = may%d(&a%d, k + %d)\n        if %s != null { s += %d * %s }' % (v, q, q, i, v, m, use))
        elif w == 1:
            b.append('        let %s = may%d(&a%d, k + %d)\n        if %s != null { a%d = %s } else { s += %d }' % (v, q, q, i, v, q, v, m))
        elif w == 2:
            b.append('        let %s = try%d(&a%d, k + %d) catch |x| { s += if x == E.Bad { 3 } else { 5 }\n            mk%d(k) }\n        s += %d * %s' % (v, q, q, i, q, m, use))
        elif w == 3:
            b.append('        match ch%d(&a%d, k + %d) {\n            C%d.None => { s += %d }\n            C%d.One(%s) => { s += %s }\n            C%d.Two(z, %s) => { s += z as i64 * %d + %s }\n        }' % (q, q, i, q, m, q, v, use, q, v, m, use))
        elif w == 4:
            b.append('        let _ = may%d(&a%d, k)' % (q, q))
        elif w == 5:
            a, t = r.choice(R[q][1])
            b.append('        var %s = a%d\n        %s.%s = %s\n        s += sum%d(%s) - %s\n        a%d = %s' % (v, q, v, a, 'mk%s(s & 63)' % t[1:] if t[0] == 'R' else val(r, t, 's & 63'), q, v, one(q, 'a%d' % q), q, v))
        elif w == 7:
            b.append('        poke%d(&a%d, k + %d)\n        s += %s' % (q, q, i, one(q, 'a%d' % q)))
        elif w == 8:
            b.append('        if k %% %d == 0 { poke%d(&a%d, s) }\n        s += %s' % (r.randint(2, 4), q, q, one(q, 'a%d' % q)))
        elif w == 9:
            a, ty = r.choice(R[q][1])
            b.append('        var %s = a%d\n        loop j in 0..5 { %s.%s = %s  s += %s }\n        poke%d(&%s, k)\n        s += sum%d(%s)\n        loop j in 0..3 { s += %s }' % (v, q, v, a, 'mk%s(s & 31)' % ty[1:] if ty[0] == 'R' else val(r, ty, '(s & 31) + j'), one(q, v), q, v, q, v, one(q, v)))
        else:
            b.append('        var %s: ?%s = null\n        if k %% 2 == 0 { %s = a%d }\n        if %s != null { s += %s }' % (v, n if False else R[q][0], v, q, v, use))
    b += ['        s += ' + ' + '.join(('sum%d(a%d)' % (q, q) for q in range(len(R)))) + '\n        s = s & 0xFFFFFFFFFF', '    }', '    return s']
    return '\n'.join(o) + '\nfn work(n: i64) -> i64 {\n' + '\n'.join(b) + '\n}\nfn main() { fmt.println("{} {}", work(1), work(1000)) }\n'


def choices(r, it):
    o = ['use std.fmt']
    T = []
    for q in range(r.randint(2, 3)):
        vs = [(chr(65 + q) + 'v%d' % i, r.choice(['', '', '', 'u8', 'i8', 'i16', 'u32', 'bool']) if r.random() < 0.5 else '') for i in range(r.randint(2, 5))]
        o.append('type K%d =\n' % q + '\n'.join(('    | ' + n + ('(%s)' % t if t else '') for n, t in vs)) + '\n')

        def lit(n, t, x):
            return 'K%d.%s' % (q, n) + ('' if not t else '(%s %% 2 == 0)' % x if t == 'bool' else '((%s & 63) as %s)' % (x, t))
        o.append('fn make%d(c: i64) -> K%d {\n' % (q, q) + ''.join(('    if c %% %d == %d { return %s }\n' % (len(vs) + r.randint(0, 2), i, lit(n, t, 'c')) for i, (n, t) in enumerate(vs[1:], 1))) + '    return %s\n}' % lit(*vs[0], '(c + 3)'))
        o.append('fn some%d(c: i64) -> ?K%d {\n    if c %% %d == 0 { return null }\n    return make%d(c / 2)\n}' % (q, q, r.randint(2, 6), q))
        o.append('fn weigh%d(k: K%d) -> i64 {\n    return match k {\n' % (q, q) + ''.join(('        %s => %s,\n' % (n + ('(x)' if t else ''), ('if x { %d } else { -7 }' % r.randint(1, 99) if t == 'bool' else 'x as i64 * %d' % r.randint(2, 9)) if t else r.randint(-50, 50)) for n, t in vs)) + '    }\n}')
        T.append(vs)
    o.append('fn small(c: i64) -> ?u8 {\n    if c %% %d == 1 { return null }\n    return (c & 255) as u8\n}' % r.randint(2, 5))
    o.append('fn signed(c: i64) -> ?i16 {\n    if c %% %d == 1 { return null }\n    return (c & 1023) as i16 - 500\n}' % r.randint(2, 5))
    b = ['    var s = 0', '    var last: ?K0 = null'] + ['    var keep%d: [4]K%d = [make%d(0); 4]' % (q, q, q) for q in range(len(T))] + ['    loop i in 0..n {']
    for v in range(r.randint(4, 9)):
        q = r.randrange(len(T))
        e = '(i * %d + %d)' % (r.randint(1, 31), r.randint(0, 99))
        w = r.randrange(9)
        if w == 0:
            b.append('        let v%d = some%d(%s)\n        if v%d != null { s += weigh%d(v%d) } else { s -= %d }' % (v, q, e, v, q, v, r.randint(1, 9)))
        elif w == 1:
            b.append('        s = s * 3 + weigh%d(make%d(%s))' % (q, q, e))
        elif w == 2:
            b.append('        keep%d[i & 3] = make%d(%s)\n        s += weigh%d(keep%d[(i + %d) & 3])' % (q, q, e, q, q, r.randint(0, 3)))
        elif w == 3:
            b.append('        if last != null { s ^= weigh0(last) }\n        last = some0(%s)' % e)
        elif w == 4:
            b.append('        let v%d = small(%s)\n        if v%d != null { s += v%d as i64 }' % (v, e, v, v))
        elif w == 5:
            b.append('        let v%d = signed(%s)\n        if v%d != null { s += v%d as i64 } else { s += 1 }' % (v, e, v, v))
        elif w == 6:
            b.append('        var v%d = make%d(%s)\n        if s & 1 == 0 { v%d = make%d(i) }\n        s += weigh%d(v%d)'.replace('s & 1 == 0', '(s & 1) == 0') % (v, q, e, v, q, q, v))
        elif w == 7:
            b.append('        loop j in 0..3 {\n            let v%d = some%d(%s + j)\n            if v%d == null { continue }\n            s += weigh%d(v%d)\n            if s %% 5 == 0 { break }\n        }' % (v, q, e, v, q, v))
        else:
            b.append('        if make%d(%s) == make%d(i) { s += 11 }' % (q, e, q))
    b += ['        s = s & 0xFFFFFFFFFF', '    }', '    return s']
    return '\n'.join(o) + '\nfn work(n: i64) -> i64 {\n' + '\n'.join(b) + '\n}\nfn main() { fmt.println("{} {} {}", work(1), work(37), work(1000)) }\n'


def program(r, it):
    return (records if it % 3 else choices)(r, it), []


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=240)
    ap.add_argument('--seed', type=int, default=46201)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('back', a.strata, a.out, a.count, a.seed, program, alike, debug_every=1) else 0)


if __name__ == '__main__':
    main()
