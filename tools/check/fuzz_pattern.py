"""Differential fuzzer for patterns (M415): types of any shape made of numbers, `bool`s, text, choices,
optionals, results, tuples, records, arrays, slices and pointers, and a `match` on each with random
patterns, names, alternatives, constants, names in backticks, rests and guards. The answer comes from
Python, which tries the arms in order on every value there is, a number standing for all those no
pattern tells apart. So it knows too which arms no value reaches and which values no arm takes: those
programs must be refused, and for that reason. Each `match` runs in the program and, through `$`, when
compiling."""
import argparse
import itertools
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import build_and_run, compare_lines  # noqa: E402

# The spans a `u8` pattern is made of, and one number from each stretch none of them divides.
SPANS = [(0, 0), (1, 1), (5, 5), (1, 5), (0, 127), (6, 127), (128, 255), (6, 255), (0, 255), (2, 4)]
NUMBERS = [0, 1, 3, 5, 90, 200]
# Every text of up to four letters, for a pattern looks at no more than two at each end; and some with a
# letter no pattern has.
TEXTS = [''.join(s) for n in range(5) for s in itertools.product('ab', repeat=n)] \
    + ['c'] + [x for s in itertools.product('ab', repeat=2) for x in (s[0] + 'c', 'c' + s[0], 'c' + ''.join(s), ''.join(s) + 'c', s[0] + 'c' + s[1])]
# The most items of a slice a pattern names, by what they are. A slice is as long as two such patterns, one from
# the front and one from the back, and no longer: from there on they look at different items (BUG 899).
MOST = {'bool': 3, 'int': 2, 'text': 1}
CONSTANTS = {'Five': 5, 'One': 1}
LOWER = {'five_too': 5}


class Types:
    def __init__(self, r):
        self.r, self.declared, self.count = r, [], 0

    def name(self, stem):
        self.count += 1
        return f'{stem}{self.count}'

    def make(self, depth):
        r = self.r
        kind = r.choice(['int', 'int', 'bool', 'text'] if depth == 0 else ['choice'] * 4 + ['optional', 'result', 'tuple', 'record', 'array', 'slice', 'pointer', 'text'])
        if kind == 'int':
            return ('int', 'u8')
        if kind == 'bool':
            return ('bool', 'bool')
        if kind == 'text':
            return ('text', 'str')
        inner = lambda: self.make(r.randint(0, depth - 1))  # noqa: E731
        if kind == 'optional':
            t = inner()
            while t[0] in ('optional', 'result'):
                t = inner()
            return ('optional', '?' + t[1], t)
        if kind == 'result':
            a, b = inner(), self.make(0)
            while a[0] in ('optional', 'pointer', 'result'):
                a = inner()
            name = self.name('R')
            self.declared.append(f'type {name} = {{ r: {a[1]} ! {b[1]} }}')
            return ('result', f'{a[1]} ! {b[1]}', a, b, name)
        if kind == 'choice':
            name, variants = self.name('C'), [[inner() for _ in range(r.choice([0, 1, 1, 2]))] for _ in range(r.randint(1, 4))]
            variants = [[t for t in v if t[0] != 'result'] for v in variants]
            self.declared.append(f'type {name} =' + ''.join(f' | V{i}' + (f'({", ".join(t[1] for t in v)})' if v else '') for i, v in enumerate(variants)))
            return ('choice', name, variants)
        t = inner()
        while t[0] == 'result':
            t = inner()
        if kind == 'pointer':
            while t[0] in ('pointer', 'optional', 'result'):
                t = inner()
            return ('pointer', '*' + t[1], t)
        if kind == 'array':
            n = r.randint(1, 3)
            return ('array', f'[{n}]{t[1]}', t, n)
        if kind == 'slice':
            t = self.make(0)
            return ('slice', f'[]{t[1]}', t)
        parts = [t, self.make(0)] + ([self.make(0)] if r.random() < 0.3 else [])
        r.shuffle(parts)
        if kind == 'tuple':
            return ('tuple', '(' + ', '.join(p[1] for p in parts) + ')', parts)
        name = self.name('S')
        self.declared.append(f'type {name} = {{ ' + ', '.join(f'f{i}: {p[1]}' for i, p in enumerate(parts)) + ' }')
        return ('record', name, parts)


