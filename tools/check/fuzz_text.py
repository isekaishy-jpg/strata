"""Differential fuzzer for text: `str` in names, records, choices, optionals, results, arrays, tuples
and maps, compared, cut, matched by literals, by how it begins and ends and by its bytes, searched,
split, joined and formatted; run, and worked out when compiling, by a Python interpreter as the oracle."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import compare_lines, fuzz  # noqa: E402

# Few letters, so that one text begins, ends or holds another often. The long ones are past the
# sixteen bytes a comparison is written out for.
WORDS = [b'', b'a', b'b', b'ab', b'ba', b'aa', b'a b', b' ab ', b'abab', b'ab:ba', b'a:b:ab', b'::', b':', b'AB', b'aB1', b'12', b'-7', b'\xc3\xa9', b'\xff\x00a', b'a\nb', b'"a"', b'{}',
         b'abababab', b'ababababab', b'abababababababab', b'ababababababababa', b'abababababababab:abababababababab', b'aaaaaaaaaaaaaaaaaaaaaaab', b'aaaaaaaaaaaaaaaaaaaaaaaa']
SPACE = b' \t\r\n\x0b\x0c'


def wrap(v):
    v &= (1 << 64) - 1
    return v - (1 << 64) if v >> 63 else v


def literal(b):
    out = ''
    for c in b:
        out += {10: '\\n', 34: '\\"', 92: '\\\\', 0: '\\0'}.get(c) or (chr(c) if 32 <= c < 127 else f'\\x{c:02X}')
    return f'"{out}"'


def cut(s, i, j):
    i = max(0, min(i, len(s)))
    return s[i:max(i, min(j, len(s)))]


def digest(v):
    """What `digest_*` of the program gives for a value of any of the types."""
    if isinstance(v, bytes):
        h = len(v)
        for c in v:
            h = wrap(h * 31 + c)
        return h
    if isinstance(v, bool):
        return int(v)
    if isinstance(v, int):
        return v
    if v is None:
        return -1
    if v[0] == 'some':
        return wrap(digest(v[1]) + 1000)
    if v[0] == 'rec':
        return wrap(digest(v[1]) * 7 + v[2] * 3 + digest(v[3]))
    if v[0] == 'ok':
        return digest(v[1])
    if v[0] == 'err':
        return wrap(v[1] - 5000)
    if v[0] == 'End':
        return 77
    if v[0] == 'Word':
        return wrap(digest(v[1]) + 1)
    if v[0] == 'Num':
        return wrap(v[1] + 2)
    if v[0] == 'Pair':
        return wrap(digest(v[1]) * 5 + digest(v[2]) + 3)
    if v[0] == 'two':
        return wrap(digest(v[1]) * 11 + digest(v[2]))
    raise ValueError(v)


HEAD = '''use std.io
use std.str
use std.fmt
use std.mem
use std.map

type Rec = { name: str, n: i64, tag: ?str }
type Token =
    | Word(str)
    | Num(i64)
    | Pair(str, str)
    | End

fn cut(s: str, a: i64, b: i64) -> str {
    let from = if a < 0 { 0 } else if a > s.len { s.len } else { a }
    let to = if b < from { from } else if b > s.len { s.len } else { b }
    return s[from..to]
}

fn at(s: str, i: i64) -> i64 {
    if i < 0 || i >= s.len { return -1 }
    return s[i] as i64
}

fn some(s: str) -> ?str { return s }
fn none() -> ?str { return null }

fn or_less(x: ?i64) -> i64 {
    return match x { null => -1, v => v }
}

fn digest_s(s: str) -> i64 {
    var h = s.len
    loop c in ^s[..] { h = h *% 31 +% c as i64 }
    return h
}

fn digest_o(o: ?str) -> i64 {
    return match o { null => -1, s => digest_s(s) +% 1000 }
}

fn digest_r(r: Rec) -> i64 {
    return digest_s(r.name) *% 7 +% r.n *% 3 +% digest_o(r.tag)
}

fn digest_t(t: Token) -> i64 {
    return match t {
        Word(s) => digest_s(s) +% 1
        Num(n) => n +% 2
        Pair(a, b) => digest_s(a) *% 5 +% digest_s(b) +% 3
        End => 77
    }
}

fn digest_p(p: (str, str)) -> i64 {
    let (a, b) = p
    return digest_s(a) *% 11 +% digest_s(b)
}

fn digest_e(e: str ! i64) -> i64 {
    return match e { ok(s) => digest_s(s), err(n) => n -% 5000 }
}

'''

TYPES = {'s': 'str', 'i': 'i64', 'b': 'bool', 'o': '?str', 'r': 'Rec', 't': 'Token', 'p': '(str, str)', 'e': 'str ! i64'}


class Left(Exception):
    def __init__(self, value):
        self.value = value


class Body:
    """A function's body: each part is made as the text of the program and a Python function of the names' values."""

    def __init__(self, rng, funcs, pure):
        self.r, self.funcs, self.pure, self.n, self.vars, self.ret, self.loops = rng, funcs, pure, 0, [], None, 0

    def name(self, kind, mut=False):
        self.n += 1
        return f'v{self.n}', kind, mut

    def pick(self, kind):
        have = [v for v in self.vars if v[1] == kind]
        return self.r.choice(have)[0] if have else None

    def word(self):
        w = self.r.choice(WORDS)
        return literal(w), w

    # Expressions: (text, value of the names). `d` is how deep they may still go.
    def expr(self, k, d):
        return getattr(self, 'x_' + k)(d)

    def common(self, k, d):
        """What gives a value of any kind."""
        r = self.r
        c = r.randrange(5)
        if c < 2 or d <= 0:
            v = self.pick(k)
            return (v, lambda env: env[v]) if v else None
        if c == 2:
            q, (a, fa), (b, fb) = self.expr('b', d - 1), self.expr(k, d - 1), self.expr(k, d - 1)
            return f'(if {q[0]} {{ {a} }} else {{ {b} }})', lambda env: fa(env) if q[1](env) else fb(env)
        if c == 3:
            fs = [f for f in self.funcs if f.kind == k]
            if fs and self.loops < 2:
                f = r.choice(fs)
                args = [self.expr(p, d - 1) for _, p in f.params]
                return (f'{f.name}({", ".join(([] if self.pure else ["al"]) + [a[0] for a in args])})', lambda env: f.call([a[1](env) for a in args]))
        return self.match(k, d - 1)

    def match(self, k, d):
        r = self.r
        keep = len(self.vars)
        c = r.random()
        if c < .15:
            (o, fo), n = self.expr('o', d), self.name('s')
            a, fa = self.expr(k, d)
            self.vars.append(n)
            b, fb = self.expr(k, d)
            del self.vars[keep:]
            return f'(match {o} {{ null => {a}, {n[0]} => {b} }})', lambda env: fa(env) if (v := fo(env)) is None else fb({**env, n[0]: v[1]})
        if c < .3:
            t, ft = self.expr('t', d)
            w, _ = self.word()
            want = _
            n = [self.name(x) for x in 'sisss']
            parts = []
            for names in ([], [n[0]], [n[1]], [n[2], n[3]], [n[4]]):
                self.vars += names
                parts.append(self.expr(k, d))
                del self.vars[keep:]

            def go(env):
                v = ft(env)
                if v == ('Word', want):
                    return parts[0][1](env)
                if v[0] == 'Word':
                    return parts[1][1]({**env, n[0][0]: v[1]})
                if v[0] == 'Num':
                    return parts[2][1]({**env, n[1][0]: v[1]})
                if v[0] == 'Pair' and v[2] == want:
                    return parts[4][1]({**env, n[4][0]: v[1]})
                if v[0] == 'Pair':
                    return parts[3][1]({**env, n[2][0]: v[1], n[3][0]: v[2]})
                return parts[0][1](env)
            return (f'(match {t} {{ Word({w}) => {parts[0][0]}, Word({n[0][0]}) => {parts[1][0]}, Num({n[1][0]}) => {parts[2][0]}, Pair({n[4][0]}, {w}) => {parts[4][0]}, '
                    f'Pair({n[2][0]}, {n[3][0]}) => {parts[3][0]}, End => {parts[0][0]} }})', go)
        if c < .4:
            e, fe = self.expr('e', d)
            n, m = self.name('s'), self.name('i')
            self.vars.append(n)
            a, fa = self.expr(k, d)
            self.vars[keep:] = [m]
            b, fb = self.expr(k, d)
            del self.vars[keep:]
            return f'(match {e} {{ ok({n[0]}) => {a}, err({m[0]}) => {b} }})', lambda env: fa({**env, n[0]: v[1]}) if (v := fe(env))[0] == 'ok' else fb({**env, m[0]: v[1]})
        s, fs = self.expr('s', d)
        arms, seen = [], []

        def settled(how, w):
            """Whether an arm above takes all that this one would."""
            return any((h == 'is' and how == 'is' and w == x) or (h == 'start' and how != 'end' and w.startswith(x)) or (h == 'end' and how != 'start' and w.endswith(x)) for h, x in seen)

        for _ in range(r.choice([1, 2, 3, 3, 4, 6, 9])):
            how = r.randrange(9)
            word = r.choice(WORDS)
            n = self.name('s')
            names = []
            if how < 4:
                some = [w for w in dict.fromkeys([word] + r.sample(WORDS, r.choice([0, 0, 1, 2]))) if not settled('is', w)]
                if not some:
                    continue
                what = [('is', w) for w in some]
                pat, bind = ' | '.join(map(literal, some)), lambda v, some=tuple(some): {} if v in some else None
            elif how < 6 and word and not settled('start', word):
                what, names = [('start', word)], [n]
                pat, bind = f'{literal(word)} ..{n[0]}', lambda v, w=word, n=n: {n[0]: v[len(w):]} if v.startswith(w) else None
            elif how == 6 and word and not settled('end', word):
                what, names = [('end', word)], [n]
                pat, bind = f'..{n[0]} {literal(word)}', lambda v, w=word, n=n: {n[0]: v[:len(v) - len(w)]} if v.endswith(w) else None
            elif how == 7 and not settled('start', ch := bytes([r.choice(b'ab:1')])):
                what, names = [('start', ch)], [n]
                pat, bind = f"['{ch.decode()}', ..{n[0]}]", lambda v, ch=ch, n=n: {n[0]: v[1:]} if v[:1] == ch else None
            elif own := self.pick('s'):
                what = []
                pat, bind = f'`{own}`', lambda v, own=own: ('own', own)
            else:
                continue
            guard = None
            self.vars += names
            if how >= 4 and r.random() < .25:
                guard = self.expr('b', d - 1)
            else:
                seen += what
            body = self.expr(k, d - 1)
            del self.vars[keep:]
            arms.append((pat, bind, guard, body))
        rest = self.expr(k, d - 1)

        def run(env):
            v = fs(env)
            for _, bind, guard, body in arms:
                got = bind(v)
                if isinstance(got, tuple):
                    got = {} if env[got[1]] == v else None
                if got is None:
                    continue
                here = {**env, **got}
                if guard and not guard[1](here):
                    continue
                return body[1](here)
            return rest[1](env)
        text = ', '.join(f'{p}{" if " + g[0] if g else ""} => {b[0]}' for p, _, g, b in arms)
        return f'(match {s} {{ {text + ", " if text else ""}_ => {rest[0]} }})', run

    def x_s(self, d):
        r = self.r
        got = self.common('s', d) if r.random() < .5 else None
        if got:
            return got
        if d <= 0 or r.random() < .25:
            w, v = self.word()
            return w, lambda env: v
        c = r.randrange(13 if self.pure else 18)
        s, f = self.expr('s', d - 1)
        if c < 2:
            (i, fi), (j, fj) = self.expr('i', d - 2), self.expr('i', d - 2)
            return f'cut({s}, {i}, {j})', lambda env: cut(f(env), fi(env), fj(env))
        if c == 2:
            v = self.pick('s')
            if v:
                return f'{v}[{v}.len / 2..]', lambda env: env[v][len(env[v]) // 2:]
        if c == 3:
            v = self.pick('s')
            if v:
                return f'{v}[..{v}.len / 2]', lambda env: env[v][:len(env[v]) // 2]
        if c == 4:
            return f'str.trim({s})', lambda env: f(env).strip(SPACE)
        if c == 5:
            v, fv = self.expr('r', d - 1)
            return f'{v}.name', lambda env: fv(env)[1]
        if c == 6:
            o, fo = self.expr('o', d - 1)
            return f'(match {o} {{ null => {s}, w => w }})', lambda env: f(env) if (v := fo(env)) is None else v[1]
        if c == 7:
            e, fe = self.expr('e', d - 1)
            return f'({e} catch {s})', lambda env: v[1] if (v := fe(env))[0] == 'ok' else f(env)
        if c == 8:
            row = [self.expr('s', d - 2) for _ in range(4)]
            i, fi = self.expr('i', d - 1)
            return f'[{", ".join(x[0] for x in row)}][{i} & 3]', lambda env: [x[1](env) for x in row][fi(env) & 3]
        if c == 9:
            i, fi = self.expr('i', d - 1)
            return f'WORDS[{i} & 7]', lambda env: self.table[fi(env) & 7]
        if c == 10:
            p, fp = self.expr('p', d - 1)
            n = r.randrange(2)
            return f'{p}.{n}', lambda env: fp(env)[1 + n]
        if c < 13:
            w, v = self.word()
            return w, lambda env: v
        t, ft = self.expr('s', d - 1)
        if c == 13:
            i, fi = self.expr('i', d - 1)
            return f'fmt.format(al, "{{}}/{{}}:{{}}", {s}, {i}, {t})', lambda env: f(env) + b'/' + str(fi(env)).encode() + b':' + ft(env)
        if c == 14:
            return f'fmt.format(al, "{{}}{{}}", {s}, {t})', lambda env: f(env) + ft(env)
        if c == 15:
            u, fu = self.expr('s', d - 2)
            w, want = literal(x := r.choice(WORDS[1:9])), x
            return f'str.replace(cut({s}, 0, 40), {w}, cut({u}, 0, 9), al)', lambda env: cut(f(env), 0, 40).replace(want, cut(fu(env), 0, 9))
        if c == 16:
            return f'str.to_upper({s}, al)', lambda env: bytes(x - 32 if 97 <= x <= 122 else x for x in f(env))
        parts = [self.expr('s', d - 2) for _ in range(r.randint(1, 3))]
        return f'str.join([{", ".join(x[0] for x in parts)}][..], cut({t}, 0, 3), al)', lambda env: (lambda p, q: cut(q, 0, 3).join(p))([x[1](env) for x in parts], ft(env))

    def x_i(self, d):
        r = self.r
        got = self.common('i', d) if r.random() < .5 else None
        if got:
            return got
        c = r.randrange(12)
        if d <= 0 or c < 2:
            v = r.randint(-3, 20)
            return f'({v})' if v < 0 else str(v), lambda env: v
        s, f = self.expr('s', d - 1)
        if c == 2:
            return f'({s}).len', lambda env: len(f(env))
        if c == 3:
            i, fi = self.expr('i', d - 1)
            return f'at({s}, {i})', lambda env: (lambda a, b: a[b] if 0 <= b < len(a) else -1)(f(env), fi(env))
        if c == 4:
            t, ft = self.expr('s', d - 1)
            return f'str.compare({s}, {t})', lambda env: (lambda a, b: (a > b) - (a < b))(f(env), ft(env))
        if c == 5:
            t, ft = self.expr('s', d - 1)
            last = r.random() < .5
            return f'or_less(str.{"last_" if last else ""}index_of({s}, {t}))', lambda env: (lambda a, b: a.rfind(b) if last else a.find(b))(f(env), ft(env))
        if c == 6:
            return f'digest_s({s})', lambda env: digest(f(env))
        if c == 7:
            k = r.choice('ortpe')
            e, fe = self.expr(k, d - 1)
            return f'digest_{k}({e})', lambda env: digest(fe(env))
        if c == 8:
            return f'str.count_byte({s}, \'a\')', lambda env: f(env).count(b'a')
        (a, fa), (b, fb) = self.expr('i', d - 1), self.expr('i', d - 1)
        op = r.choice(['+%', '-%', '*%'])
        return f'({a} {op} {b})', lambda env: wrap((lambda x, y: x + y if op == '+%' else x - y if op == '-%' else x * y)(fa(env), fb(env)))

    def x_b(self, d):
        r = self.r
        got = self.common('b', d) if r.random() < .3 else None
        if got:
            return got
        c = r.randrange(12)
        if d <= 0:
            v = self.pick('s')
            w, want = self.word()
            if v:
                return f'({v} == {w})', lambda env: env[v] == want
            return ('true', lambda env: True)
        if c < 6:
            k = r.choice('ssssrtp')
            (a, fa), (b, fb) = self.expr(k, d - 1), self.expr(k, d - 1)
            eq = r.random() < .6
            return f'({a} {"==" if eq else "!="} {b})', lambda env: (fa(env) == fb(env)) == eq
        (s, f), (t, ft) = self.expr('s', d - 1), self.expr('s', d - 1)
        if c < 9:
            how = ['starts_with', 'ends_with', 'contains'][c - 6]
            return f'str.{how}({s}, {t})', lambda env: (lambda a, b: a.startswith(b) if c == 6 else a.endswith(b) if c == 7 else b in a)(f(env), ft(env))
        if c == 9:
            (a, fa), (b, fb) = self.expr('i', d - 1), self.expr('i', d - 1)
            return f'({a} < {b})', lambda env: fa(env) < fb(env)
        (a, fa), (b, fb) = self.expr('b', d - 1), self.expr('b', d - 1)
        return f'({a} {"&&" if c == 10 else "||"} {b})', lambda env: fa(env) and fb(env) if c == 10 else fa(env) or fb(env)

    def x_o(self, d):
        r = self.r
        got = self.common('o', d) if r.random() < .5 else None
        if got:
            return got
        c = r.randrange(5)
        s, f = self.expr('s', d - 1)
        if c == 0:
            return 'none()', lambda env: None
        if c == 1:
            w, want = self.word()
            start = r.random() < .5
            return (f'str.strip_{"prefix" if start else "suffix"}({s}, {w})', lambda env: (lambda v: None if not (v.startswith(want) if start else v.endswith(want)) else ('some', v[len(want):] if start else v[:len(v) - len(want)]))(f(env)))
        if c == 2:
            v, fv = self.expr('r', d - 1)
            return f'{v}.tag', lambda env: fv(env)[3]
        return f'some({s})', lambda env: ('some', f(env))

    def x_r(self, d):
        got = self.common('r', d) if self.r.random() < .5 else None
        if got:
            return got
        (a, fa), (b, fb), (c, fc) = self.expr('s', d - 1), self.expr('i', d - 1), self.expr('o', d - 1)
        return f'(Rec {{ name: {a}, n: {b}, tag: {c} }})', lambda env: ('rec', fa(env), fb(env), fc(env))

    def x_p(self, d):
        got = self.common('p', d) if self.r.random() < .4 else None
        if got:
            return got
        (a, fa), (b, fb) = self.expr('s', d - 1), self.expr('s', d - 1)
        return f'({a}, {b})', lambda env: ('two', fa(env), fb(env))

    def x_t(self, d):
        got = self.common('t', d) if self.r.random() < .5 else None
        if got:
            return got
        c = self.r.randrange(4)
        (a, fa), (b, fb), (i, fi) = self.expr('s', d - 1), self.expr('s', d - 1), self.expr('i', d - 1)
        return [('Token.End', lambda env: ('End',)), (f'Token.Word({a})', lambda env: ('Word', fa(env))), (f'Token.Num({i})', lambda env: ('Num', fi(env))),
                (f'Token.Pair({a}, {b})', lambda env: ('Pair', fa(env), fb(env)))][c]

    def x_e(self, d):
        fs = [f for f in self.funcs if f.kind == 'e']
        f = self.r.choice(fs)
        args = [self.expr(p, d - 1) for _, p in f.params]
        return f'{f.name}({", ".join(([] if self.pure else ["al"]) + [a[0] for a in args])})', lambda env: f.call([a[1](env) for a in args])

    # Statements: lines, and a function that changes the names' values.
    def block(self, depth, ind):
        keep, lines, runs = len(self.vars), [], []
        for _ in range(self.r.randint(1, 4 if depth else 6)):
            text, run = self.stmt(depth, ind)
            lines += text
            runs.append(run)
        del self.vars[keep:]

        def go(env):
            for run in runs:
                run(env)
        return lines, go

    def stmt(self, depth, ind):
        r, pad = self.r, '    ' * ind
        c = r.randrange(16)
        muts = [v for v in self.vars if v[2]]
        if c < 4 or (c < 8 and not muts):
            n = self.name(r.choice('sssioortp'), r.random() < .7)
            e, f = self.expr(n[1], 3)
            self.vars.append(n)
            return [f'{pad}{"var" if n[2] else "let"} {n[0]}: {TYPES[n[1]]} = {e}'], lambda env: env.__setitem__(n[0], f(env))
        if c < 8:
            n = r.choice(muts)
            if n[1] == 'r' and r.random() < .6:
                at, k = r.choice([(1, 's'), (2, 'i'), (3, 'o')])
                e, f = self.expr(k, 2)

                def put(env):
                    v = f(env)
                    env[n[0]] = env[n[0]][:at] + (v,) + env[n[0]][at + 1:]
                return [f'{pad}{n[0]}.{["name", "n", "tag"][at - 1]} = {e}'], put
            e, f = self.expr(n[1], 3)
            return [f'{pad}{n[0]} = {e}'], lambda env: env.__setitem__(n[0], f(env))
        if c < 10 and depth < 2:
            q, fq = self.expr('b', 2)
            a, fa = self.block(depth + 1, ind + 1)
            b, fb = self.block(depth + 1, ind + 1)
            return [f'{pad}if {q} {{', *a, f'{pad}}} else {{', *b, f'{pad}}}'], lambda env: fa(env) if fq(env) else fb(env)
        if c < 13 and depth < 2 and self.loops < 2:
            how = r.randrange(4)
            keep = len(self.vars)
            s, f = self.expr('s', 2)
            n = self.name('i' if how == 0 else 's')
            w = r.choice([b':', b'ab', b'a'])
            head = [f'loop {n[0]}b in ^cut({s}, 0, 12)[..]', f'loop {n[0]} in str.split(cut({s}, 0, 30), {literal(w)})', f'loop {n[0]} in str.lines({s})',
                    f'loop {n[0]} in WORDS[..]'][how]
            first = [f'{pad}    let {n[0]} = {n[0]}b as i64'] if how == 0 else []
            stop = None
            self.vars.append(n)
            self.loops += 1
            if r.random() < .4:
                stop = self.expr('b', 1)
                first.append(f'{pad}    if {stop[0]} {{ {(word := r.choice(["break", "continue"]))} }}')
            body, fb = self.block(depth + 1, ind + 1)
            self.loops -= 1
            del self.vars[keep:]

            def loop(env):
                v = f(env)
                items = [lambda: list(cut(v, 0, 12)), lambda: cut(v, 0, 30).split(w), lambda: lines(v), lambda: self.table][how]()
                for x in items:
                    env[n[0]] = x
                    if stop and stop[1](env):
                        if word == 'break':
                            break
                        continue
                    fb(env)
            return [f'{pad}{head} {{', *first, *body, f'{pad}}}'], loop
        if c == 13 and depth:
            q, fq = self.expr('b', 1)
            e, f = self.result(2)

            def leave(env):
                if fq(env):
                    raise Left(f(env))
            return [f'{pad}if {q} {{ return {e} }}'], leave
        if c == 14 and not self.pure:
            # Counted by text in a map, a key made here.
            n = self.name('i')
            keys = [self.expr('s', 2) for _ in range(r.randint(1, 5))]
            q, fq = self.expr('s', 2)
            self.vars.append(n)
            out = [f'{pad}var {n[0]}m = map.StrMap.new[i64](al)']
            for k, _ in keys:
                out.append(f'{pad}{n[0]}m.get_or_insert({k}, 0).* += 1')
            out.append(f'{pad}let {n[0]} = or_less({n[0]}m.get({q})) *% 100 +% {n[0]}m.len()')

            def count(env):
                m = {}
                for _, f in keys:
                    k = f(env)
                    m[k] = m.get(k, 0) + 1
                env[n[0]] = m.get(fq(env), -1) * 100 + len(m)
            return out, count
        n = self.name('i', True)
        e, f = self.expr('i', 3)
        self.vars.append(n)
        return [f'{pad}var {n[0]}: i64 = {e}'], lambda env: env.__setitem__(n[0], f(env))

    def result(self, d):
        if self.kind != 'e':
            return self.expr(self.kind, d)
        r = self.r
        c = r.random()
        if c < .3:
            i, f = self.expr('i', d)
            return f'err({i})', lambda env: ('err', f(env))
        s, f = self.expr('s', d)
        return f'ok({s})', lambda env: ('ok', f(env))


def lines(v):
    out = v.split(b'\n')
    if out[-1] == b'':
        out.pop()
    return [x[:-1] if x.endswith(b'\r') else x for x in out]


class Func:
    def __init__(self, rng, name, funcs, kind, pure, table):
        self.name, self.kind = name, kind
        b = Body(rng, funcs, pure)
        b.kind, b.table = kind, table
        self.params = [(f'p{i}', rng.choice('sssiortp')) for i in range(rng.randint(1, 4))]
        b.vars = [(n, k, False) for n, k in self.params]
        if kind == 'e' and not funcs:
            text, self.run, last = [], lambda env: None, ('if p0.len > 2 { ok(p0) } else { err(p0.len) }' if self.params[0][1] == 's' else 'ok("ab")')
            self.last = (lambda env: ('ok', env['p0']) if len(env['p0']) > 2 else ('err', len(env['p0']))) if self.params[0][1] == 's' else lambda env: ('ok', b'ab')
        else:
            text, self.run = [], None
            runs = []
            for _ in range(rng.randint(1, 5)):
                t, f = b.stmt(0, 1)
                text += t
                runs.append(f)
            self.run = lambda env: [f(env) for f in runs]
            last, self.last = b.result(3)
        params = ([] if pure else ['al: mem.Allocator']) + [f'{n}: {TYPES[k]}' for n, k in self.params]
        self.text = f'fn {name}({", ".join(params)}) -> {TYPES[kind]} {{\n' + ''.join(x + '\n' for x in text) + f'    return {last}\n}}\n\n'

    def call(self, args):
        env = {n: v for (n, _), v in zip(self.params, args)}
        try:
            self.run(env)
            return self.last(env)
        except Left as e:
            return e.value


def value(rng, k):
    """A value of kind `k`, as written and as it is."""
    if k == 's':
        w = rng.choice(WORDS)
        return literal(w), w
    if k == 'i':
        n = rng.randint(-5, 30)
        return str(n), n
    if k == 'o':
        if rng.random() < .3:
            return 'null', None
        t, v = value(rng, 's')
        return t, ('some', v)
    if k == 'r':
        (a, x), (b, y), (c, z) = value(rng, 's'), value(rng, 'i'), value(rng, 'o')
        return f'Rec {{ name: {a}, n: {b}, tag: {c} }}', ('rec', x, y, z)
    (a, x), (b, y), (i, n) = value(rng, 's'), value(rng, 's'), value(rng, 'i')
    if k == 'p':
        return f'({a}, {b})', ('two', x, y)
    return rng.choice([('Token.End', ('End',)), (f'Token.Word({a})', ('Word', x)), (f'Token.Num({i})', ('Num', n)), (f'Token.Pair({a}, {b})', ('Pair', x, y))])


def program(rng, _):
    pure = rng.random() < .4
    table = [rng.choice(WORDS) for _ in range(8)]
    src = HEAD + f'let WORDS: [8]str = [{", ".join(map(literal, table))}]\n\n'
    funcs = [Func(rng, 'f0', [], 'e', pure, table)]
    funcs[0].text and None
    for i in range(1, rng.randint(3, 6)):
        funcs.append(Func(rng, f'f{i}', list(funcs), rng.choice('ssiortpeb'), pure, table))
    src += ''.join(f.text for f in funcs)
    calls, want = [], []
    for f in funcs:
        for _ in range(4):
            args = [value(rng, k) for _, k in f.params]
            v = f.call([a[1] for a in args])
            call = f'{f.name}({", ".join(([] if pure else ["al"]) + [a[0] for a in args])})'
            text = call if f.kind == 'i' else f'(if {call} {{ 1 }} else {{ 0 }})' if f.kind == 'b' else f'digest_{f.kind}({call})'
            want.append(digest(v))
            calls.append(f'    io.println_i64({text})\n')
            if pure:
                want.append(digest(v))
                calls.append(f'    io.println_i64($({text}))\n')
    return src + 'fn main() {\n' + ('' if pure else '    var arena = mem.Arena.pages(1 << 30)\n    let al: mem.Allocator = &arena\n') + ''.join(calls) + '}\n', want


def bounded(rng, it):
    """A program whose run is short, and whose texts stay so."""
    import random
    while True:
        seed, steps = rng.getrandbits(48), [0]

        def watch(*_):
            steps[0] += 1
            if steps[0] > 400000:
                raise OverflowError
        sys.setprofile(watch)
        try:
            return program(random.Random(seed), it)
        except (OverflowError, RecursionError, MemoryError):
            continue
        finally:
            sys.setprofile(None)


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=200)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_text')
    a = ap.parse_args()
    sys.exit(1 if fuzz('x', a.strata, a.out, a.count, a.seed, bounded, compare_lines) else 0)
