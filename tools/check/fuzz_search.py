"""Differential fuzzer for loops that look for something in memory (`src/opened.rs`): left by `break` or `return` or by
their question, with a step of one or more; what a turn worked out, and what was carried from turn to turn, read after; items
written on the way; counts from anywhere to anywhere, the ends of `i64` among them. Checked against Python."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

TYPES = {'u8': (8, False), 'i16': (16, True), 'i32': (32, True), 'u32': (32, False), 'i64': (64, True)}
ITEMS = 64
MOST = 200  # turns: a call that takes more is not made
HIGH = (1 << 63) - 1


def wrap(v, size=64, signed=True):
    v &= (1 << size) - 1
    return v - (1 << size) if signed and v >> (size - 1) else v


class Look:
    def __init__(self, r, k):
        self.r, self.k = r, k
        self.t = r.choice([*TYPES])
        self.step = r.choice([1, 1, 1, 2, 3, 8])
        self.ahead = r.choice([0, 0, 0, 1, self.step, 8])
        self.op = r.choice(['<', '<', '<='])
        self.ranged = self.step == 1 and self.ahead == 0 and self.op == '<' and r.random() < 0.4
        self.inside = r.random() < 0.3 and not self.ranged  # the question is part of the loop's
        self.found = r.choice(['x == what', 'x != what', 'x > what', '((x ^ what) & 3) == 0', 'x == y', 'x != y'])
        self.returns = r.random() < 0.4 and not self.inside
        self.before = r.random() < 0.3 and not self.inside  # carried before it may leave
        self.carried = r.random() < 0.5
        self.writes = r.random() < 0.25
        self.reads_after = r.random() < 0.5 and not self.inside
        self.close = r.random() < 0.3  # the item before as well

    def text(self):
        t = self.t
        at = 'i & 63'
        x, y = f'p[{at}]', f'q[(i +% {1 if self.close else 0}) & 63]'
        ask = f'i +% {self.ahead} {self.op} n' if self.ahead else f'i {self.op} n'
        out = [f'fn look{self.k}(p: ^{t}, q: ^{t}, start: i64, n: i64, what: {t}) -> i64 {{', '    var seen: i64 = 3', '    var kept: i64 = 5']
        if not self.ranged:
            out.append('    var i = start')
        carry = '        seen = seen *% 5 +% (x as i64)'
        if self.inside:
            found = self.found.replace('what', 'WHAT').replace('x', x).replace('y', y).replace('WHAT', 'what')
            out.append(f'    loop {ask} && !({found}) {{')
            out += [f'        let x = {x}'] if self.carried else []
        else:
            out.append('    loop i in start..n {' if self.ranged else f'    loop {ask} {{')
            out += [f'        let x = {x}', f'        let y = {y}']
            out += [carry] if self.carried and self.before else []
            leave = ('kept = (x as i64) *% 7 +% i  ' if self.reads_after else 'kept = i  ' if self.ranged else '') + ('return seen +% kept *% 3 +% i' if self.returns else 'break')
            out.append(f'        if {self.found} {{ {leave} }}')
        out += [carry] if self.carried and not (self.before and not self.inside) else []
        out += [f'        q[{at}] = what'] if self.writes else []
        out += [] if self.ranged else [f'        i = i +% {self.step}']
        out += ['    }', f'    return seen *% 31 +% kept *% 7{"" if self.ranged else " +% i"}', '}', f'var f{self.k}: fn(^{t}, ^{t}, i64, i64, {t}) -> i64 = look{self.k}']
        return out

    def run(self, p, q, start, n, what):
        """What it gives, or none if it takes too many turns."""
        seen, kept, i = 3, 5, start
        for _ in range(MOST):
            asked = wrap(i + self.ahead)
            if not (asked < n if self.op == '<' else asked <= n):
                break
            x, y = p[i & 63], q[(i + (1 if self.close else 0)) & 63]
            if self.carried and self.before:
                seen = wrap(seen * 5 + x)
            if {'x == what': x == what, 'x != what': x != what, 'x > what': x > what, '((x ^ what) & 3) == 0': (x ^ what) & 3 == 0, 'x == y': x == y, 'x != y': x != y}[self.found]:
                kept = wrap(x * 7 + i) if self.reads_after else i if self.ranged else kept
                if self.returns:
                    return wrap(seen + kept * 3 + i)
                break
            if self.carried and not self.before:
                seen = wrap(seen * 5 + x)
            if self.writes:
                q[i & 63] = what
            i = wrap(i + self.step)
        else:
            return None
        return wrap(seen * 31 + kept * 7 + (0 if self.ranged else i))


def program(r, _):
    out, main, want = [], [], []
    for k in range(r.randint(3, 6)):
        f = Look(r, k)
        size, signed = TYPES[f.t]
        # Mostly alike, so that a loop goes on for some turns.
        few = [wrap(v, size, signed) for v in r.sample([0, 1, 2, 3, 7, -1, 100, 130], 2)]
        p = [few[r.random() < 0.06] for _ in range(ITEMS)]
        q = [v if r.random() < 0.95 else few[0] for v in p] if r.random() < 0.6 else [few[r.random() < 0.9] for _ in range(ITEMS)]
        out += f.text() + [f'var p{k}: [{ITEMS}]{f.t} = [{", ".join(map(str, p))}]', f'var q{k}: [{ITEMS}]{f.t} = [{", ".join(map(str, q))}]']
        for _ in range(12):
            start = r.choice([0, 0, 0, 1, 5, -3, -70, r.randint(-20, 60), HIGH - r.randint(0, 20), -HIGH - 1 + r.randint(0, 5)])
            n = r.choice([start + r.randint(0, 20), start + r.randint(0, 80), start - 1, 64, r.randint(0, 70), HIGH, HIGH - r.randint(0, 9), -HIGH - 1 + r.randint(0, 9)])
            n = max(-HIGH - 1, min(HIGH, n))
            what = r.choice(few)
            p2, q2 = list(p), list(q)
            got = f.run(p2, q2, start, n, what)
            if got is None:
                continue
            q = q2
            number = lambda v: '(-0x7FFFFFFFFFFFFFFF - 1)' if v == -HIGH - 1 else str(v)
            main.append(f'    io.println_i64(f{k}(^p{k}[0], ^q{k}[0], {number(start)}, {number(n)}, {what}))')
            want.append(got)
        main.append(f'    io.println_i64(sum{k}())')
        out.append(f'fn sum{k}() -> i64 {{\n    var h: i64 = 0\n    loop x in q{k}[..] {{ h = h *% 3 +% (x as i64) }}\n    return h\n}}')
        h = 0
        for x in q:
            h = wrap(h * 3 + x)
        want.append(h)
    return 'use std.io\n\n' + '\n'.join(out) + '\n\nfn main() {\n' + '\n'.join(main) + '\n}\n', want


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300)
    ap.add_argument('--seed', type=int, default=9001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    sys.exit(1 if fuzz('s', a.strata, a.out, a.count, a.seed, program, compare_lines, debug_every=10) else 0)


if __name__ == '__main__':
    main()