def domain(t):
    """Every value of type `t` that some pattern could tell from the others."""
    kind = t[0]
    if kind == 'int':
        return NUMBERS
    if kind == 'bool':
        return [False, True]
    if kind == 'text':
        return TEXTS
    if kind == 'optional':
        return [None] + [('some', v) for v in domain(t[2])]
    if kind == 'result':
        return [('ok', v) for v in domain(t[2])] + [('err', v) for v in domain(t[3])]
    if kind == 'pointer':
        return domain(t[2])
    if kind == 'choice':
        return [(i,) + vs for i, v in enumerate(t[2]) for vs in itertools.product(*map(domain, v))]
    if kind == 'array':
        return list(itertools.product(domain(t[2]), repeat=t[3]))
    if kind == 'slice':
        return [vs for n in range(2 * MOST[t[2][0]] + 1) for vs in itertools.product(domain(t[2]), repeat=n)]
    return list(itertools.product(*map(domain, t[2])))


def size(t):
    """How many values `domain` gives, without making them."""
    kind = t[0]
    if kind in ('int', 'bool', 'text'):
        return len(domain(t))
    if kind == 'optional':
        return 1 + size(t[2])
    if kind == 'result':
        return size(t[2]) + size(t[3])
    if kind == 'pointer':
        return size(t[2])
    n = 0
    if kind == 'choice':
        for v in t[2]:
            m = 1
            for x in v:
                m *= size(x)
            n += m
        return n
    if kind == 'array':
        return size(t[2]) ** t[3]
    if kind == 'slice':
        return sum(size(t[2]) ** k for k in range(2 * MOST[t[2][0]] + 1))
    n = 1
    for x in t[2]:
        n *= size(x)
    return n


