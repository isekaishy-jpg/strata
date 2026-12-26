"""Fuzzer for what a check for null settles: one or two names, declared again and again, set to null, checked and
used as checked, in blocks, loops, `defer`s, arms, handlers and blocks that end in a value. A use the compiler
refuses is taken out, and a check it calls needless becomes a use; the program then notes each null it writes, and
stops where a value taken as checked is one.
"""
import argparse
import concurrent.futures
import os
import random
import re
import subprocess
import sys
import tempfile

HEAD = '''use std.fmt
var IS: [200]bool = [false; 200]
var FUEL: i64 = 0
var MET: i64 = 0
var SEED: i64 = 1
fn coin(n: i64) -> bool {
    FUEL -= 1
    SEED = (SEED * 1103 + 12345) % 1000003
    return FUEL > 0 && SEED / 7 % n == 0
}
fn seen(id: i64, x: i64) {
    MET += 1
    if IS[id] {
        fmt.println("variable {} was null and taken as checked", id)
        panic("null")
    }
}
fn give(id: i64) -> ?i64 {
    IS[id] = coin(2)
    return if IS[id] { null } else { 5 }
}
fn hurt(p: *?i64, id: i64) { p.* = give(id) }
fn may() -> i64 ! i64 { return if coin(2) { err(3) } else { ok(4) } }
'''
MAIN = ['}', 'up fn main() {', 'loop i in 1..40 {', 'SEED = i * 77', 'FUEL = 3000', 'go()', '}', 'fmt.println("met {}", MET)', '}']


class Gen:
    """Each name in a scope stands for the number of an optional, or None for a variable that is not one."""

    def __init__(self, r):
        self.r, self.count, self.scopes, self.loops, self.deferred, self.size = r, 0, [{}], 0, 0, r.randint(12, 40)

    def number(self):
        self.count += 1
        return self.count - 1

    def seen(self):
        out = {}
        for s in self.scopes:
            out.update(s)
        return out

    def optional(self):
        all_of = [(n, k) for n, k in self.seen().items() if k is not None]
        return self.r.choice(all_of) if all_of else None

    def block(self, names=(), end=None):
        self.scopes.append({x: None for x in names})
        lines = self.stmts(self.r.randint(1, 4)) + ([end] if end else [])
        self.scopes.pop()
        return lines

    def stmts(self, n):
        lines = []
        for _ in range(n):
            if self.size > 0:
                self.size -= 1
                lines += self.stmt()
        return lines or ['MET += 0']

    def cond(self):
        """A condition, and the note of whose check it is that a needless one is replaced by."""
        r, v, k = self.r, self.optional(), self.r.random()
        if not v or k > .75:
            return 'coin(2)', ''
        n, i = v
        text = f'{n} != null' if k < .35 else f'{n} == null' if k < .55 else f'({n} != null && coin(2))' if k < .65 else f'({n} == null || coin(3))'
        return text, f' //{n} {i}'

    def leave(self):
        if self.loops and self.r.random() < .6:
            return self.r.choice(['break', 'continue'])
        return None if self.deferred else 'return'

    def write(self, n, i):
        return self.r.choice([[f'{n} = null', f'IS[{i}] = true'], [f'hurt(&{n}, {i})'], [f'{n} = give({i})']])

    def runs_later(self, n, i):
        """Checked, used by something that runs later or again, and written after it."""
        r, w = self.r, self.leave()
        use = f'seen({i}, {n})'
        if w is None:
            return [f'if {n} != null {{ //{n} {i}', use] + self.write(n, i) + ['}']
        lines = [f'if {n} == null {{ {w} }} //{n} {i}']
        still = lambda: self.write(n, i) if self.seen().get(n) == i else []
        if r.random() < .5:
            return lines + ['defer {', use, '}'] + self.stmts(r.randint(0, 2)) + still()
        self.loops += 1
        m = r.choice(['v', 'w', 'i', 'j'])
        head = r.choice([f'loop {m} in 0..3 {{', f'loop {m}, _ in [1, 2][..] {{'])
        self.scopes.append({m: None})
        body = ([] if m == n else [use]) + self.stmts(r.randint(1, 3)) + still()
        self.scopes.pop()
        self.loops -= 1
        return lines + [head] + body + ['}', use]

    def loop(self, n):
        r, q, m = self.r, self.r.random(), self.r.choice(['v', 'w', 'i'])
        self.loops += 1
        if q < .3:
            lines = [f'loop {m} in 0..3 {{'] + self.block([m])
        elif q < .45:
            lines = [f'loop &{m} in [1, 2][..] {{', f'{m}.* += 1'] + self.block([m])
        elif q < .6:
            lines = [f'loop {m}, _ in [1, 2][..] {{'] + self.block([m])
        elif q < .8:
            lines = [f'loop {n} != null && coin(3) {{'] + self.block()
        else:
            lines = ['loop coin(3) {'] + self.block()
        self.loops -= 1
        return lines + ['}']

    def stmt(self):
        r, k, v = self.r, self.r.random(), self.optional()
        if v is None or k < .12:
            n, i = r.choice(['v', 'w']), self.number()
            self.scopes[-1][n] = i
            if r.random() < .15:
                m, j = 'w' if n == 'v' else 'v', self.number()
                self.scopes[-1][m] = j
                return [f'var ({n}, {m}) = (give({i}), give({j}))']
            return [f'var {n} = give({i})']
        n, i = v
        if r.random() < .25:
            return self.runs_later(n, i)
        if k < .17:
            self.scopes[-1][n] = None
            return [f'var {n}: i64 = 1', f'{n} += 1']
        if k < .45:
            return [f'seen({i}, {n})']
        if k < .56:
            return self.write(n, i)
        if k < .63 and (w := self.leave()):
            return [f'if {n} == null {{ {w} }} //{n} {i}']
        if k < .7:
            c, note = self.cond()
            return [f'if {c} {{{note}'] + self.block() + (['} else {'] + self.block() if r.random() < .5 else []) + ['}']
        if k < .82:
            return self.loop(n)
        if k < .88:
            loops, self.loops = self.loops, 0
            self.deferred += 1
            lines = self.block()
            self.deferred -= 1
            self.loops = loops
            return ['defer {'] + lines + ['}']
        if k < .91:
            return ['{'] + self.block() + ['}']
        a, b = r.choice(['v', 'w', 'e']), r.choice(['v', 'w', 'e'])
        if k < .94:
            return ['match may() {', f'ok({a}) => {{'] + self.block([a]) + ['},', f'err({b}) => {{'] + self.block([b]) + ['}', '}']
        if k < .97:
            return [f'_ = may() catch |{a}| {{'] + self.block([a], '2') + ['}']
        return [f'_ = if {self.cond()[0]} {{'] + self.block((), '2') + ['} else { 3 }']


