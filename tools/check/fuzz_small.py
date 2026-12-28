"""Differential fuzzer for small loops worked as rows (`src/turns.rs`), one or two statements each, so that most become rows and what
they lean on shows: turns that need what others gave, by every small distance; the same bytes as several types in one turn (BUGS 856, 857); a pointer
that leads to one of two arrays (858); what a caller sees of module-level arrays written in a function, some of them under a
condition (859), or into an array of the function's own (860); items of a small array that is written before they are used (861); and the shortcuts, on extreme numbers and with
counts long enough to overflow narrow lanes: totals of products and of distances, the least and the greatest, limits, means, high
halves, products of 64 bits, shifts, one place read under two conditions. The `--debug` build, which works a turn at a time, says what
is right. It was tried on compilers with a mistake put in on purpose, 29 of them, most of which the larger loops of the other fuzzers hid."""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import alike, fuzz  # noqa: E402
from fuzz_shapes import FL, INT, PRE, ends, lit, size  # noqa: E402


def needing(r, k):
    """A loop whose turns need what others gave: by every small distance, up, down and by steps, the distance known
    or only as it runs, a place read after another is written, or two written."""
    t = r.choice(['u8', 'i16', 'i32', 'i32', 'u32', 'i64', 'i64', 'f32', 'f64'])
    z = size(t)
    fl = t in FL
    other = [u for u in INT if u != t] if not fl else []
    n = r.choice([None, None, 4, 6, 8, 12, 16, 24, 32, 40, 64])
    lo = r.choice([0, 0, 1, 5])
    hi = 'n' if n is None else str(lo + n)
    # The second pointer's distance is known only as it runs.
    asked = r.random() < 0.55
    # 1: all go down, 2: some.
    down = r.choice([0, 0, 0, 1, 2])
    step = r.choice([1, 1, 1, 1, 2, 4]) if z < 8 else r.choice([1, 1, 1, 2])
    ps = {}
    def at(p, o, u=t, st=None, dn=None):
        st = step if st is None else st
        dn = down == 1 or (down == 2 and r.random() < 0.5) if dn is None else dn
        v = f'{p}_{u}'
        ps[v] = (p, u)
        i = f'({hi} - 1 - i)' if dn else 'i'
        i = i if st == 1 else f'{st} * {i}'
        return f"{v}[{i}{(f' + {o}' if o > 0 else f' - {-o}' if o < 0 else '')}]"
    # (As far apart as the loop is long, and one less.)
    near = [] if n is None else [n - 1, n, n + 1] * 3
    d = lambda: r.choice([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 15, 16, 17, 24, 31, 32, 33] + near) * r.choice([1, -1])
    q = lambda: 'q' if asked and r.random() < 0.7 else 'p'
    op = (lambda a, b: f"{a} {r.choice('+-*')} {b}") if fl else lambda a, b: f"{a} {r.choice(['+%', '-%', '^', '*%', '|'])} {b}"
    c = f'({r.choice([3, 5, 7])} as {t})'
    def read():
        if other and r.random() < 0.2:
            u = r.choice(other)
            return f'({at(q(), d(), u)} as {t})'
        return at(q(), d())
    def val():
        s = r.random()
        if s < 0.5:
            return op(read(), c)
        if s < 0.8:
            return op(read(), read())
        if s < 0.9:
            return f'math.max({read()}, {c})'
        return f'if {read()} > {c} {{ {read()} }} else {{ {c} }}'
    def write():
        if step > 1 and r.random() < 0.7:
            o = step * r.randint(-6, 6)
            p = q()
            dn = down == 1
            js = list(range(step))
            r.shuffle(js)
            return '  '.join((f'{at(p, o + j, dn=dn)} = {val()}' for j in js))
        if r.random() < 0.2 and other:
            u = r.choice(other)
            return f'{at(q(), d(), u)} = ({val()}) as {u}'
        return f'{at(q(), d() if r.random() < 0.5 else 0)} = {val()}'
    out = [write()]
    if r.random() < 0.35:
        out.append(write())
    if r.random() < 0.25 and z >= 4:
        out[-1] = f'if {read()} > {c} {{ {out[-1]} }}'
    tot = r.random() < 0.25 and (not fl)
    if tot:
        out.insert(r.randrange(len(out) + 1), f't +%= {read()} as i64')
    body = '\n        '.join(out)
    lets = ''.join((f'    let {v} = ({p} + 8192) as ^{u}\n' for v, (p, u) in ps.items()))
    text = f'fn f{k}(p: i64, q: i64, n: i64) -> i64 {{\n{lets}    var t: i64 = 0\n    loop i in {lo}..{hi} {{\n        {body}\n    }}\n    return t\n}}\n'
    zz = max((size(u) for _, u in ps.values()))
    far = [x * zz for x in [0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 64]]
    far = sorted({*far, *[-x for x in far]}) if asked else [0]
    ns = [lo + x for x in (0, 1, 3, 4, 5, 8, 9, 17, 33, 40)] if n is None else [0]
    u = t if fl else 'u8'
    fill = f'loop j in 0..{20480 // z} {{ ((M + j * {z}) as *{t}).* = ((j * 7919) % 1000 - 300) as {t} }}' if fl else 'loop j in 0..2560 { ((M + j * 8) as *u64).* = (j as u64 +% 1) *% 0x9E3779B97F4A7C15 }'
    text += f'fn d{k}() {{\n    var h: u64 = 0\n    loop far in ({far} as [{len(far)}]i64)[..] {{ loop n in ({ns} as [{len(ns)}]i64)[..] {{\n        {fill}\n        h = mix(h, f{k}(M, M + far, n) as u64)\n        loop j in 0..2560 {{ h = mix(h, ((M + j * 8) as *u64).*) }}\n    }} }}\n    fmt.println("f{k} {{}}", h)\n}}\n'
    return text


