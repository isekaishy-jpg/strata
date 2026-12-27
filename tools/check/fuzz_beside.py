"""Differential fuzzer against Rust (M466, M462): the same random program written in both languages. Loops
store and add up what they make of their count, of what they read and of a value from outside, in whole
numbers of every width and in floats; and arrays local to scopes, one after another and one inside another, are
filled and read, which share places in the frame. Every line printed must be the same.

It takes `rustc`; where there is none it says so and finds nothing."""
import argparse
import os
import random
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import build_and_run  # noqa: E402


def loops(rng, n, narrow):
    B = {'u8': 8, 'u16': 16, 'u32': 32, 'i8': 8, 'i16': 16, 'i32': 32, 'i64': 64, 'u64': 64}
    TY = list(B) + ['i64', 'i64', 'i32']
    def lit(t):
        m = rng.random()
        x = rng.randrange(9) if m < 0.5 else rng.randrange(1 << min(B[t] - 1, rb()))
        if t[0] == 'i' and rng.random() < 0.3 and x:
            return (f'(0 -% ({x} as {t}))', f'(0 as {t}).wrapping_sub({x} as {t})')
        return (f'({x} as {t})', f'({x} as {t})')
    def rb():
        return rng.choice([8, 16, 31, 33, 63])
    def ex(vs, t, d):
        k = rng.random()
        if d <= 0 or k < 0.2:
            c = [v for v in vs if v[1] == t]
            if c and rng.random() < 0.8:
                v = rng.choice(c)
                return (v[0], v[2])
            o = [v for v in vs if v[1] != t and v[1] != 'bool']
            if o and rng.random() < 0.7:
                v = rng.choice(o)
                return (f'cut_{v[1]}_{t}({v[0]})', f'({v[2]} as {t})')
            return lit(t)
        if k < 0.3:
            t2 = rng.choice([x for x in B if x != t])
            a, ra = ex(vs, t2, d - 1)
            return (f'cut_{t2}_{t}({a})', f'(({ra}) as {t})')
        a, ra = ex(vs, t, d - 1)
        b, rb_ = ex(vs, t, d - 1)
        if k < 0.72:
            o = rng.choice(['+', '-', '*', '*'])
            f = {'+': 'wrapping_add', '-': 'wrapping_sub', '*': 'wrapping_mul'}[o]
            return (f'({a} {o}% {b})', f'({ra}).{f}({rb_})')
        if k < 0.82:
            o = rng.choice('&|^')
            return (f'({a} {o} {b})', f'({ra} {o} {rb_})')
        if k < 0.9:
            c, rc = cond(vs, d - 1)
            return (f'(if {c} {{ {a} }} else {{ {b} }})', f'(if {rc} {{ {ra} }} else {{ {rb_} }})')
        if k < 0.95:
            return (f'({a} >> {(s := rng.randrange(B[t]))})', f'({ra} >> {s})')
        return (f'(~{a})', f'(!{ra})')
    def cond(vs, d):
        t = rng.choice(TY)
        a, ra = ex(vs, t, d)
        b, rb_ = ex(vs, t, d)
        o = rng.choice(['<', '<=', '>', '>=', '==', '!='])
        return (f'{a} {o} {b}', f'({ra}) {o} ({rb_})')
    def fex(vs, fl, d):
        k = rng.random()
        if d <= 0 or k < 0.35:
            ints = [v for v in vs if v[1] not in ('u64',)]
            v = rng.choice(ints)
            if rng.random() < 0.75:
                return (f'({v[0]} as {fl})', f'({v[2]} as {fl})')
            x = rng.choice([0.5, 3.0, 0.1, 1000000.0])
            return (f'({x} as {fl})', f'({x} as {fl})')
        a, ra = fex(vs, fl, d - 1)
        b, rb_ = fex(vs, fl, d - 1)
        o = rng.choice('+-*')
        return (f'({a} {o} {b})', f'({ra} {o} {rb_})')
    S = ['use std.fmt', 'use std.time', 'use std.mem']
    R = ['#![allow(unused_parens,arithmetic_overflow,unused_mut,unused_variables,unused_comparisons,overflowing_literals,dead_code,unused_must_use)]']
    for a in B:
        for b in B:
            if a == b:
                continue
            S.append(f'fn cut_{a}_{b}(x: {a}) -> {b} {{ return x as i64 as {b} }}' if b == 'u64' and a[0] == 'i' and (a != 'i64') else f'fn cut_{a}_{b}(x: {a}) -> {b} {{ return x as {b} }}')
    N = 150
    S.append('fn mix(h: u64, x: u64) -> u64 { return (h ^ x) *% 0x9E37_79B9_7F4A_7C15 ^ h >> 29 }')
    R.append('fn mix(h:u64,x:u64)->u64{(h^x).wrapping_mul(0x9E3779B97F4A7C15)^(h>>29)}')
    SF = {'f32': 'F32', 'f64': 'F64'}
    S += ['type U32 = union { v: f32, w: u32 }', 'type U64 = union { v: f64, w: u64 }']
    body = []
    rbody = []
    for i in range(n):
        A, Bt = (rng.choice(TY), rng.choice(TY))
        O = rng.choice(['f32', 'f64', 'f64', 'i32'] if narrow else TY + ['f32', 'f64'])
        K = rng.choice(TY)
        s = []
        r = []
        kind = rng.choice(['len', 'len', 'range', 'known', 'known'] if not narrow else ['known'] * 4 + ['len'])
        a0, b0 = (rng.choice([0, 0, 0, 1, -3, 2]), 0)
        if kind == 'len':
            head = '0..o.len'
            rh = '0..o.len() as i64'
        elif kind == 'range':
            head = 'from..to'
            rh = 'from..to'
        else:
            lo = rng.choice([0, 0, 0, 2, 5])
            hi = lo + rng.choice([4, 8, 16, 24, 32, 48, 64, 100, 128] if not narrow else [32, 48, 64, 100, 128])
            head = f'{lo}..{hi}'
            rh = f'{lo}..{hi}i64'
        vs = [('i', 'i64', 'i'), ('k', K, 'k')]
        base = rng.choice([None, None, 'g'])
        if base:
            vs.append(('(i +% g)', 'i64', 'i.wrapping_add(g)'))
        s.append(f'    loop i in {head} {{')
        r.append(f'    for i in {rh} {{')
        for j in range(rng.randrange(0, 3)):
            w, wt = rng.choice([('a', A), ('b', Bt)])
            off = rng.choice([0, 0, 1])
            s.append(f'        let w{j} = {w}[i + {off}]')
            r.append(f'        let w{j} = {w}[(i+{off}) as usize];')
            vs.append((f'w{j}', wt, f'w{j}'))
        for j in range(rng.randrange(0, 3) if not narrow else rng.choice([0, 0, 1])):
            t = rng.choice(TY)
            e, f = ex(vs, t, 2)
            s.append(f'        let t{j} = {e}')
            r.append(f'        let t{j}: {t} = {f};')
            vs.append((f't{j}', t, f't{j}'))
        tot = rng.random() if not narrow else rng.choice([0.1, 0.1, 0.1, 0.9])
        if O[0] == 'f':
            e, f = fex(vs, O, 2)
        else:
            e, f = ex(vs, O, 2)
        if tot < 0.8:
            s.append(f'        o[i] = {e}')
            r.append(f'        o[i as usize] = {f};')
        T = rng.choice(TY)
        if tot > 0.5:
            e, f = ex(vs, T, 2)
            op = rng.choice(['+', '+', '-', '^', '|'])
            if op in '+-':
                st = [f'c = c {op}% {e}']
                rt = [f"c = c.wrapping_{('add' if op == '+' else 'sub')}({f});"]
            else:
                st = [f'c = c {op} ({e})']
                rt = [f'c = c {op} ({f});']
            if rng.random() < 0.4:
                c, rc = cond(vs, 1)
                st = [f'if {c} {{ {st[0]} }}']
                rt = [f'if {rc} {{ {rt[0]} }}']
            s += ['        ' + st[0]]
            r += ['        ' + rt[0]]
        s.append('    }')
        r.append('    }')
        S.append(f'fn f{i}(o: []{O}, a: []{A}, b: []{Bt}, k: {K}, g: i64, from: i64, to: i64) -> {T} {{\n    var c: {T} = 5')
        S += s + ['    return c', '}']
        R.append(f'#[inline(never)] fn f{i}(o: &mut [{O}], a: &[{A}], b: &[{Bt}], k: {K}, g: i64, from: i64, to: i64) -> {T} {{\n    let mut c: {T} = 5;')
        R += r + ['    c', '}']
        S.append(f'fn t{i}(z: i64) {{\n    var h: u64 = 1\n    var a: [{N}]{A} = [0; {N}]\n    var b: [{N}]{Bt} = [0; {N}]')
        S.append(f'    loop j in 0..{N} {{ h = mix(h, j as u64)  a[j] = cut_u64_{A}(h >> (j & 63) as u64) }}' if A != 'u64' else f'    loop j in 0..{N} {{ h = mix(h, j as u64)  a[j] = h >> (j & 63) as u64 }}')
        S.append(f'    loop j in 0..{N} {{ h = mix(h, j as u64)  b[j] = cut_u64_{Bt}(h) }}' if Bt != 'u64' else f'    loop j in 0..{N} {{ h = mix(h, j as u64)  b[j] = h }}')
        R.append(f'fn t{i}() {{\n    let mut h: u64 = 1; let mut a = [0 as {A};{N}]; let mut b = [0 as {Bt};{N}];\n    for j in 0..{N}usize {{ h = mix(h, j as u64); a[j] = (h >> (j & 63)) as {A}; }}\n    for j in 0..{N}usize {{ h = mix(h, j as u64); b[j] = h as {Bt}; }}')
        lens = [0, 1, 3, 4, 7, 8, 15, 31, 32, 33, 37, 65, 140] if kind != 'known' else [128 + 5] * 3
        for L in rng.sample(lens, min(4, len(lens))) if kind != 'known' else lens[:3]:
            kk = rng.choice([0, 1, 7, (1 << B[K] - 1) - 1, rng.randrange(1 << B[K] - 1)])
            g = rng.choice([0, 5, -9, 4294967290, -5000000000, 2147483640, 1 << 62])
            fr = rng.choice([0, 1, 2, 9])
            to = rng.choice([fr, L, max(L - 3, 0), 0])
            if kind == 'range':
                pass
            gs = f'(0 - {-g})' if g < 0 else str(g)
            fin = '(x as *U32).w as u64'
            S.append(f'    {{\n        var o: [{N}]{O} = [1; {N}]\n        let c = f{i}(o[0..{L} + z], a[..], b[..], ({kk} as {K}) +% (z as {K}), {gs} + z, {fr} + z, {min(to, L)} + z)' if O[0] != 'f' else f'    {{\n        var o: [{N}]{O} = [1.0; {N}]\n        let c = f{i}(o[0..{L} + z], a[..], b[..], ({kk} as {K}) +% (z as {K}), {gs} + z, {fr} + z, {min(to, L)} + z)')
            val = {'f32': '(^o[j] as ^u32)[0] as u64', 'f64': '(^o[j] as ^u64)[0]', 'u64': 'o[j]', 'i64': 'o[j] as u64'}.get(O, f'o[j] as i64 as u64')
            S.append(f'        var q: u64 = c as i64 as u64\n        loop j in 0..{N} {{ q = mix(q, {val}) }}\n        fmt.println("{i} {L} {{}}", q)\n    }}')
            rv = {'f32': 'o[j].to_bits() as u64', 'f64': 'o[j].to_bits()'}.get(O, 'o[j] as i64 as u64')
            R.append(f'    {{ let mut o = [1 as {O};{N}]; let c = f{i}(&mut o[0..{L}], &a, &b, {kk} as {K}, {g}, {fr}, {min(to, L)});\n      let mut q = c as i64 as u64; for j in 0..{N}usize {{ q = mix(q, {rv}); }} println!("{i} {L} {{}}", q); }}')
        S.append('}')
        R.append('}')
        body.append(f'    t{i}(z)')
        rbody.append(f'    t{i}();')
    S += ['fn main() {', '    let z: i64 = if time.now_ns() == 0 { 1 } else { 0 }'] + body + ['}']
    R += ['fn main(){'] + rbody + ['}']
    return '\n'.join(S) + '\n', '\n'.join(R) + '\n'


