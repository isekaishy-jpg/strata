"""Differential fuzzer for `match` lowering: random matches, results checked against a Python oracle.

The arms return, assign, or give a value; and where they give one, some leave instead, by `return`,
`break` or `continue`."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import fuzz  # noqa: E402

TYPES = {
    'i8': (8, True), 'u8': (8, False), 'i16': (16, True), 'u16': (16, False),
    'i32': (32, True), 'u32': (32, False), 'i64': (64, True), 'u64': (64, False),
}

def bounds(t):
    bits, signed = TYPES[t]
    return (-(1 << (bits - 1)), (1 << (bits - 1)) - 1) if signed else (0, (1 << bits) - 1)

def wrap(v, t):
    bits, signed = TYPES[t]
    v &= (1 << bits) - 1
    if signed and v >= 1 << (bits - 1):
        v -= 1 << bits
    return v

def lit(v, t):
    lo, hi = bounds(t)
    assert lo <= v <= hi
    if t == 'i64' and v == lo:
        return None  # not writable as a single literal
    if not TYPES[t][1] and v > 0xFFFF:
        return hex(v).upper().replace('0X', '0x')
    return str(v)

def i64(v):
    v &= (1 << 64) - 1
    return v - (1 << 64) if v >= 1 << 63 else v

def gen_fn(rng, k):
    t = rng.choice(list(TYPES))
    lo, hi = bounds(t)
    style = rng.random()
    if style < 0.4:
        center, spread = rng.choice([0, 0, 10, 100]), rng.choice([8, 40, 200])
    elif style < 0.6:
        center, spread = rng.choice([lo, hi]), rng.choice([8, 300])
    else:
        center, spread = rng.randint(lo, hi), rng.choice([20, 1000, 1 << 20, hi - lo])
    def val():
        v = center + rng.randint(-spread, spread)
        return min(hi, max(lo + (1 if t == 'i64' else 0), v))
    def pat():
        r = rng.random()
        if r < 0.6:
            v = val()
            return ('int', v, v)
        a, b = sorted((val(), val()))
        return ('range', a, b)
    arms, taken = [], []  # `taken`: the spans arms without a guard match so far, none touching another
    def covered(a, b):
        return any(x <= a and b <= y for x, y in taken)
    def take(a, b):
        joined = [(x, y) for x, y in taken if x <= b + 1 and a <= y + 1]
        for span in joined:
            taken.remove(span)
        taken.append((min([a] + [x for x, _ in joined]), max([b] + [y for _, y in joined])))
    for _ in range(rng.randint(1, 48)):
        subs = [pat() for _ in range(1 if rng.random() < 0.75 else rng.randint(2, 4))]
        guard = rng.randint(-2, 6) if rng.random() < 0.12 else None
        # A value or a span that the arms above without a guard match whole, one alone or some
        # together, can never run, and the compiler refuses it, with a guard or without.
        live = []
        for s in subs:
            if not covered(s[1], s[2]):
                if guard is None:
                    take(s[1], s[2])
                live.append(s)
        subs = live
        if subs:
            arms.append((subs, guard, rng.randint(1, 999)))
    has_default = rng.random() < 0.8
    default = rng.randint(1000, 1999)
    after = rng.randint(2000, 2999)

    def text(sub):
        _, a, b = sub
        return lit(a, t) if sub[0] == 'int' else f"{lit(a, t)}..={lit(b, t)}"
    form = rng.choice(['ret', 'assign', 'expr', 'leave'])
    if form in ('expr', 'leave'):
        has_default = True
    if form == 'leave':
        return leaving(rng, k, t, arms, default, after, text, bounds_of(arms, lo, hi, val, rng, t))
    lines = [f"fn f{k}(x: {t}, g: i64) -> i64 {{"]
    if form == 'assign':
        lines.append(f"    var r: i64 = {after}")
    lines.append("    return match x {" if form == 'expr' else "    match x {")
    for subs, guard, res in arms:
        g = f" if g > {guard}" if guard is not None else ""
        body = {'ret': f"return {res}", 'assign': f"r = {res}", 'expr': str(res)}[form]
        lines.append(f"        {' | '.join(text(s) for s in subs)}{g} => {body}")
    if has_default:
        body = {'ret': f"return {default}", 'assign': f"r = {default}", 'expr': str(default)}[form]
        lines.append(f"        _ => {body}")
    lines.append("    }")
    if form == 'ret':
        lines.append(f"    return {after}")
    elif form == 'assign':
        lines.append("    return r")
    lines.append("}")

    def oracle(x, g):
        for subs, guard, res in arms:
            if any(a <= x <= b for _, a, b in subs) and (guard is None or g > guard):
                return res
        return default if has_default else after

    vals, gs = bounds_of(arms, lo, hi, val, rng, t)
    return t, "\n".join(lines), vals, gs, oracle

def bounds_of(arms, lo, hi, val, rng, t):
    """Values to try: every bound and its neighbours, the type's ends, and some at random; and the guards' values."""
    vals = {lo, hi, lo + 1, hi - 1, 0, 1, -1}
    for subs, _, _ in arms:
        for _, a, b in subs:
            vals |= {a - 1, a, a + 1, b - 1, b, b + 1}
    vals |= {val() for _ in range(10)}
    vals = sorted({wrap(v, t) for v in vals})
    if len(vals) > 120:
        vals = rng.sample(vals, 120)
    return vals, [rng.randint(-3, 7) for _ in vals]

def leaving(rng, k, t, arms, default, after, text, tried):
    """A match whose arms give a number or a row of them, or leave, in a loop of three turns."""
    row = rng.random() < 0.5
    ways = [rng.choice(['value', 'value', 'return', 'break', 'continue', 'block', 'if', 'all']) for _ in arms] + ['value']
    def body(way, res):
        gives = f"[{res}; 3]" if row else str(res)
        return {'value': gives, 'return': f"return {res} + s", 'break': "break", 'continue': "continue",
                'block': f"{{\n                s += 7\n                {rng.choice(['break', 'continue', f'return {res}'])}\n            }}",
                'if': f"if g > 2 {{ {gives} }} else {{ return {res} - s }}",
                'all': f"if g > 2 {{ continue }} else {{ return {res} - s }}"}[way]
    bodies = [body(w, res) for w, (_, _, res) in zip(ways, arms + [(None, None, default)])]
    lines = [f"fn f{k}(x: {t}, g: i64) -> i64 {{", "    var s: i64 = 0", "    loop turn in 0..3 {", "        defer s += 100", "        let v = match x {"]
    for (subs, guard, _), b in zip(arms, bodies):
        g = f" if g > {guard}" if guard is not None else ""
        lines.append(f"            {' | '.join(text(s) for s in subs)}{g} => {b}")
    lines += [f"            _ => {bodies[-1]}", "        }", f"        s += {'v[1] + v[2]' if row else 'v'} + turn", "    }", f"    return s + {after}", "}"]

    def oracle(x, g):
        at = next((i for i, (subs, guard, _) in enumerate(arms) if any(a <= x <= b for _, a, b in subs) and (guard is None or g > guard)), len(arms))
        way, text_, res = ways[at], bodies[at], arms[at][2] if at < len(arms) else default
        s = 0
        for turn in range(3):
            if way == 'if':
                way_now = 'value' if g > 2 else 'less'
            elif way == 'all':
                way_now = 'continue' if g > 2 else 'less'
            elif way == 'block':
                s += 7
                way_now = 'break' if 'break' in text_ else 'continue' if 'continue' in text_ else 'plain'
            else:
                way_now = way
            if way_now == 'less':
                return res - s
            if way_now == 'plain':
                return res
            if way_now == 'return':
                return res + s
            if way_now == 'value':
                s += (2 * res if row else res) + turn
            s += 100
            if way_now == 'break':
                break
        return s + after
    return t, "\n".join(lines), tried[0], tried[1], oracle

def gen(rng):
    fns, mains, expect, globals_ = [], [], [], []
    for k in range(rng.randint(1, 6)):
        t, src, vals, gs, oracle = gen_fn(rng, k)
        fns.append(src)
        n = len(vals)
        globals_.append(f"var X{k}: [{n}]i64 = [{', '.join(str(i64(v)) for v in vals)}]")
        globals_.append(f"var G{k}: [{n}]i64 = [{', '.join(map(str, gs))}]")
        mains.append(f"    loop i in 0..{n} {{ io.println_i64(f{k}(X{k}[i] as {t}, G{k}[i])) }}")
        expect += [oracle(v, g) for v, g in zip(vals, gs)]
        # The first four again, worked out when compiling.
        for v, g in list(zip(vals, gs))[:4]:
            mains.append(f'    io.println_i64($f{k}(({i64(v)}) as {t}, {g}))')
            expect.append(oracle(v, g))
    src = "use std.io\n\n" + "\n".join(globals_) + "\n\n" + "\n\n".join(fns) + "\n\nfn main() {\n" + "\n".join(mains) + "\n}\n"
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
    ap.add_argument('--seed', type=int, default=5003)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('p', a.strata, a.out, a.count, a.seed, lambda rng, it: gen(rng), compare, debug_every=0) else 0)


if __name__ == '__main__':
    main()