class Patterns:
    """Patterns for one arm: each is `(source, test)`, `test(value, given)` giving what is bound, a list
    of `(name, number)`, or None where it does not match."""

    def __init__(self, r, crowded=False):
        self.r, self.names, self.compares, self.used, self.crowded = r, 0, False, [], crowded

    def bind(self, t, top=False):
        """A name for a part, and what of it the arm adds to its answer."""
        kind = t[0]
        self.names += 1
        name = f'x{self.names}'
        view = self.r.random() < 0.15 and kind in ('int', 'bool')
        read = f'{name}.*' if view else name
        if kind == 'int':
            self.used.append((name, f'({read} as i64)'))
            return ('&' if view else '') + name, lambda v, g: [(name, v)]
        if kind == 'bool':
            self.used.append((name, f'({read} as i64)'))
            return ('&' if view else '') + name, lambda v, g: [(name, int(v))]
        if kind in ('text', 'slice'):
            self.used.append((name, f'{name}.len'))
            return name, lambda v, g: [(name, len(v))]
        # A failure with a name has to be used; `_` takes one without a word.
        return '_' if kind == 'result' else '_' + name, lambda v, g: []

    def span(self):
        a, b = self.r.choice(SPANS)
        if a == b:
            names = [n for n, v in CONSTANTS.items() if v == a] + [f'`{n}`' for n, v in LOWER.items() if v == a]
            return (self.r.choice(names) if names and self.r.random() < 0.6 else str(a)), a, b
        return f'{a}..={b}', a, b

    def make(self, t, depth=0, names=True, top=False, plain=False):
        """A pattern for a `t`; `plain` for one that is neither `_`, a name nor alternatives, which behind a
        `?` or a pointer would be for the whole."""
        r, kind = self.r, t[0]
        roll = 0.89 if plain else r.random()
        if roll < (0.06 if self.crowded and depth else 0.12 + 0.1 * depth):
            return '_', lambda v, g: []
        if roll < 0.24 + 0.14 * depth and names and not (top and kind == 'optional'):
            return self.bind(t)
        if roll > (0.5 if self.crowded and depth < 4 else 0.9) and not plain and kind not in ('slice',):
            parts = [self.make(t, depth + 1, False) for _ in range(r.randint(2, 6) if self.crowded and depth else r.randint(2, 3))]
            text = ' | '.join(p[0] for p in parts)
            return (text if depth == 0 else f'({text})'), first_of([p[1] for p in parts])
        inner = lambda x: self.make(x, depth + 1, names)  # noqa: E731
        if kind == 'int':
            if r.random() < 0.06 and names:
                self.compares = True
                return '`given`', lambda v, g: [] if v == g else None
            text, a, b = self.span()
            return text, lambda v, g: [] if a <= v <= b else None
        if kind == 'bool':
            b = r.random() < 0.5
            return ('true' if b else 'false'), lambda v, g: [] if v == b else None
        if kind == 'text':
            return self.text(names)
        if kind == 'optional':
            if r.random() < 0.3:
                return 'null', lambda v, g: [] if v is None else None
            # `_` and a name alone would be for the whole.
            text, test = self.make(t[2], depth + 1, names, plain=True)
            return text, lambda v, g: None if v is None else test(v[1], g)
        if kind == 'pointer':
            return self.make(t[2], depth + 1, names, plain=True)
        if kind == 'result':
            which = r.randrange(2)
            text, test = inner(t[2 + which])
            word = ['ok', 'err'][which]
            return f'{word}({text})', lambda v, g: test(v[1], g) if v[0] == word else None
        if kind == 'choice':
            tag = r.randrange(len(t[2]))
            parts = [inner(x) for x in t[2][tag]]
            text = f'V{tag}' + (f'({", ".join(p[0] for p in parts)})' if parts else '')
            tests = [p[1] for p in parts]
            return (f'{t[1]}.' if r.random() < 0.2 else '') + text, lambda v, g: all_of(tests, v[1:], g) if v[0] == tag else None
        if kind in ('tuple', 'record'):
            parts = [inner(x) for x in t[2]]
            tests = [p[1] for p in parts]
            if kind == 'tuple':
                return '(' + ', '.join(p[0] for p in parts) + ')', lambda v, g: all_of(tests, v, g)
            some = [i for i in range(len(parts)) if parts[i][0] != '_' or r.random() < 0.5]
            fields = [f'f{i}: {parts[i][0]}' for i in some] + (['..'] if len(some) < len(parts) else [])
            return f'{t[1]} {{ ' + ', '.join(fields) + ' }', lambda v, g: all_of(tests, v, g)
        return self.items(t, inner, names)

    def items(self, t, inner, names):
        r = self.r
        array = t[0] == 'array'
        most = t[3] if array else MOST[t[2][0]]
        n = most if array and r.random() < 0.7 else r.randint(0, most)
        rest = n < most if array else r.random() < 0.5
        items = [inner(t[2]) for _ in range(n)]
        front = r.randint(0, n) if rest else n
        written = [p[0] for p in items]
        name = None
        if rest:
            mark = '..'
            if names and not array and r.random() < 0.5:
                self.names += 1
                name = f'x{self.names}'
                self.used.append((name, f'{name}.len'))
                mark += name
            written.insert(front, mark)
        tests = [p[1] for p in items]

        def test(v, g):
            if len(v) < n or (not rest and len(v) != n):
                return None
            got = all_of(tests, list(v[:front]) + list(v[len(v) - (n - front):]), g)
            return got if got is None or name is None else got + [(name, len(v) - n)]
        return '[' + ', '.join(written) + ']', test

    def text(self, names):
        r = self.r
        roll = r.random()
        if roll < 0.5:
            s = r.choice(TEXTS[:8])
            return f'"{s}"', lambda v, g: [] if v == s else None
        if roll < 0.6:
            a, more = r.choice('ab'), r.random() < 0.5
            return f"['{a}'" + (', ..]' if more else ']'), lambda v, g: [] if v[:1] == a and (more or len(v) == 1) else None
        s, ends = r.choice(['a', 'b', 'ab', 'ba']), r.random() < 0.4
        name = None
        if names and r.random() < 0.6:
            self.names += 1
            name = f'x{self.names}'
            self.used.append((name, f'{name}.len'))
        mark = '..' + (name or '')

        def test(v, g):
            if not (v.endswith(s) if ends else v.startswith(s)):
                return None
            return [] if name is None else [(name, len(v) - len(s))]
        return (f'{mark} "{s}"' if ends else f'"{s}" {mark}'), test