def arrays(rng, n, narrow):
    T = ['u8', 'i32', 'i64', 'u32', 'f32']
    S = ['use std.fmt', 'use std.time']
    R = ['#![allow(warnings)]']
    mb = []
    rb = []
    for f in range(n):
        s = []
        r = []
        c = [0]

        def scope(vis, d, ind):
            p = '    ' * ind
            c[0] += 1
            a = f'a{c[0]}'
            t = rng.choice(T)
            N = rng.choice([8, 16, 24, 32, 40, 64, 100])
            k, b = (rng.randrange(1, 9), rng.randrange(50))
            z = '0.0' if t == 'f32' else '0'
            s.append(f'{p}var {a}: [{N}]{t} = [{z}; {N}]')
            r.append(f'{p}let mut {a} = [0 as {t}; {N}];')

            def fill():
                src = [v for v in vis if v[2] == t and v[1] >= N]
                q = rng.random()
                if src and q < 0.6:
                    v = rng.choice(src)[0]
                    if t == 'f32':
                        e, g = (f'{v}[i] + 1.0', f'{v}[i] + 1.0')
                    else:
                        e, g = (f'{v}[i] ^ {k}', f'{v}[i] ^ {k}')
                elif t == 'f32':
                    e, g = (f'(i as f32) * {k}.0', f'(i as f32) * {k}.0')
                else:
                    e, g = (f'(i * {k} + {b} + (t & 63)) as {t}', f'(i * {k} + {b} + (t & 63)) as {t}')
                if t == 'u8' and '^' not in e:
                    e = f'((i * {k} + {b} + (t & 63)) & 255) as u8'
                s.append(f'{p}loop i in 0..{N} {{ {a}[i] = {e} }}')
                r.append(f'{p}for i in 0..{N}i64 {{ {a}[i as usize] = {g}; }}'.replace('[i]', '[i as usize]'))

            def read(a, N, t):
                m = rng.choice([1, 3, 5, 7])
                if rng.random() < 0.5:
                    s.append(f'{p}loop i in 0..{N} {{ t = t *% 31 +% {a}[(i * {m}) % {N}] as i64 }}')
                    r.append(f'{p}for i in 0..{N}i64 {{ t = t.wrapping_mul(31).wrapping_add({a}[((i * {m}) % {N}) as usize] as i64); }}')
                else:
                    s.append(f'{p}loop i in 0..{N} {{ t += {a}[i] as i64 }}')
                    r.append(f'{p}for i in 0..{N}i64 {{ t = t.wrapping_add({a}[i as usize] as i64); }}')
            fill()
            mine = vis + [(a, N, t)]
            for _ in range(rng.randrange(0, 4)):
                q = rng.random()
                if d > 0 and q < 0.45:
                    s.append(p + '{')
                    r.append(p + '{')
                    scope(mine, d - 1, ind + 1)
                    s.append(p + '}')
                    r.append(p + '}')
                elif d > 0 and q < 0.6:
                    w = rng.randrange(2, 5)
                    s.append(f'{p}loop _ in 0..{w} {{')
                    r.append(f'{p}for _ in 0..{w} {{')
                    scope(mine, d - 1, ind + 1)
                    s.append(p + '}')
                    r.append(p + '}')
                elif d > 0 and q < 0.7:
                    s.append(f'{p}if t & 1 == 0 {{'.replace('t & 1 == 0', '(t & 1) == 0'))
                    r.append(f'{p}if t & 1 == 0 {{')
                    scope(mine, d - 1, ind + 1)
                    s.append(p + '}')
                    r.append(p + '}')
                elif q < 0.85:
                    read(*rng.choice(mine))
                else:
                    fill()
            read(*rng.choice(mine))
            read(a, N, t)
        for _ in range(3):
            s.append('    {')
            r.append('    {')
            scope([], 2, 2)
            s.append('    }')
            r.append('    }')
        S += [f'fn f{f}(k: i64) -> i64 {{', '    var t = k'] + s + ['    return t', '}']
        R += [f'#[inline(never)] fn f{f}(k: i64) -> i64 {{', '    let mut t = k;'] + r + ['    t', '}']
        for k in (0, 7, 123456):
            mb.append(f'    fmt.println("{f} {{}}", f{f}({k} + z))')
            rb.append(f'    println!("{f} {{}}", f{f}({k}));')
    S += ['fn main() {', '    let z: i64 = if time.now_ns() == 0 { 1 } else { 0 }'] + mb + ['}']
    R += ['fn main() {'] + rb + ['}']
    return '\n'.join(S) + '\n', '\n'.join(R) + '\n'


