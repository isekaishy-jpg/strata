"""Differential fuzzer for the loop shapes `src/turns.rs` makes rows of: reads, writes and totals under an `if`,
the least and the greatest, narrow stores, every second (fourth, eighth) item, items from the last to the first, small-number
arithmetic. Every array ends (or begins) at a page that may not be touched; one that only some turns reach is there only
as far as they reach. The `--debug` build, which works a turn at a time, says what is right. The first program is not a random one: `edges`."""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import alike, fuzz  # noqa: E402

INT = {'i8': (8, 1), 'u8': (8, 0), 'i16': (16, 1), 'u16': (16, 0), 'i32': (32, 1), 'u32': (32, 0), 'i64': (64, 1), 'u64': (64, 0)}
FL = {'f32': 32, 'f64': 64}
def size(t): return (INT[t][0] if t in INT else FL[t]) // 8
def ends(t):
    b, s = INT[t]
    return (-(1 << b - 1), (1 << b - 1) - 1) if s else (0, (1 << b) - 1)
def lit(v, t):
    if t in FL: return f'({v!r} as {t})'
    if v == -(1 << 63): return '((-0x7FFFFFFFFFFFFFFF - 1) as i64)'
    if v >= 1 << 63: v -= 1 << 64
    if v == -(1 << 63): return f'((-0x7FFFFFFFFFFFFFFF - 1) as {t})'
    return f'({v} as {t})'