def settle(lines, said):
    """Take out what the compiler refused; None when it refused something else."""
    changed = False
    for at in sorted({int(x) - 1 for x in re.findall(r'\.str:(\d+):\d+: error', said)}, reverse=True):
        line = lines[at]
        if line.startswith('seen('):
            lines[at] = 'MET += 0'
        elif re.search('[vw] [!=]= null', line):
            note = re.search(r' //([vw]) (\d+)$', line)
            lines[at] = re.sub('[vw] [!=]= null', 'coin(2)', line)
            if note and line.startswith('if '):
                lines.insert(at, f'seen({note[2]}, {note[1]})')
                return True
        else:
            return None
        changed = True
    return changed or None


def one(strata, work, name, seed):
    """`(what is wrong or None, the source)` of one program."""
    gen = Gen(random.Random(seed))
    lines = (HEAD + '\n'.join(['fn go() {'] + gen.stmts(9) + MAIN)).split('\n')
    path = os.path.join(work, name + '.str')
    run = lambda *args: subprocess.run([strata, *args, path], capture_output=True, encoding='utf-8', errors='replace', timeout=120)
    for _ in range(60):
        with open(path, 'w', newline='\n', encoding='utf-8') as f:
            f.write('\n'.join(lines) + '\n')
        q = run('check')
        if q.returncode == 0:
            break
        if settle(lines, q.stdout + q.stderr) is None:
            return f'refused: {(q.stdout + q.stderr).strip()[:300]}', lines
    for args in (['run'], ['run', '--debug']):
        q = run(*args)
        if q.returncode != 0 or 'met ' not in q.stdout:
            return f'{" ".join(args)}: {(q.stdout + q.stderr).strip()[:300]}', lines
    return None, lines


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=150)
    ap.add_argument('--seed', type=int, default=6002)
    ap.add_argument('--out', default='target/checkpoint/fuzz_checked')
    a = ap.parse_args()
    failures = 0
    with tempfile.TemporaryDirectory(prefix='strata_check_') as work, concurrent.futures.ThreadPoolExecutor(3) as ex:
        names = [f'checked{i}' for i in range(a.count)]
        for name, (bad, lines) in zip(names, ex.map(lambda i: one(a.strata, work, names[i], a.seed * 1000003 + i), range(a.count))):
            if bad:
                failures += 1
                os.makedirs(a.out, exist_ok=True)
                path = os.path.join(a.out, name + '.str')
                with open(path, 'w', newline='\n', encoding='utf-8') as f:
                    f.write('\n'.join(lines) + '\n')
                print(f'{name}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