def rust(source):
    """What the Rust twin prints, or a message when it does not build."""
    with tempfile.TemporaryDirectory(prefix='strata_check_') as work:
        path = os.path.join(work, 'p.rs')
        with open(path, 'w', encoding='utf-8') as f:
            f.write(source)
        b = subprocess.run(['rustc', '-O', '-A', 'warnings', path, '-o', os.path.join(work, 'p.exe')], capture_output=True, encoding='utf-8', errors='replace', cwd=work)
        if b.returncode != 0:
            return None, b.stderr[:400]
        return subprocess.run([os.path.join(work, 'p.exe')], capture_output=True, encoding='utf-8').stdout.replace('\r\n', '\n'), None


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=24)
    ap.add_argument('--seed', type=int, default=46601)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    if not shutil.which('rustc'):
        print('done 0, failures 0 (no rustc here)')
        return
    failures = 0
    for it in range(a.count):
        rng = random.Random(a.seed + it)
        kind, n = [(loops, 40), (loops, 40), (arrays, 30)][it % 3]
        source, twin = kind(rng, n, it % 3 == 1)
        want, bad = rust(twin)
        if not bad:
            error, got, rc, stderr = build_and_run(a.strata, source, False)
            bad = error or (None if want and got == want else f'rc={rc}: {sum(x != y for x, y in zip(got.splitlines(), want.splitlines()))} of {len(want.splitlines())} lines differ {stderr[:200]}')
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            for text, ending in ((source, 'str'), (twin, 'rs')):
                with open(os.path.join(a.out, f'beside{it}.{ending}'), 'w', encoding='utf-8', newline='\n') as f:
                    f.write(text)
            print(f'beside{it}: {bad} (source: {os.path.join(a.out, f"beside{it}.str")})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
