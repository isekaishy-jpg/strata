"""Differential fuzzer for `match` lowering: random matches, results checked against a Python oracle."""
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
    form = rng.choice(['ret', 'assign', 'expr'])
    if form == 'expr':
        has_default = True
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

    # Values: every bound and its neighbours, the type's ends, and some at random.
    vals = {lo, hi, lo + 1, hi - 1, 0, 1, -1}
    for subs, _, _ in arms:
        for _, a, b in subs:
            vals |= {a - 1, a, a + 1, b - 1, b, b + 1}
    vals |= {val() for _ in range(10)}
    vals = sorted({wrap(v, t) for v in vals})
    if len(vals) > 120:
        vals = rng.sample(vals, 120)
    gs = [rng.randint(-3, 7) for _ in vals]
    return t, "\n".join(lines), vals, gs, oracle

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