def as_others(r, k):
    """A loop whose turn has some bytes side by side, read and written as several types: all of them written in
    parts, and parts of them read before that, after it and between."""
    w = r.choice([2, 4, 4, 8, 8, 8, 16])
    asked = r.random() < 0.5
    n = r.choice([None, None, 8, 16, 32, 64])
    of = {z: [t for t in [*INT, *FL] if size(t) == z] for z in (1, 2, 4, 8)}
    def at(p, off, t):
        return f'(({p} + i * {w}{f" + {off}" if off > 0 else f" - {-off}" if off < 0 else ""}) as *{t}).*'
    def number(t, x):
        return f'({x} * 8.0) as i64' if t in FL else f'{x} as i64'
    def read(p, far=0):
        z = r.choice([z for z in (1, 2, 4, 8) if z <= w])
        t = r.choice(of[z])
        return number(t, at(p, far * w + z * r.randrange(w // z), t))
    def val(t):
        if t in FL:
            return r.choice([f'(i & 63) as {t}', f'({read("q", r.choice([0, 0, 1, -1]))} & 255) as {t}', '1.5'])
        return f'({r.choice([read("q", r.choice([0, 0, 1, -1])), f"i *% {r.choice([1, 3, 77, 65793])}", f"i *% {r.choice([5, 1027])} +% k"])}) as {t}'
    z = r.choice([z for z in (1, 2, 4, 8) if z <= w and w // z <= 4])
    writes = []
    for j in range(w // z):
        t = r.choice(of[z]) if r.random() < 0.3 or not writes else kind
        kind = t
        writes.append(f'{at("p", j * z, t)} = {val(t)}')
    if r.random() < 0.15:
        writes.pop()
    r.shuffle(writes)
    out = writes
    for j in range(r.choice([1, 1, 2, 3])):
        x = read(r.choice(['p', 'p', 'p', 'q']), r.choice([0, 0, 0, 0, 1, -1]))
        s = r.choice([f't +%= {x}', f't ^= {x}', f'((o + i * 8 + {j * 8000}) as *i64).* = {x}', f'((o + i * 4 + {j * 8000}) as *i32).* = ({x}) as i32'])
        out.insert(r.choice([0, len(out), len(out), r.randrange(len(out) + 1)]), s)
    body = '\n        '.join(out)
    text = f'fn f{k}(p: i64, q: i64, o: i64, n: i64, k: i64) -> i64 {{\n    var t: i64 = 0\n    loop i in 0..{"n" if n is None else n} {{\n        {body}\n    }}\n    return t\n}}\n'
    far = [0, 1, 2, 3, 4, 7, 8, 9, 16, 32, 33] if asked else [2000]
    far = sorted({x * w for x in far} | {-x * w for x in far if asked})
    ns = [1, 3, 4, 5, 8, 9, 17, 33, 64] if n is None else [0]
    return text + f'''fn d{k}() {{
    var h: u64 = 0
    loop far in ({far} as [{len(far)}]i64)[..] {{ loop n in ({ns} as [{len(ns)}]i64)[..] {{
        loop j in 0..6000 {{ ((M + j * 4) as *u32).* = (((j * 7919) % 1000) as f32 - 300.0) as i32 as u32 & 0x7fff }}
        h = mix(h, f{k}(M + 8192, M + 8192 + far, M + 40000, n, j_of(n)) as u64)
        loop j in 0..9000 {{ h = mix(h, ((M + j * 8) as *u64).*) }}
    }} }}
    fmt.println("f{k} {{}}", h)
}}
'''


def either(r, k):
    """Loops through a pointer that leads to one of two arrays of the frame, and is given its place in branches."""
    t = r.choice(['i32', 'i64', 'i64', 'u8', 'i16', 'f32', 'f64'])
    c = lambda: lit(r.choice([1, 2, 3, 5]) if t in INT else r.choice([0.5, 1.0, 2.0]), t)
    op = '+' if t in FL else '+%'
    seen = lambda s: r.choice([f'note(^{s}[0] as i64)', f'M = M ^ {r.randrange(1, 9)}', f'fmt.println("{s}")'])
    a = lambda: f'{r.choice(["a", "b", "p", "p"])}[i{r.choice(["", "", " + 1", " + 2", " + 9"])}]'
    way = lambda s: f'{seen(s)}  p = ^{s}[{r.randrange(4)}]'
    first = f'if c {{ {way("b")} }} else {{ {way("a")} }}' if r.random() < 0.7 else f'if c {{ {way("b")} }}'
    if r.random() < 0.2:
        first += f'\n    let p = ^p[{r.randrange(3)}]'
        first = first.replace('  p = ', '  p0 = ').replace('let p = ^p[', 'let p = ^p0[')
        start = f'    var p0 = ^a[{r.randrange(3)}]\n'
    else:
        start = f'    var p = ^a[{r.randrange(3)}]\n'
    loops = ''
    for _ in range(r.choice([1, 2, 2])):
        n = r.choice(['n', 'n', '32', '64'])
        loops += f'    loop i in 0..{n} {{ {a()} = {a()} {op} {r.choice([a(), c()])} }}\n'
    bits = f'(&v as *u{FL[t]}).* as u64' if t in FL else 'v as u64'
    ends_ = ''.join(f'    loop x in {s}[..] {{ let v = x  h = mix(h, {bits}) }}\n' for s in 'ab')
    return (f'fn f{k}(c: bool, n: i64) -> u64 {{\n    var a: [100]{t} = [{c()}; 100]\n    var b: [100]{t} = [{c()}; 100]\n'
            f'    loop i in 0..100 {{ a[i] = (i & 15) as {t}  b[i] = (i & 7) as {t} }}\n{start}    {first}\n{loops}    var h: u64 = 1\n{ends_}    return h\n}}\n'
            f'fn d{k}() {{\n    loop n in ([1, 4, 9, 40, 63] as [5]i64)[..] {{ fmt.println("f{k} {{}} {{}}", f{k}(true, n), f{k}(false, n)) }}\n}}\n')


def on_globals(r, k):
    """A function without an answer that writes arrays of the module, from one another, a table or its count, often under a
    condition; and its caller, that reads them before it and after it."""
    t = r.choice(['i32', 'i32', 'u32', 'i64', 'f32', 'f64', 'i16', 'u8'])
    fl = t in FL
    room = 80
    num = (lambda: lit(r.choice([0.5, 2.0, 3.0]), t)) if fl else lambda: lit(r.choice([1, 3, 5, 7, 77]), t)
    op = (lambda: r.choice('+-*')) if fl else lambda: r.choice(['+%', '-%', '*%', '^', '&'])
    def item(d=0):
        x = f'{r.choice("GHTT")}{k}[i{r.choice(["", "", "", " + 1"])}]'
        return r.choice([x, x, x, f'(i as {t})', 'k'])
    def val():
        x = f'({item()} {op()} {r.choice([item(), num()])})'
        return x if r.random() < 0.4 else f'{x} {op()} ({item()} {op()} {num()})'
    lines = []
    # The second array is one of the function's own, now and then, and made from itself.
    own = r.random() < 0.4
    for _ in range(r.choice([1, 1, 2])):
        s = f'{r.choice("GGH")}{k}[i] = {val()}'
        if own and r.random() < 0.7:
            s = f'H{k}[i] = H{k}[i] {op()} {r.choice([num(), val()])}'
        c = r.random()
        if c < 0.75:
            s = f'if {item()} {r.choice(["<", ">", ">=", "!="])} {num()} {{ {s} }}'
        lines.append(s)
    n = r.choice(['n', '8', '16', '16', '32', '32', '64'] + ['n'] * 6 * own)
    at = [r.randrange(8) for _ in range(3)]
    here = f'    var H{k}: [{room}]{t} = [{num()}; {room}]\n' if own else ''
    there = '' if own else f'var H{k}: [{room}]{t} = [{num()}; {room}]\n'
    seen = f'    loop v in H{k}[..] {{ if v != {num()} {{ G{k}[79] = v }} }}\n    G{k}[78] = H{k}[{at[1]}]\n' if own else ''
    bits = lambda v: f'(&{v} as *u{FL[t]}).* as u64' if fl else f'{v} as u64'
    table = ', '.join(lit((j * 7 + k) % 13 if not fl else ((j * 7 + k) % 13) * 0.5, t) for j in range(room))
    loop_ = '\n        '.join(lines)
    way = r.choice([f'if n > 3 {{ w{k}(n, k) }}', f'w{k}(n, k)', f'w{k}(n, k)\n    w{k}(n, k)'])
    return (f'let T{k}: [{room}]{t} = [{table}]\nvar G{k}: [{room}]{t} = [{num()}; {room}]\n{there}'
            f'fn w{k}(n: i64, k: {t}) {{\n{here}    loop i in 0..{n} {{\n        {loop_}\n    }}\n{seen}}}\n'
            f'fn f{k}(n: i64, k: {t}) -> u64 {{\n    let (a, b) = (G{k}[{at[0]}], G{k}[{at[1]}])\n    {r.choice(["", f"G{k}[{at[2]}] = k"])}\n    {way}\n'
            f'    let (c, d, e) = (G{k}[{at[0]}], G{k}[78], G{k}[{at[2]}])\n    return mix(mix(mix(mix({bits("a")}, {bits("b")}), {bits("c")}), {bits("d")}), {bits("e")})\n}}\n'
            f'fn d{k}() {{\n    var h: u64 = 0\n    loop n in ([64, 9, 32, 3] as [4]i64)[..] {{\n        h = mix(h, f{k}(n, {num()}))\n'
            f'        loop j in 0..{room} {{ let (x, y) = (G{k}[j], {"G" if own else "H"}{k}[j])  h = mix(mix(h, {bits("x")}), {bits("y")}) }}\n    }}\n    fmt.println("f{k} {{}}", h)\n}}\n')


def on_items(r, k):
    """Small arrays held in registers: their items taken, the arrays changed, and new ones made of the items, in any order."""
    t = r.choice(['f32', 'f32', 'f32', 'f64', 'i32'])
    n = r.choice([2, 3, 4, 4, 4, 8])
    fl = t in FL
    num = (lambda: lit(r.choice([0.5, 2.0, 3.0, 1.0]), t)) if fl else lambda: lit(r.choice([1, 3, 5, 7]), t)
    op = (lambda: r.choice('+-*')) if fl else lambda: r.choice(['+%', '-%', '*%', '^'])
    held = ['p', 'q', 'o']
    lines, names = [], []
    def items():
        a = names[-1] if names and r.random() < 0.8 else r.choice(names or [None])
        w = r.random()
        if a is None or w < 0.2:
            b = r.choice(held)
            a = [f'{b}[{i}]' for i in range(n)]
        if w > 0.85:
            a = r.sample(a, n)
        elif w > 0.75:
            a = [r.choice(a) for _ in a]
        return a
    def change():
        b = r.choice(held)
        return r.choice([f'{b} = {b} {op()} {num()}', f'{b} = {r.choice(held)} {op()} {r.choice(held)}', f'{b} = {r.choice(held)}',
                         f'{b}[{r.randrange(n)}] = {num()}'])
    for s in range(r.randint(4, 9)):
        w = r.random()
        if w < 0.35 or not names:
            b = r.choice(held)
            own = [f'a{s}_{i}' for i in range(n)]
            lines.append(f'let ({", ".join(own)}) = ({", ".join(f"{b}[{i}]" for i in range(n))})')
            names.append(own)
            if r.random() < 0.7:
                lines.append(change())
        elif w < 0.55:
            lines.append(change())
        elif w < 0.7:
            a, b, how = items(), items(), r.choice(['<', '>', '!='])
            lines.append(f'loop j, v in ([{", ".join(f"{x} {how} {y}" for x, y in zip(a, b))}] as [{n}]bool)[..] {{ if v {{ h = mix(h, j as u64) }} }}')
        else:
            a, x, c = items(), op(), r.random()
            b = [r.choice(['k', num()])] * n if c < 0.6 else items()
            made = [f'{i} {x} {j}' for i, j in zip(a, b)]
            if fl and c > 0.8:
                made = [f'(if {i} < {j} {{ {i} }} else {{ {j} }})' for i, j in zip(a, b)]
            to = r.choice(held)
            lines += [f'{to}[{i}] = {m}' for i, m in enumerate(made)] if r.random() < 0.3 else [f'{to} = [{", ".join(made)}]']
    # What is kept small stays a number.
    ends = [f'{b} = {b} * {lit(0.125, t)}' for b in held] if fl else []
    bits = lambda v: f'(&{v} as *u{FL[t]}).* as u64' if fl else f'{v} as u64'
    body = '\n        '.join(lines + ends)
    begins = '\n'.join(f'    var {b}: [{n}]{t} = [{", ".join(lit(i + 1 + 4 * j, t) if not fl else lit(i + 1.5 + 4 * j, t) for i in range(n))}]' for j, b in enumerate(held))
    see = ' '.join(f'loop v in {b}[..] {{ h = mix(h, {bits("v")}) }}' for b in held)
    return (f'fn f{k}(n: i64, k: {t}) -> u64 {{\n    var h: u64 = 0\n{begins}\n    loop i in 0..n {{\n        {body}\n    }}\n    {see}\n    return h\n}}\n'
            f'fn d{k}() {{\n    fmt.println("f{k} {{}} {{}} {{}}", f{k}(1, {num()}), f{k}(3, {num()}), f{k}(4, {num()}))\n}}\n')


def idiom(r, k):
    """A loop of what rows have an instruction or a shortcut for."""
    ps = {}
    tots = []
    def a(t, o=None):
        v = r.choice(['p', 'q', 's']) + '_' + t
        ps[v] = t
        o = r.choice([0, 0, 0, 0, 1]) if o is None else o
        return f"{v}[i{(' + 1' if o else '')}]"
    def num(t):
        lo, hi = ends(t)
        return r.choice([0, 1, 2, 3, 5, 7, 100, 255, 256, -1, -2, -128, -129, 127, 128, 32767, -32768, 32768, 65535, 65536, lo, hi, hi - 1, lo + 1, r.randint(lo, hi)])
    def c(t):
        lo, hi = ends(t)
        while True:
            v = num(t)
            if lo <= v <= hi:
                return lit(v, t)
    small = lambda: r.choice(['u8', 'i8', 'i16', 'u16'])
    wide = lambda t: r.choice([u for u in ('i16', 'i32', 'u32', 'i64') if size(u) > size(t)])
    any_ = lambda: r.choice(['u8', 'i8', 'i16', 'u16', 'i32', 'u32', 'i64', 'u64'])
    # What an operator of `w` is given: something narrower, or a number.
    def opd(w, t=None):
        t = t or small()
        return f'({a(t)} as {w})' if r.random() < 0.85 else c(w)
    def cond():
        t = any_() if r.random() < 0.8 else r.choice(['f32', 'f64'])
        if t in FL:
            return f"{a(t)} {r.choice(['<', '<=', '>', '>=', '==', '!='])} {r.choice([a(t), lit(r.choice([0.0, 1.0, -0.0]), t)])}"
        return f"{a(t)} {r.choice(['<', '<=', '>', '>=', '==', '!='])} {(a(t) if r.random() < 0.5 else c(t))}"
    def tot(t):
        n = f't{len(tots)}'
        tots.append((n, t, c(t) if t in INT else lit(r.choice([0.0, -0.0, 1.0, -1.5, 1e+30]), t)))
        return n
    out = []
    def store(t, x):
        out.append(f'o_{t}[i] = {x}')
        ps[f'o_{t}'] = t
    def total_products():
        w = r.choice(['i32', 'i64', 'i64', 'i64', 'u32'])
        t = small()
        u = r.choice([t, t, small()])
        n = tot(w)
        e = f'{opd(w, t)} *% {opd(w, u)}'
        if r.random() < 0.3:
            e = f"(({opd('i32', t)} *% {opd('i32', u)}) as {w})"
        out.append(f'{n} +%= {e}')
    def total_apart():
        t = r.choice(['u8', 'u8', 'i8', 'u16', 'i16'])
        w = r.choice(['i32', 'i64', 'u32'])
        d = f'(({a(t)} as i32) - ({a(t)} as i32))'
        n = tot(w)
        e = r.choice([f'(math.abs({d}) as {w})', f'((if {d} < 0 {{ 0 - {d} }} else {{ {d} }}) as {w})', f'({d} as {w})', f'({a(t)} as {w})'])
        out.append(f'{n} +%= {e}')
    def total_cast():
        t = any_()
        w = r.choice([u for u in INT if size(u) >= size(t)])
        n = tot(w)
        x = f'({a(t)} as {w})'
        if r.random() < 0.4:
            x = f"(if {cond()} {{ {x} }} else {{ {r.choice([c(w), '(0 as ' + w + ')'])} }})"
        out.append(f"{n} {r.choice(['+%=', '+%=', '+%=', '-%=', '^=', '|=', '&='])} {x}")
    def least():
        t = any_() if r.random() < 0.6 else r.choice(['f32', 'f64'])
        w = t if t in FL else r.choice([t, t, t] + [u for u in INT if size(u) > size(t)])
        n = tot(w)
        x = f'({a(t)} as {w})' if w != t else a(t)
        if t in INT and r.random() < 0.2:
            x = f"({x} {r.choice(['+%', '-%', '^'])} {c(w)})"
        f = r.choice(['min', 'max'])
        op = {'min': r.choice(['<', '<=']), 'max': r.choice(['>', '>='])}[f]
        s = r.choice([f'{n} = math.{f}({n}, {x})', f'{n} = math.{f}({x}, {n})', f'if {x} {op} {n} {{ {n} = {x} }}'])
        if t in INT and r.random() < 0.2:
            b = r.choice(['i32', 'i64', 'u32'])
            s = f"{n} = math.{f}({n} as {b}, {a(r.choice(['i32', 'i64', 'u32', 'i16', t]))} as {b}) as {w}"
        if r.random() < 0.45:
            s = f'if {cond()} {{ {s} }}'
        out.append(s)
    def small_store():
        t = small()
        w = wide(t)
        u, v = (r.choice([t, t, small()]), r.choice([t, t, small()]))
        while size(u) >= size(w):
            u = small() if size(w) > 2 else r.choice(['u8', 'i8'])
        while size(v) >= size(w):
            v = small() if size(w) > 2 else r.choice(['u8', 'i8'])
        x, y = (opd(w, u), opd(w, v))
        q = r.random()
        lo, hi = ends(t)
        lim = lambda e: r.choice([f'math.clamp({e}, {l}, {h})', f'math.min(math.max({e}, {l}), {h})', f'math.max(math.min({e}, {h}), {l})', f'(if {e} > {h} {{ {h} }} else {{ {e} }})', f'(if {e} < {l} {{ {l} }} else {{ {e} }})'])
        l, h = (lit(max(lo, ends(w)[0]), w), lit(min(hi, ends(w)[1]), w))
        if r.random() < 0.15:
            l, h = sorted([max(lo, ends(w)[0]), r.randint(max(lo, ends(w)[0]), min(hi, ends(w)[1]))])
            l, h = (lit(l, w), lit(h, w))
        if q < 0.4:
            e = lim(f"({x} {r.choice(['+%', '-%'])} {y})")
        elif q < 0.6:
            e = f'(({x} +% {y} +% 1) >> 1)'
        elif q < 0.8 and size(w) >= 4:
            e = r.choice([f'(({x} *% {y}) >> {r.choice([15, 16, 16, 16, 17, 20, 24])})', f'(({x} *% {y} +% 0x4000) >> 15)'])
        elif q < 0.9:
            e = lim(a(w))
        else:
            f = r.choice(FLS)
            e = f'({a(f)} as {w})' if w != 'i16' else lim(x)
        store(t, f'({e} as {t})')
    FLS = ['f32', 'f64']
    def product():
        w = r.choice(['i64', 'i64', 'u64'])
        t, u = (r.choice(['i32', 'u32', 'i64', 'u64', 'i16', 'u8']), r.choice(['i32', 'u32', 'i64', 'u64']))
        x = r.choice([f'({a(t)} as {w})', f'({a(t)} as {w})', c(w), f'k_{w}'])
        y = f'({a(u)} as {w})'
        if r.random() < 0.1:
            y = x
        store(w, f'{x} *% {y}' if r.random() < 0.5 else f'{y} *% {x}')
    def shift():
        w = r.choice(['i32', 'u32', 'i64', 'u64', 'i16', 'u8'])
        b = 8 * size(w)
        q = r.random()
        x = r.choice([a(w), f'({a(any_())} as {w})', f"({a(w)} {r.choice(['+%', '*%'])} {c(w)})"])
        by = str(r.randrange(b)) if q < 0.4 else f'(({a(any_())} as {w}) & {b - 1})' if q < 0.7 else f'(k_{w} & {b - 1})' if q < 0.8 else f"(({a('u8')} as {w}) & {b - 1})"
        store(w, f"{x} {r.choice(['<<', '>>', '>>'])} {by}")
    def two_ways():
        t = r.choice(['i32', 'u32', 'i64', 'f32', 'f64'])
        s1, s2 = (cond(), cond())
        x = a(t, 0)
        w = tot(t) if t in INT else None
        z = lit(0 if t in INT else 0.0, t)
        op = '+%' if t in INT else '+'
        form = r.randrange(4)
        if form == 0:
            store(t, f'(if {s1} {{ {x} }} else {{ {z} }}) {op} (if {s2} {{ {x} }} else {{ {z} }})')
        elif form == 1:
            out.append(f'if {s1} {{ o_{t}[i] = {x} }}  if {s2} {{ o_{t}[i] = {x} {op} {x} }}')
            ps[f'o_{t}'] = t
        elif form == 2 and w:
            out.append(f'if {s1} {{ {w} +%= {x} }}')
            store(t, f'if {s2} {{ {x} }} else {{ {z} }}')
        else:
            store(t, f'if {s1} {{ if {s2} {{ {x} }} else {{ {z} }} }} else {{ {a(t)} }}')
    def compare():
        t, u = (any_(), any_())
        w = r.choice(['u64', 'i64', 'u32', 'i32', 'u16'])
        o = r.choice(['u8', 'i16', 'i32', 'i64'])
        store(o, f"if ({a(t)} as {w}) {r.choice(['<', '<=', '>', '>=', '==', '!='])} ({a(u)} as {w}) {{ {c(o)} }} else {{ {a(o)} }}")
    kinds = [total_products, total_products, total_apart, total_cast, total_cast, least, least, least, small_store, small_store, small_store, product, product, shift, shift, two_ways, two_ways, compare]
    r.choice(kinds)()
    if r.random() < 0.15:
        r.choice(kinds)()
    n = r.choice([None, None, 8, 16, 32, 64, 256, 1024, 4096])
    text = f'fn f{k}(m: i64, n: i64, k_i32: i32, k_u32: u32, k_i64: i64, k_u64: u64, k_i16: i16, k_u8: u8) -> u64 {{\n    var h: u64 = 1\n'
    for v, t in ps.items():
        text += f"    let {v} = (m + {'pqso'.index(v[0]) * 40000}) as ^{t}\n"
    for x, t, v in tots:
        text += f'    var {x}: {t} = {v}\n'
    text += f"    loop i in 0..{('n' if n is None else n)} {{\n" + ''.join((f'        {x}\n' for x in out)) + '    }\n'
    for x, t, _ in tots:
        text += (f'    let c{x} = {x}\n' if t in FL else '') + f"    h = mix(h, {(f'(&c{x} as *u{FL[t]}).* as u64' if t in FL else f'{x} as u64')})\n"
    text += '    return h\n}\n'
    ks = ', '.join((c(t) for t in ('i32', 'u32', 'i64', 'u64', 'i16', 'u8')))
    text += f"fn d{k}() {{\n    var h: u64 = 0\n    loop how in 0..{(12 if n is None else 6)} {{\n        let n: i64 = {('([5, 8, 17, 33, 100, 1000, 4000, 4096, 31, 64, 129, 3] as [12]i64)[how]' if n is None else n)}\n"
    for j, z in enumerate('pqso'):
        t = next((t for v, t in ps.items() if v[0] == z), None)
        text += f"        fill_{t or 'u8'}(M + {j * 40000}, {r.choice(['how % 6', 'how % 6', '(how + 1) % 6', str(r.randrange(6))])})\n"
    text += f'        h = mix(h, f{k}(M, n, {ks}))\n        loop j in 0..5000 {{ h = mix(h, ((M + 120000 + j * 8) as *u64).*) }}\n    }}\n    fmt.println("f{k} {{}}", h)\n}}\n'
    return text


def fill(t):
    """Fills 40,000 bytes with numbers of `t`: any, those at its ends, one again and again, zeros of either sign among others."""
    z = size(t)
    n = 40000 // z
    if t in INT:
        lo, hi = ends(t)
        sp = [0, 1, lo, hi, hi - 1, lo + 1, hi // 2, 3]
        one = lambda x: lit(x, t)
        rand = f'next() as {t}'
    else:
        sp = [0.0, -0.0, 1.0, -1.0, 1e+30, -2.5, 0.5, 300.0]
        one = lambda x: lit(x, t)
        rand = f'(next() % 2000) as {t} - 1000.5'
    nan = '' if t in INT else f"        if how == 4 && i % 37 == 11 {{ v = {('(math.NAN as f32)' if t == 'f32' else 'math.NAN')} }}\n"
    return f"let S_{t}: [8]{t} = [{', '.join(map(one, sp))}]\nfn fill_{t}(p: i64, how: i64) {{\n    let one = S_{t}[2 + (next() % 2) as i64]\n    loop i in 0..{n} {{\n        var v = {rand}\n        if how == 1 || how == 4 {{ v = S_{t}[(next() % 8) as i64] }}\n        if how == 2 {{ v = one }}\n        if how == 3 {{ let z = next() % 4  v = if z < 2 {{ S_{t}[z as i64] }} else {{ if one < {lit(2 if t in INT else 0.75, t)} {{ S_{t}[3] }} else {{ S_{t}[2] }} }} }}\n        if how == 5 && next() % 4 != 0 {{ v = one }}\n{nan}        ((p + i * {z}) as *{t}).* = v\n    }}\n}}\n"


def program(r, it):
    x, a = PRE.index('var X:'), PRE.index('fn mix')
    src = 'use std.fmt\nuse std.math\nvar M: i64 = 0\nvar ROOM: [20100]u64 = [0; 20100]\n' + PRE[x:PRE.index('\n', PRE.index('fn next')) + 1] + PRE[a:]
    src += 'fn note(at: i64) { (at as *u8).* ^= 1 }\nfn j_of(n: i64) -> i64 { return n * 3 + 1 }\n'
    each = [needing, idiom, as_others, needing, idiom, either, on_globals, on_items][it % 8]
    if each is idiom:
        src += ''.join(fill(t) for t in [*INT, *FL])
    src += ''.join(each(r, k) for k in range(24))
    return src + 'fn main() {\n    M = (&ROOM[0]) as i64\n' + ''.join(f'    d{k}()\n' for k in range(24)) + '}\n', []


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=837)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('small', a.strata, a.out, a.count, a.seed, program, alike, debug_every=1) else 0)


if __name__ == '__main__':
    main()
