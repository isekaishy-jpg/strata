"""What `strata-rails` keeps of a program as it runs, against the same kept here. Which bytes of the heap were written:
tests that write, copy, move and clear parts of a few blocks and then read, where a read of bytes all written has to pass
and one of a byte that never was has to be found. And the order locks are taken in: threads that take a few locks one
inside another, to write, to read or by trying, where rails has to find a circle of waits if there is one, and nothing else.
"""
import argparse
import itertools
import os
import random
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

ENGINES = {'memory': ['--memory'], 'exact': ['--memory', '--exact'], 'native': ['--native'], 'threads': ['--threads'],
           'orders': ['--threads', '--exact', '--seeds', '1']}
MARKS = ('memory', 'exact', 'threads', 'orders')
LOCKS = ('native', 'threads', 'orders')
SCALARS = {'u8': 1, 'u16': 2, 'u32': 4, 'u64': 8}
HEAD = '''use std.mem
use std.sync

type Wide = { a: u64, b: u32, c: u8, d: [5]u64 }

fn block(n: i64) -> ^u8 {
    let got = mem.heap.alloc(n as u64, 16)
    return match got { null => panic("no memory"), v => v }
}
'''


def marks(r, name):
    """A test over blocks of the heap, and whether it reads what was never written."""
    sizes = [r.randint(1, 12) * 8 + r.choice([0, 0, 3]) for _ in range(r.randint(1, 3))]
    held = [[None] * n for n in sizes]
    code = [f'let p{i} = block({n})\n    defer mem.heap.free(p{i}, {n}, 16)' for i, n in enumerate(sizes)]

    def scalar():
        ty, w = r.choice([(t, w) for t, w in SCALARS.items()])
        i = r.randrange(len(sizes))
        return ty, w, i, r.randrange(sizes[i] // w) * w

    for _ in range(r.randint(4, 30)):
        what = r.choice(['write', 'write', 'fill', 'move', 'move', 'copy', 'zero', 'record', 'read'])
        i, j = r.randrange(len(sizes)), r.randrange(len(sizes))
        if what == 'write':
            ty, w, i, at = scalar()
            v = r.getrandbits(8 * w)
            held[i][at:at + w] = v.to_bytes(w, 'little')
            code.append(f'(^p{i}[{at}] as *{ty}).* = {hex(v) if v < 1 << 63 else f"0 -% ({(1 << 64) - v} as u64)"}')
        elif what == 'fill':
            a = r.randrange(sizes[i])
            b, k = r.randint(a, sizes[i]), r.randrange(100)
            held[i][a:b] = [k + x for x in range(b - a)]
            code.append(f'loop x in 0..{b - a} {{ p{i}[{a} + x] = ({k} + x) as u8 }}')
        elif what in ('move', 'copy'):
            # `copy_bytes` goes first to last: onto its own bytes only further down.
            n = r.randint(1, min(sizes[i], sizes[j]))
            a, b = r.randint(0, sizes[i] - n), r.randint(0, sizes[j] - n)
            if what == 'copy' and i == j and b < a < b + n:
                a, b = b, a
            held[i][a:a + n] = held[j][b:b + n]
            code.append(f'mem.{what}_bytes(^p{i}[{a}], ^p{j}[{b}], {n})')
        elif what == 'zero':
            a = r.randrange(sizes[i])
            n = r.randint(0, sizes[i] - a)
            held[i][a:a + n] = [0] * n
            code.append(f'mem.zero_bytes(^p{i}[{a}], {n})')
        elif what == 'record' and min(sizes[i], sizes[j]) >= 56:
            a, b = (r.randrange((sizes[x] - 56) // 8 + 1) * 8 for x in (i, j))
            if i != j or abs(a - b) >= 56:
                held[i][a:a + 56] = held[j][b:b + 56]
                code.append(f'(^p{i}[{a}] as *Wide).* = (^p{j}[{b}] as *Wide).*')
        elif what == 'read':
            ty, w, i, at = scalar()
            if None not in held[i][at:at + w]:
                v = int.from_bytes(bytes(held[i][at:at + w]), 'little')
                code.append(f'assert((^p{i}[{at}] as *{ty}).* == {hex(v) if v < 1 << 63 else f"0 -% ({(1 << 64) - v} as u64)"})')
    # Every byte written is what it should be; and of one that was not, one reads.
    for i, b in enumerate(held):
        for at, v in enumerate(b):
            if v is not None and r.random() < .5:
                code.append(f'assert(p{i}[{at}] == {v})')
    bare = [(i, at) for i, b in enumerate(held) for at, v in enumerate(b) if v is None]
    wrong = bool(bare) and r.random() < .5
    if wrong:
        i, at = r.choice(bare)
        code.append(f'assert(p{i}[{at}] == 7 || p{i}[{at}] != 7)')
    return f'\ntest "{name}" {{\n    ' + '\n    '.join(code) + '\n}\n', wrong


def circle(steps, count):
    """Whether locks were taken in a circle, each held by one that another taking it waits for."""
    for n in range(2, count + 1):
        for ring in itertools.permutations(range(count), n):
            ways = [[(h, t) for a, h, b, t in steps if a == ring[k] and b == ring[(k + 1) % n]] for k in range(n)]
            if any(all(not (taken[k - 1][1] and taken[k][0]) for k in range(n)) for taken in itertools.product(*ways)):
                return True
    return False


def locks(r, name):
    """A test of threads that take locks one after another, and whether they may wait for each other for ever."""
    count, slim = r.randint(2, 4), [r.random() < .6 for _ in range(4)]
    fields = ', '.join(f'l{i}: sync.{"RwLock" if slim[i] else "Mutex"} = sync.{"RwLock" if slim[i] else "Mutex"} {{}}' for i in range(count))
    out = [f'\ntype {name.title()} = {{ {fields} }}\n']
    steps, threads = set(), r.randint(1, 3)
    for t in range(threads):
        code, held = [], {}

        def let_go(i):
            code.append(f's.l{i}.unlock{"_read" if held.pop(i) else ""}()')
        for _ in range(r.randint(2, 10)):
            free = [i for i in range(count) if i not in held]
            if held and (not free or r.random() < .4):
                let_go(r.choice(list(held)))
                continue
            i = r.choice(free)
            reads, tries = slim[i] and r.random() < .5, r.random() < .2
            call = f's.l{i}.{"try_" if tries else ""}lock{"_read" if reads else ""}()'
            code.append(f'assert({call})' if tries else call)
            if not tries:
                steps |= {(h, m, i, reads) for h, m in held.items()}
            held[i] = reads
        for i in r.sample(list(held), len(held)):
            let_go(i)
        out.append(f'\nfn {name}_{t}(s: *{name.title()}) -> u32 {{\n    ' + '\n    '.join(code) + '\n    return 0\n}\n')
    out.append(f'\ntest "{name}" {{\n    var s = {name.title()} {{}}\n    ' + '\n    '.join(f'sync.spawn({name}_{t}, &s).join()' for t in range(threads)) + '\n}\n')
    return ''.join(out), circle(steps, count)


def check(r, rails):
    """What is wrong with one file of tests, or None, and the file."""
    tests = {}
    for kind, made, says, engines, n in (('mark', marks, 'written', MARKS, 14), ('lock', locks, 'the other way round', LOCKS, 10)):
        for k in range(n):
            src, wrong = made(r, f'{kind}{k}')
            tests[f'{kind}{k}'] = src, wrong, says, engines
    text = HEAD + ''.join(t[0] for t in tests.values())
    with tempfile.TemporaryDirectory(prefix='strata_check_', ignore_cleanup_errors=True) as work:
        with open(os.path.join(work, 'm.str'), 'w', newline='\n') as f:
            f.write(text)
        for engine, flags in ENGINES.items():
            try:
                run = subprocess.run([rails, *flags, '--test', 'm.str'], cwd=work, capture_output=True, encoding='utf-8', errors='replace', timeout=120)
            except subprocess.TimeoutExpired:
                return f'{engine}: not done within 120 s', text
            said = {m[1]: m[2] for m in re.finditer(r'test "(\w+)" \.\.\. (.*)', run.stdout + run.stderr)}
            for name, (_, wrong, says, engines) in tests.items():
                got = said.get(name, 'nothing: ' + (run.stdout + run.stderr)[:300])
                if not wrong and got != 'ok':
                    return f'{engine}: {name} is sound, and rails says {got[:300]}', text
                if wrong and engine in engines and not (got.startswith('finding') and (says in got or 'leads from it back' in got)):
                    return f'{engine}: {name} is wrong, and rails says {got[:300]}', text
    return None, text


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler, with strata-rails beside it')
    ap.add_argument('--count', type=int, default=16)
    ap.add_argument('--seed', type=int, default=7300)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    rails = os.path.join(os.path.dirname(os.path.abspath(a.strata)), 'strata-rails.exe')
    r = random.Random(a.seed)
    failures = 0
    for k in range(a.count):
        bad, text = check(r, rails)
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'marks{k}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(text)
            print(f'marks{k}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