def first_of(tests):
    def test(v, g):
        return next((got for got in (t(v, g) for t in tests) if got is not None), None)
    test.each = [one for t in tests for one in getattr(t, 'each', [t])]
    return test


def all_of(tests, values, g):
    out = []
    for t, v in zip(tests, values):
        got = t(v, g)
        if got is None:
            return None
        out += got
    return out


class Values:
    """Values written as source, with a local for each that must have an address."""

    def __init__(self):
        self.lines, self.count = [], 0

    def local(self, t, text, word='let'):
        self.count += 1
        self.lines.append(f'    {word} v{self.count}: {t} = {text}')
        return f'v{self.count}'

    def text(self, t, v):
        kind = t[0]
        if kind == 'int':
            return str(v)
        if kind == 'bool':
            return 'true' if v else 'false'
        if kind == 'text':
            return f'"{v}"'
        if kind == 'optional':
            return 'null' if v is None else self.text(t[2], v[1])
        if kind == 'result':
            return f'{v[0]}({self.text(t[2] if v[0] == "ok" else t[3], v[1])})'
        if kind == 'pointer':
            return '&' + self.local(t[2][1], self.text(t[2], v), 'var')
        if kind == 'choice':
            parts = [self.text(x, y) for x, y in zip(t[2][v[0]], v[1:])]
            return f'{t[1]}.V{v[0]}' + (f'({", ".join(parts)})' if parts else '')
        if kind == 'tuple':
            return '(' + ', '.join(self.text(x, y) for x, y in zip(t[2], v)) + ')'
        if kind == 'record':
            return f'{t[1]} {{ ' + ', '.join(f'f{i}: {self.text(x, y)}' for i, (x, y) in enumerate(zip(t[2], v))) + ' }'
        items = [self.text(t[2], x) for x in v]
        if kind == 'array':
            return '[' + ', '.join(items) + ']'
        if not items:
            zero = {'int': '0', 'bool': 'false', 'text': '""'}[t[2][0]]
            return self.local(f'[1]{t[2][1]}', f'[{zero}]') + '[0..0]'
        return self.local(f'[{len(items)}]{t[2][1]}', '[' + ', '.join(items) + ']') + '[..]'


def arms_for(r, t, values):
    """Arms for a `match` on a `t`, and what is wrong with them: None, 'arm' or 'values'."""
    arms, left, wrong = [], list(values), None
    # Alternatives inside one another, of which there are soon more than are written out one by one (BUG 785).
    crowded = r.random() < 0.25
    for k in range(r.randint(1, 7)):
        p = Patterns(r, crowded)
        text, test = p.make(t, top=True)
        used = [u for u in p.used if u[0] in text]
        guard = None
        numbers = [u for u in used if u[1].startswith('(')]
        if numbers and r.random() < 0.2:
            u = r.choice(numbers)
            guard = (u[0], u[1])
        # Each alternative must be of use, and what one takes is not left for the next.
        for one in getattr(test, 'each', [test]):
            loose = lambda v, one=one: any(one(v, g) is not None for g in (NUMBERS if p.compares else [0]))  # noqa: E731
            taken = [v for v in left if loose(v)]
            if not taken and all(one(v, 0) is not None for v in values):
                return arms_for(r, t, values)  # `_` with nothing left to take is let be.
            if not taken:
                wrong = wrong or 'arm'
            if guard is None and not p.compares:
                gone = set(map(repr, taken))
                left = [v for v in left if repr(v) not in gone]
        arms.append((text, test, used, guard))
        if wrong:
            break
        if not left:
            break
    if not wrong and left:
        if r.random() < 0.7:
            arms.append(('_', lambda v, g: [], [], None))
        else:
            wrong = 'values'
    # A number alone may be left out of a statement, but this is an expression.
    return arms, wrong