PRE = '''use std.fmt
use std.math
use std.win32
extern "kernel32.dll" fn VirtualProtect(at: ^u8, size: u64, how: u32, was: *u32) -> i32
let PAGE: i64 = 4096
var X: u64 = 88172645463325252
fn next() -> u64 { X ^= X << 13  X ^= X >> 7  X ^= X << 17  return X >> 11 }
// Three pages, of which the middle one alone is there.
fn page() -> i64 {
    let p = win32.VirtualAlloc(null, 3 * PAGE as u64, win32.MEM_COMMIT | win32.MEM_RESERVE, win32.PAGE_READWRITE)
    if p == null { panic("no pages") }
    let q = p as i64
    var was: u32 = 0
    let _ = VirtualProtect(q as ^u8, PAGE as u64, 1, &was)
    let _ = VirtualProtect((q + 2 * PAGE) as ^u8, PAGE as u64, 1, &was)
    return q + PAGE
}
fn hash(p: i64) -> u64 {
    var h: u64 = 0
    loop i in 0..PAGE / 8 { h = (h ^ ((p + i * 8) as *u64).*) *% 0x9E3779B97F4A7C15  h ^= h >> 29 }
    return h
}
fn mix(h: u64, v: u64) -> u64 { let x = (h ^ v) *% 0x9E3779B97F4A7C15  return x ^ (x >> 31) }
'''
def fill(t):
    s = size(t)
    n = 4096 // s
    if t in INT:
        lo, hi = ends(t)
        sp = [0, 1, lo, hi, hi - 1, lo + 1, hi // 2, 3] + ([-1, -2, 127, -128] if INT[t][1] else [128, 127])
        pick = ' '.join(f'if k == {i} {{ v = {lit(x, t)} }}' for i, x in enumerate(sp))
        return f'''fn fill_{t}(p: i64, how: i64) {{
    loop i in 0..{n} {{
        var v = next() as {t}
        if how == 1 {{ let k = next() % 16  {pick} }}
        if how == 2 {{ v = (next() % 5) as {t} }}
        if how == 4 {{ v = if next() % 7 == 0 {{ {lit(hi, t)} }} else {{ {lit(lo, t)} }} }}
        ((p + i * {s}) as *{t}).* = v
    }}
}}
'''
    u = 'u32' if t == 'f32' else 'u64'
    sp = [0, 0x80000000, 0x7FC00000, 0xFFC12345, 0x7F800000, 0xFF800000, 0x7FE00001, 0x4F000000, 0xCF000000, 0x46FFFE00, 0xC7000000, 0x3F000000] if t == 'f32' else \
         [0, 1 << 63, 0x7FF8 << 48, 0xFFF8000000012345, 0x7FF0 << 48, 0xFFF0 << 48, 0x7FFC000000000001, 0x41DFFFFFFFC00000, 0x41E0 << 48, 0xC1E0 << 48, 0xC1E0000000200000, 0x3FE0 << 48, 0x43E0 << 48, 0x47EFFFFFF0000000, 0x36A0 << 48]
    W = 'u64'
    pick = ' '.join(f'if k == {i} {{ v = {lit(x, W)} as {u} }}' for i, x in enumerate(sp))
    return f'''fn fill_{t}(p: i64, how: i64) {{
    loop i in 0..{n} {{
        let f = ((next() % 20001) as i64 - 10000) as {t} / 8.0
        var v: {u} = (&f as *{u}).*
        if how == 1 || how == 3 && next() % 40 == 0 {{ let k = next() % {len(sp) + 4}  {pick} }}
        if how == 2 {{ v = ((next() % 2) << {FL[t] - 1}) as {u} }}
        ((p + i * {s}) as *{u}).* = v
    }}
}}
'''

def u_wide(s, t):
    w = [u for u in s.ty if u in INT and size(u) > size(t)]
    return w[0] if w else None

class Fn:
    def __init__(s, r, k, only=None):
        s.r, s.k = r, k
        s.shape = only or r.choice(['narrow', 'narrow', 'if', 'if', 'total', 'total', 'stride', 'stride', 'small', 'mix', 'mix', 'conv', 'down'])
        s.few = {'narrow': [['i32', 'i16'], ['i32', 'u8'], ['i16', 'u8'], ['u16', 'i8'], ['i64', 'i32'], ['i64', 'i16'], ['u32', 'u16'], ['i32', 'i16', 'u8']],
                 'if': [['i32'], ['f32'], ['i64'], ['f64'], ['i32', 'f32'], ['u8', 'i32'], ['i16'], ['u8'], ['u32', 'i64'], ['f64', 'i32']],
                 'total': [['i8'], ['u8'], ['i16'], ['u16'], ['i32'], ['u32'], ['i64'], ['u64'], ['f32'], ['f64'], ['i16', 'i32'], ['f32', 'i32']],
                 'stride': [['u8'], ['i16'], ['i32'], ['f32'], ['f64'], ['u8', 'i16'], ['u8', 'i32'], ['i16', 'f32'], ['i64'], ['u16', 'u32'], ['u8', 'f32']],
                 'small': [['i16', 'i32'], ['u8', 'i32'], ['u16', 'i32'], ['i8', 'i16'], ['u8', 'i16', 'i32'], ['i16', 'i64'], ['u8', 'u32']],
                 'conv': [['f64', 'f32'], ['f64', 'i32'], ['f32', 'i16'], ['f32', 'u8'], ['f32', 'i32'], ['f32', 'i8'], ['f32', 'u16'], ['f64', 'i32', 'f32']],
                 'down': [['u8'], ['i16'], ['i32'], ['f32'], ['u8', 'i32'], ['i64'], ['i16', 'u8'], ['f64']],
                 'mix': [['i32'], ['i16', 'i32'], ['u8', 'i16'], ['f32'], ['f32', 'i32'], ['u8', 'u32'], ['f64', 'i32'], ['i64', 'i32'], r.sample([*INT, *FL], 2), r.sample([*INT, *FL], 3)]}[s.shape]
        s.ty = r.choice(s.few)
        s.arr = []      # name, type, step, most past the end of step*n, part, written
        s.part = r.random() < {'if': .75, 'mix': .3, 'total': .3}.get(s.shape, .05)
        s.flag = r.choice(['i < m', 'a_flag[i] != 0', 'a_flag[i] != 0'])
        s.ftype = r.choice(['i32', 'u8', s.ty[0] if s.ty[0] in INT else 'i32', 'i32'])
        s.ks = {t: s.val(t) for t in s.ty}
        s.totals = []
        s.body()
    def val(s, t):
        r = s.r
        if t in FL: return r.choice([0.0, -0.0, 1.0, -1.5, 0.25, 3.0, -7.0, 100.5, 1000.0])
        lo, hi = ends(t)
        return r.choice([0, 1, 2, 3, lo, hi, hi - 1, 5, 7, r.randint(lo, hi), r.randint(0, min(hi, 100))])
    def array(s, t, step=1, off=0, part=False, w=False, down=False):
        for a in s.arr:
            if a['t'] == t and a['step'] == step and a['part'] == part and a['w'] == w and a['down'] == down and s.r.random() < .75:
                a['off'] = max(a['off'], off); return a['n']
        n = f'{"o" if w else "a"}{len(s.arr)}'
        s.arr.append(dict(n=n, t=t, step=step, off=off, part=part, w=w, down=down)); return n
    def at(s, t, w=False, part=False):
        """an item of type t"""
        r = s.r
        if part: return f'{s.array(t, part=True, w=w)}[i]'
        if s.shape == 'stride' and r.random() < .7 or s.shape == 'mix' and r.random() < .15:
            st = s.st
            o = r.randrange(st)
            return f'{s.array(t, st, o, w=w)}[{st} * i{f" + {o}" if o else ""}]'
        if s.shape == 'down' and r.random() < .7: return f'{s.array(t, down=True, w=w)}[n - 1 - i]'
        o = 0 if w or r.random() < .85 else r.choice([1, 2])
        return f'{s.array(t, off=o, w=w)}[i{f" + {o}" if o else ""}]'
    def leaf(s, t):
        r = s.r
        q = r.random()
        if q < .72: return s.at(t)
        if s.inside and s.part and q < .8 and s.partok(t): return s.at(t, part=True)
        if q < .9: return f'k_{t}'if t in s.ks else lit(s.val(t), t)
        return lit(s.val(t), t)
    def partok(s, t): return size(t) >= 1
    def ex(s, t, d):
        r = s.r
        if d <= 0: return s.leaf(t)
        q = r.random()
        if t in INT:
            wider = [u for u in s.ty if u in INT and size(u) >= size(t) and u != t]
            fl = [u for u in s.ty if u in FL]
            narrow = [u for u in s.ty if u in INT and u != t]
            if s.shape in ('narrow', 'small', 'conv', 'mix') and q < .45:
                if fl and r.random() < .6:
                    x = s.ex(fl[0], d - 1)
                    if r.random() < .3: x = f'math.{r.choice(["round_even", "floor", "ceil", "trunc"])}({x})'
                    return f'({x} as {t})'
                u = r.choice(wider or ['i32'])
                if size(u) >= size(t) and u != t:
                    x = s.ex(u, d - 1)
                    if r.random() < .3: x = f'({x} >> {r.randrange(INT[u][0])})'
                    if r.random() < .45:
                        lo, hi = ends(t) if r.random() < .7 else sorted([s.val(t), s.val(t)])
                        lo, hi = lit(max(lo, ends(u)[0]), u), lit(min(hi, ends(u)[1]), u)
                        x = r.choice([f'math.clamp({x}, {lo}, {hi})', f'math.min(math.max({x}, {lo}), {hi})', f'math.max(math.min({x}, {hi}), {lo})', f'math.min({x}, {hi})'])
                    return f'({x} as {t})'
            if s.shape in ('small', 'mix') and q < .75 and size(t) >= 4:
                u = r.choice([u for u in ('i16', 'u16', 'u8', 'i8') if u in s.ty] or ['i16'])
                a, b = f'({s.ex(u, d - 2)} as {t})', f'({s.ex(u, d - 2)} as {t})'
                return r.choice([f'({a} *% {b})', f'(({a} *% {b}) >> {r.choice([1, 7, 8, 15, 16, 16, 17, 20])})', f'(({a} *% {b} +% 0x4000) >> 15)', f'(({a} +% {b} +% 1) >> 1)', f'({a} +% {b})', f'({a} -% {b})', f'math.abs({a} -% {b})'if INT[t][1] else f'({a} -% {b})'])
            if q < .12 and narrow: return f'({s.ex(r.choice(narrow), d - 1)} as {t})'
            a, b = s.ex(t, d - 1), s.ex(t, d - 1)
            if q < .62: return f'({a} {r.choice(["+%", "-%", "+%", "*%", "&", "|", "^"])} {b})'
            if q < .66 and size(t) >= 4: return f'({a} {r.choice(["<<", ">>"])} {r.choice([f"({b} & {INT[t][0] - 1})", f"({s.ex(t, 0)} & 31)"])})'
            if q < .72: return f'({a} {r.choice(["<<", ">>", ">>"])} {r.randrange(INT[t][0])})'
            if q < .75 and u_wide(s, t):
                lo, hi = ends(t)
                return f'math.clamp(({s.ex(u_wide(s, t), d - 1)} as {t}), {lit(lo, t)}, {lit(hi, t)})'
            if q < .84: return f'math.{r.choice(["min", "max"])}({a}, {b})'
            if q < .92: return f'(if {s.cond(d - 1)} {{ {a} }} else {{ {b} }})'
            return s.leaf(t)
        other = [u for u in s.ty if u != t and (u in FL or size(u) <= 4)]
        if other and q < .3: return f'({s.ex(r.choice(other), d - 1)} as {t})'
        a, b = s.ex(t, d - 1), s.ex(t, d - 1)
        if q < .7: return f'({a} {r.choice("++-**/")} {b})'
        if q < .8: return f'math.{r.choice(["min", "max"])}({a}, {b})'
        if q < .87: return f'math.{r.choice(["abs", "sqrt", "floor", "round_even"])}({a})'
        if q < .94: return f'(if {s.cond(d - 1)} {{ {a} }} else {{ {b} }})'
        return s.leaf(t)
    def cond(s, d):
        r = s.r
        t = r.choice(s.ty)
        c = f'{s.ex(t, d - 1)} {r.choice(["<", "<=", ">", ">=", "==", "!="])} {s.ex(t, d - 1) if r.random() < .5 else lit(s.val(t), t)}'
        if d > 0 and r.random() < .2: c = f'({c}) {r.choice(["&&", "||"])} ({s.cond(d - 1)})'
        return c
    def total(s, inside):
        r = s.r
        t = r.choice(s.ty)
        n = f't{len(s.totals)}'
        q = r.random()
        x = s.ex(t, r.choice([0, 0, 1, 2]))
        if t in FL or q < .6:
            s.totals.append((n, t, s.val(t)))
            how = r.random()
            if how < .45: return f'{n} = math.{r.choice(["min", "max"])}({", ".join(r.sample([n, x], 2))})'
            op = r.choice(['<', '>', '<=', '>='])
            if how < .85: return f'if {f"{x} {op} {n}" if r.random() < .5 else f"{n} {op} {x}"} {{ {n} = {x} }}'
            if how < .93: return f'{n} = if {x} {op} {n} {{ {x} }} else {{ {n} }}'
            y = s.ex(t, 0)
            f = r.choice(["min", "max"])
            return f'{n} = math.{f}(math.{f}({n}, {x}), {y})'
        w = r.choice([t, t, 'i64', 'i32', 'u32'])
        if size(w) < size(t): w = t
        s.totals.append((n, w, s.val(w)))
        if s.shape in ('small', 'total') and r.random() < .5 and size(t) < 4 and size(w) >= 4:
            y = s.ex(t, 0)
            d = f'(({x} as i32) -% ({y} as i32))'
            x = r.choice([f'(if {d} < 0 {{ {r.choice(["(5 as i32)", y + " as i32", "(0 as i32)"])} }} else {{ {d} }}) as {w}', f'({x} as {w}) *% ({y} as {w})', f'({x} as {w}) *% ({y} as {w})', f'math.abs(({x} as i32) -% ({y} as i32)) as {w}', f'({x} as {w})'])
            return f'{n} +%= {x}'
        return f'{n} {r.choice(["+%=", "+%=", "|=", "^=", "&=", "-%="])} {x} as {w}'
    def store(s, part):
        r = s.r
        t = r.choice(s.ty[1:] if s.shape in ('narrow', 'conv') and len(s.ty) > 1 else s.ty)
        x = s.ex(t, r.choice([1, 2, 2, 3]))
        if s.shape == 'stride' and r.random() < .5 and not part:   # whole groups
            a = s.array(t, s.st, s.st - 1, w=True)
            return '  '.join(f'{a}[{s.st} * i{f" + {o}" if o else ""}] = {s.ex(t, r.choice([0, 1, 2])) if o else x}' for o in range(s.st))
        at = s.at(t, w=True, part=part)
        if r.random() < .15 and t in INT: return f'{at} {r.choice(["+%=", "|=", "^="])} {x}'
        return f'{at} = {x}'
    def body(s):
        r = s.r
        s.st = r.choice([2, 2, 2, 4, 4, 8, 3])
        s.inside = False
        out = []
        stores = {'total': 0}.get(s.shape, r.choice([1, 1, 1, 2]))
        for _ in range(stores):
            if s.shape == 'if' or s.shape in ('mix', 'down', 'conv') and r.random() < .3:
                if s.part:
                    s.inside = True
                    c = s.flag if r.random() < .75 else f'{s.flag} && ({s.cond(1)})'
                    b = s.store(r.random() < .6)
                    if r.random() < .25: b += '  ' + s.store(r.random() < .6)
                    if r.random() < .2: b += '  ' + s.total(True)
                    s.inside = False
                    e = f' else {{ {s.store(False)} }}' if r.random() < .25 else ''
                else: c, b, e = s.cond(1), s.store(False), (f' else {{ {s.store(False)} }}' if r.random() < .4 else '')
                out.append(f'if {c} {{ {b} }}{e}')
            else: out.append(s.store(False))
        for _ in range(r.choice([1, 1, 2]) if s.shape == 'total' else r.choice([0, 0, 0, 1])):
            if r.random() < .3:
                s.inside = s.part
                c = s.flag if s.part else s.cond(1)
                b = s.total(True); s.inside = False
                out.append(f'if {c} {{ {b} }}')
            else: out.append(s.total(False))
        s.out = out
    def text(s):
        ps = [f'{a["n"]}: []{a["t"]}' for a in s.arr] + [f'a_flag: []{s.ftype}'] + [f'k_{t}: {t}' for t in s.ks] + ['n: i64', 'm: i64']
        L = [f'fn f{s.k}({", ".join(ps)}) -> u64 {{', '    var h: u64 = 1']
        for n, t, v in s.totals: L.append(f'    var {n}: {t} = {lit(v, t)}')
        L.append('    loop i in 0..n {')
        L += [f'        {x}' for x in s.out]
        L.append('    }')
        for n, t, v in s.totals:
            if t in FL: L.append(f'    let c{n} = {n}')
            L.append(f'    h = mix(h, {f"(&c{n} as *u{FL[t]}).* as u64" if t in FL else f"{n} as u64"})')
        L += ['    return h', '}']
        return '\n'.join(L)
    def drive(s):
        r = s.r
        L = [f'fn d{s.k}() {{', '    var h: u64 = 0', '    var at: i64 = 0', '    loop at < NS.len {', '        let n = NS[at]', '        at += 1']
        for lie in ([0, 0, 1] if any(a['w'] for a in s.arr) else [0, 0]):
            how = r.choice([0, 1, 2, 3, 4])
            L.append('        {')
            L.append(f'            let m = if n == 0 {{ 0 }} else {{ (next() % (n + 1) as u64) as i64 }}')
            args = []
            head = r.random() < .3
            ins = [a for a in s.arr if not a['w'] and not a['part']]
            for j, a in enumerate(s.arr):
                z = size(a['t']); ln = f'(if n == 0 {{ 0 }} else {{ (n - 1) * {a["step"]} + {a["off"] + 1} }})'
                have = 'm' if a['part'] else ln
                own = lie and a['w'] and not a['part'] and ins and r.random() < .8
                if own:   # lies over one that is read
                    b = r.choice(ins); jb = s.arr.index(b)
                    L.append(f'            let p{j} = P[{jb}] + 1024 + {r.choice([0, 0, z, -z, 2 * z, 16, 32, 64, 128, 5 * z, r.randint(-40, 40) * z, r.randint(1, 32) * z])}')
                else:
                    L.append(f'            fill_{a["t"]}(P[{j}], {how if r.random() < .7 else r.randrange(5)})')
                    L.append(f'            let p{j} = P[{j}] + ' + ('0' if head and not a['part'] else '1024' if lie and not a['part'] else f'(PAGE - {have} * {z})'))
                args.append(f'(p{j} as ^{a["t"]})[0..{ln}]')
            z = size(s.ftype)
            q = r.choice([1, 2, 2, 5])
            L.append(f'            let pf = P[{len(s.arr)}] + (PAGE - n * {z})')
            L.append(f'            loop i in 0..n {{ ((pf + i * {z}) as *{s.ftype}).* = if i < m && next() % {q} == 0 {{ 1 }} else {{ 0 }} }}')
            args.append(f'(pf as ^{s.ftype})[0..n]')
            args += [lit(v, t) for t, v in s.ks.items()] + ['n', 'm']
            L.append(f'            h = mix(h, f{s.k}({", ".join(args)}))')
            for j, a in enumerate(s.arr): L.append(f'            h = mix(h, hash(P[{j}]))')
            L.append('        }')
        L += ['    }', f'    fmt.println("f{s.k} {{}}", h)', '}']
        return '\n'.join(L)

def program(r, it):
    if it == 0: return edges(), []
    fs = [Fn(r, k) for k in range(8)]
    most = max(len(f.arr) for f in fs) + 1
    ns = [*range(0, 38), 47, 48, 63, 64, 65, 66, 79, 80]
    if any(a['step'] >= 8 for f in fs for a in f.arr): ns = [*range(0, 20), 31, 32, 33, 40]   # more would not fit the page
    src = PRE + f'let NS: [{len(ns)}]i64 = [{", ".join(map(str, ns))}]\nvar P: [{most}]i64 = [0; {most}]\n' + ''.join(fill(t) for t in [*INT, *FL])
    src += '\n'.join(f.text() + '\n' + f.drive() for f in fs)
    src += f'\nfn main() {{\n    loop i in 0..{most} {{ P[i] = page() }}\n' + '\n'.join(f'    d{f.k}()' for f in fs) + '\n}\n'
    return src, []

def edges():
    """Every float total from every start over runs of edge values, and every sum kept within limits, mean, high half,
    total of products and float made whole over all pairs of edge values: what a random program seldom meets."""
    H='''use std.fmt
use std.math
var X: u64 = 88172645463325252
fn next() -> u64 { X ^= X << 13  X ^= X >> 7  X ^= X << 17  return X >> 11 }
fn mix(h: u64, v: u64) -> u64 { let x = (h ^ v) *% 0x9E3779B97F4A7C15  return x ^ (x >> 31) }
'''
    out=[H]; calls=[]
    def bits(t):
        return (['0','(1 << 31)','0x7FC00000','0xFFC12345','0x7F800000','0xFF800000','0x7FE00001','0x3F800000','0xBF800000','1'],'u32') if t=='f32' else (['0','((-0x7FFFFFFFFFFFFFFF - 1) as u64)','0x7FF8000000000000','((-0x7FFFFFFFFFFFB) as u64)','0x7FF0000000000000','((-0x10000000000000) as u64)','0x7FFC000000000001','0x3FF0000000000000','((-0x4010000000000000) as u64)','1'],'u64')
    k=0
    for t in ('f32','f64'):
        e,u=bits(t)
        out.append(f'let E{t}: [10]{u} = [{", ".join(e)}]\nvar A{t}: [80]{t} = [0.0; 80]\nfn f{t}(i: i64) -> {t} {{ var b = E{t}[i]  return (&b as *{t}).* }}\n')
        forms=['m = math.min(m, a[i])','m = math.max(m, a[i])','m = math.max(a[i], m)','m = math.min(a[i], m)']+[f'if {x} {{ m = a[i] }}' for op in ('<','>','<=','>=') for x in (f'a[i] {op} m',f'm {op} a[i]')]+[f'm = if a[i] {op} m {{ a[i] }} else {{ m }}' for op in ('<','>','<=','>=')]+['m = math.max(m, math.abs(a[i]))','m = math.min(m, -a[i])']
        for f in forms:
            out.append(f'''fn g{k}(a: []{t}, s: {t}) -> {u} {{ var m = s  loop i in 0..a.len {{ {f} }}  var c = m  return (&c as *{u}).* }}
fn d{k}() {{
    var h: u64 = 0
    // Each start, a filling, and two others somewhere.
    loop s in 0..10 {{ loop z in 0..10 {{ loop r in 0..60 {{
        let n = (next() % 40) as i64
        loop i in 0..n {{ A{t}[i] = f{t}(z) }}
        if n > 0 {{
            A{t}[(next() % n as u64) as i64] = f{t}((next() % 10) as i64)
            A{t}[(next() % n as u64) as i64] = f{t}((next() % 10) as i64)
            if r % 3 == 0 {{ A{t}[(next() % n as u64) as i64] = f{t}((next() % 10) as i64) }}
        }}
        h = mix(h, g{k}(A{t}[0..n], f{t}(s)) as u64)
    }} }} }}
    fmt.println("{k} {{}}", h)
}}
'''); calls.append((f'd{k}()',t+' '+f)); k+=1
    # kept sums, averages, high halves over all pairs of edges
    for t,w in (('i8','i32'),('u8','i32'),('i16','i32'),('u16','i64')):
        b=int(t[1:]); s=t[0]=='i'; lo,hi=(-(1<<b-1),(1<<b-1)-1) if s else (0,(1<<b)-1)
        vals=sorted({lo,lo+1,lo+2,hi,hi-1,hi//2,0,1,2,3,77}|({-1,-2,-77} if s else {128,129}))
        n=len(vals)
        fs=[f'math.clamp(x + y, {lo}, {hi})',f'math.clamp(x - y, {lo}, {hi})',f'math.min(math.max(x + y, {lo}), {hi})',f'math.max(math.min(x - y, {hi}), {lo})',f'math.min(x + y, {hi})',f'math.max(x - y, {lo})','(x + y + 1) >> 1','(x * y) >> 16','(x * y) >> 19','(x * y + 0x4000) >> 15',f'math.clamp((x * y + 0x4000) >> 15, {lo}, {hi})','(x * y) >> 8',f'math.clamp(x * y, {lo}, {hi})',f'math.clamp(x + y, {lo+1}, {hi})',f'math.clamp(x + y, {lo}, {hi-1})','x + y','math.abs(x - y)',f'(math.clamp((x + y) as {t}, {lo}, {hi})) as {w}']
        out.append(f'let V{t}: [{n}]{t} = [{", ".join(map(str,vals))}]\nvar P{t}: [{n*n}]{t} = [0; {n*n}]\nvar Q{t}: [{n*n}]{t} = [0; {n*n}]\nvar R{t}: [{n*n}]{t} = [0; {n*n}]\nfn fill{t}() {{ loop i in 0..{n} {{ loop j in 0..{n} {{ P{t}[i * {n} + j] = V{t}[i]  Q{t}[i * {n} + j] = V{t}[j] }} }} }}\n'); calls.append((f'fill{t}()',None))
        for f in fs:
            out.append(f'''fn g{k}(a: []{t}, b: []{t}, o: []{t}) {{ loop i in 0..a.len {{ let x = a[i] as {w}  let y = b[i] as {w}  o[i] = ({f}) as {t} }} }}
fn d{k}() {{ var h: u64 = 0  g{k}(P{t}[..], Q{t}[..], R{t}[..])  loop i in 0..{n*n} {{ h = mix(h, R{t}[i] as u64) }}  fmt.println("{k} {{}}", h) }}
'''); calls.append((f'd{k}()',f'{t} {f}')); k+=1
        for f,z in (('x * y','i32'),('x * y','i64'),('x * x','i64'),('math.abs(x - y)','i64'),('x','i64'),('math.abs(x - y)','i32'),('if x > y { y } else { 0 }','i64')):
            out.append(f'''fn g{k}(a: []{t}, b: []{t}) -> {z} {{ var s: {z} = 0  loop i in 0..a.len {{ let x = a[i] as {w}  let y = b[i] as {w}  s +%= ({f}) as {z} }}  return s }}
fn d{k}() {{ var h: u64 = 0  loop i in 0..{n*n} {{ h = mix(h, g{k}(P{t}[i..], Q{t}[i..]) as u64) }}
  loop i in 0..{n} {{ loop j in 0..{n*n} {{ R{t}[j] = V{t}[i] }}  h = mix(h, g{k}(R{t}[..], R{t}[..]) as u64) }}  fmt.println("{k} {{}}", h) }}
'''); calls.append((f'd{k}()',f'{t} sum {z} {f}')); k+=1
    # floats made whole
    for t in ('f32','f64'):
        vals=['0.0','-0.0','0.5','-0.5','0.99','1.5','-1.5','127.0','127.9','128.0','-128.0','-128.9','-129.0','255.0','255.9','256.0','32767.0','32767.9','32768.0','-32768.0','-32768.9','-32769.0','65535.9','65536.0','2147483520.0','2147483648.0','-2147483648.0','-2147483904.0','1e10','-1e10','1e30','-1e30']+(['2147483646.5','2147483647.0','2147483647.5','-2147483648.5','-2147483649.0','3.5e38','1e-46','-1e300'] if t=='f64' else [])
        n=len(vals)
        out.append(f'var F{t}: [{n+8}]{t} = [{", ".join(vals+["0.0"]*8)}]\nfn fill{t}() {{ loop i in 0..8 {{ F{t}[{n} + i] = f{t}(2 + i) }} }}\n'); calls.append((f'fill{t}()',None))
        for f,z in [(f'x as {z}',z) for z in ('i8','u8','i16','u16','i32','u32','i64')]+[(f'math.round_even(x) as {z}',z) for z in ('i16','i32')]+[('x as i32 as i16','i16'),('x as i32 as u8','u8'),('math.clamp(x, -32768.0, 32767.0) as i32 as i16','i16')]:
            out.append(f'''fn g{k}(a: []{t}, o: []{z}) {{ loop i in 0..a.len {{ let x = a[i]  o[i] = {f} }} }}
fn d{k}() {{ var h: u64 = 0  var o: [{n+8}]{z} = [0; {n+8}]  loop s in 0..{n+8} {{ g{k}(F{t}[s..], o[s..])  loop i in 0..{n+8} {{ h = mix(h, o[i] as u64) }} }}  fmt.println("{k} {{}}", h) }}
'''); calls.append((f'd{k}()',f'{t} {f}')); k+=1
        if t=='f64':
            out.append(f'''fn g{k}(a: []f64, o: []f32) {{ loop i in 0..a.len {{ o[i] = a[i] as f32 }} }}
fn d{k}() {{ var h: u64 = 0  var o: [{n+8}]f32 = [0.0; {n+8}]  loop s in 0..{n+8} {{ g{k}(F{t}[s..], o[s..])  loop i in 0..{n+8} {{ h = mix(h, (^o[i] as *u32).* as u64) }} }}  fmt.println("{k} {{}}", h) }}
'''); calls.append((f'd{k}()',f'f64 as f32')); k+=1
    out.append('fn main() {\n'+'\n'.join('    '+c[0] for c in calls)+'\n}\n')
    return ''.join(out)

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=100)
    ap.add_argument('--seed', type=int, default=482)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('shapes', a.strata, a.out, a.count, a.seed, program, alike, debug_every=1) else 0)


if __name__ == '__main__':
    main()