def answer(arms, v, g):
    for k, (_, test, used, guard) in enumerate(arms):
        got = test(v, g)
        if got is None:
            continue
        got = dict(got)
        if guard and not got[guard[0]] > 2:
            continue
        return (k + 1) * 1000 + sum(got[u[0]] * (3 + i) for i, u in enumerate(used))
    raise AssertionError('no arm takes the value')


def function(name, t, arms, deref):
    out = [f'fn {name}(given: u8, whole: {"*" if deref else ""}{t[4] if t[0] == "result" else t[1]}) -> i64 {{', '    var v = whole' + ('.r' if t[0] == 'result' else ''), '    return match v {']
    if t[0] == 'result':
        out[1] = '    var v = whole.r'
    for k, (text, _, used, guard) in enumerate(arms):
        value = ' + '.join([str((k + 1) * 1000)] + [f'{u[1]} * {3 + i}' for i, u in enumerate(used)])
        out.append(f'        {text}' + (f' if {guard[1]} > 2' if guard else '') + f' => {value}')
    return '\n'.join(out + ['    }', '}'])


def pick(r, types):
    while True:
        t = types.make(r.randint(1, 3))
        if t[0] != 'pointer' and size(t) <= 2500:
            return t


def program(r):
    """A program of matches that are all right, or of one that is wrong."""
    types, fns, asks, mains, expect = Types(r), [], [], [], []
    want = 'wrong' if r.random() < 0.4 else None
    while len(fns) < (1 if want else 4):
        t = pick(r, types)
        values = domain(t)
        arms, wrong = arms_for(r, t, values)
        if bool(wrong) != bool(want):
            continue
        want = wrong
        deref = t[0] not in ('optional', 'result', 'slice') and r.random() < 0.3
        name = f'f{len(fns)}'
        fns.append(function(name, t, arms, deref))
        for v in r.sample(values, min(12, len(values))):
            g, w = r.choice(NUMBERS), Values()
            text = w.text(t, v)
            if t[0] == 'result':
                text = f'{t[4]} {{ r: {text} }}'
            whole = w.local(t[4] if t[0] == 'result' else t[1], text, 'var')
            ask = f'ask{len(asks)}'
            asks.append(f'fn {ask}() -> i64 {{\n' + '\n'.join(w.lines) + f'\n    return {name}({g}, {"&" if deref else ""}{whole})\n}}')
            mains += [f'    io.println_i64({ask}())', f'    io.println_i64(${ask}())']
            if not wrong:
                expect += [answer(arms, v, g)] * 2
    constants = [f'let {n}: u8 = {v}' for n, v in {**CONSTANTS, **LOWER}.items()]
    src = 'use std.io\n\n' + '\n'.join(constants + types.declared) + '\n\n' + '\n\n'.join(fns + asks) + '\n\nup fn main() {\n' + '\n'.join(mains) + '\n}\n'
    return src, expect, want


REASONS = {'arm': ('unreachable match arm', 'duplicate match arm'),
           'values': ('non-exhaustive', 'needs an arm for', 'has no arm for', 'leaves out values', 'requires a wildcard')}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=400)
    ap.add_argument('--seed', type=int, default=9001)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    rng, failures = random.Random(a.seed), 0
    for it in range(a.count):
        src, expect, want = program(rng)
        bad = None
        for debug in ([False] if want or it % 3 else [True, False]):
            error, stdout, rc, stderr = build_and_run(a.strata, src, debug)
            if want:
                bad = None if error and any(x in error for x in REASONS[want]) else f'to be refused for its {want}: {error or "accepted"}'
            else:
                bad = error or compare_lines(stdout, rc, stderr, expect)
            if bad:
                break
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'pattern{it}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(src)
            print(f'pattern{it}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
