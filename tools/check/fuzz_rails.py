"""`strata-rails` on programs whose faults are known: those of the other fuzzers, which have none, and the same
with one mistake with memory or threads put in, of a kind, a size and a place drawn at random. Under each engine a sound
program has to print what a release build does, with nothing found, and a mistake has to be found by every engine that
says it finds that kind, by its name and at its place.
"""
import argparse
import importlib
import inspect
import os
import random
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fuzz_altered import SOURCES  # noqa: E402

ENGINES = {'memory': ['--memory'], 'exact': ['--memory', '--exact'], 'native': ['--native'], 'threads': ['--threads', '--seeds', '1'],
           'orders': ['--threads', '--exact', '--seeds', '2']}
EVERY = tuple(ENGINES)
# (Of the heap, `--native` sees the ends alone, and those to 16 bytes. The stack and the program's own data are the exact
# engine's.)
SEEN = ('memory', 'exact', 'threads', 'orders')
EXACT = ('exact', 'orders')
SIZES = {'u8': 1, 'i16': 2, 'u32': 4, 'i64': 8, 'f64': 8}


# How two threads are kept apart at one number: what the first does before and after it, and the second.
APART = {
    'lock': (['both.lock.lock()'], ['both.lock.unlock()'], ['both.lock.lock()'], ['both.lock.unlock()']),
    'rwlock': (['both.rw.lock()'], ['both.rw.unlock()'], ['both.rw.lock()'], ['both.rw.unlock()']),
    'event': ([], ['both.event.set()'], ['both.event.wait()'], []),
    'semaphore': ([], ['both.sem.release(1)'], ['both.sem.acquire()'], []),
    'flag': ([], ['atomic.store(&both.flag, 1, atomic.Order.Release)'], ['loop atomic.load(&both.flag, atomic.Order.Acquire) == 0 { atomic.spin_hint() }'], []),
    'condition': ([], ['both.lock.lock()', 'both.flag = 1', 'both.cond.signal()', 'both.lock.unlock()'],
                  ['both.lock.lock()', 'loop both.flag == 0 { both.cond.wait(&both.lock) }', 'both.lock.unlock()'], []),
    # Not kept apart: what is at fault is that the two do not go together, or that they order nothing.
    'one lock': (['both.lock.lock()'], ['both.lock.unlock()'], [], []),
    'one rwlock': ([], [], ['both.rw.lock()'], ['both.rw.unlock()']),
    'two locks': (['both.lock.lock()'], ['both.lock.unlock()'], ['both.rw.lock()'], ['both.rw.unlock()']),
    'read locks': (['both.rw.lock_read()'], ['both.rw.unlock_read()'], ['both.rw.lock_read()'], ['both.rw.unlock_read()']),
    'event too soon': (['both.event.set()'], [], ['both.event.wait()'], []),
    'relaxed flag': ([], ['atomic.store(&both.flag, 1, atomic.Order.Relaxed)'], ['loop atomic.load(&both.flag, atomic.Order.Relaxed) == 0 { atomic.spin_hint() }'], []),
    'none': ([], [], [], []),
}
WRONG = {'one lock', 'one rwlock', 'two locks', 'read locks', 'event too soon', 'relaxed flag', 'none', 'one atomic', 'atomic after'}


def threads(r):
    """Two threads at one number, in memory of a kind drawn at random, kept apart by one of the ways there are, or not."""
    kept = r.choice([*APART, 'join', 'atomic', 'one atomic', 'atomic after'])
    at = r.choice(['heap', 'global', 'local'])
    writes = [True, r.random() < .5]
    r.shuffle(writes)
    def act(k):
        do = 'both.at.* = both.at.* + 1' if writes[k] else 'if both.at.* == 77 { both.saw = 1 }'
        whole = 'atomic.fetch_add(both.at, 1, atomic.Order.Relaxed)' if writes[k] else 'if atomic.load(both.at, atomic.Order.Relaxed) == 77 { return 1 }'
        if kept in APART:
            before, after = APART[kept][2 * k:2 * k + 2]
            return [*before, do, *after]
        if kept == 'atomic' or kept == 'one atomic' and k == 0:
            return [whole]
        if kept == 'atomic after':
            return [do, whole] if k == 0 else [whole]
        return [do]
    body = ['type Both = { at: *i64, lock: sync.Mutex, rw: sync.RwLock, event: sync.Event, sem: sync.Semaphore, cond: sync.Cond, flag: i64, saw: i64 }', 'var SHARED: i64 = 0']
    for k in (0, 1):
        body += [f'fn mistaken{k}(both: *Both) -> u32 {{', *('    ' + a for a in act(k)), '    return 0', '}']
    body += ['fn mistaken(n: i64) {', '    var here: i64 = 0']
    if at == 'heap':
        body += ['    let got = mem.heap.alloc(8, 8)', '    if got == null { return }', '    let p = got as *i64', '    p.* = 0']
    else:
        body += ['    let p = ' + ('&SHARED' if at == 'global' else '&here')]
    body += ['    var both = Both { at: p, lock: sync.Mutex {}, rw: sync.RwLock {}, event: sync.Event.new(false), sem: sync.Semaphore.new(0), cond: sync.Cond {}, flag: 0, saw: 0 }']
    order = r.choice([(0, 1), (1, 0)]) if kept != 'join' else (0, 1)
    start = [f'    let t{k} = sync.spawn(mistaken{k}, &both)' for k in order]
    body += [start[0], '    t0.join()', start[1], '    t1.join()'] if kept == 'join' else [*start, '    t0.join()', '    t1.join()']
    body += ['    mem.heap.free(got, 8, 8)'] if at == 'heap' else []
    return f'threads, {at}, kept apart by {kept}, {writes}', '\n'.join([*body, '}', 'var MISTAKEN: fn(i64) = mistaken']), ('threads', 'orders') if kept in WRONG else ()


def mistake(r):
    """A function that makes one mistake, by numbers no compiler knows; and the engines that find it."""
    ty = r.choice(list(SIZES))
    size, n = SIZES[ty], r.choice([1, 2, 3, 5, 8, 16, 33, 100])
    past = r.choice([0, 0, 0, 1, 2])
    kind = r.choice(['row over', 'row under', 'heap over', 'heap under', 'after free', 'free twice', 'unwritten', 'leak', 'arena over', 'global over',
                     'copy over', 'zero over', 'other size', 'other place', 'threads', 'threads', 'threads'])
    how = r.choice(['read', 'write'])
    touch = lambda at: f'    SINK = {at} as i64' if how == 'read' else f'    {at} = 3 as {ty}'
    heap = [f'    let got = mem.heap.alloc({n * size}, {size})', '    if got == null { return }', f'    let p = got as ^{ty}', f'    loop i in 0..{n} {{ p[i] = 1 as {ty} }}']
    give = [f'    mem.heap.free(got, {n * size}, {size})']
    by = SEEN
    if kind == 'row over':
        by = EXACT
        body = [f'    var a: [{n}]{ty} = [1 as {ty}; {n}]', '    let p = ^a[0]', touch(f'p[at + {n + past}]')]
    elif kind == 'row under':
        by = EXACT
        body = [f'    var a: [{n}]{ty} = [1 as {ty}; {n}]', '    let p = ^a[0]', touch(f'p[at - {1 + past}]')]
    elif kind == 'global over':
        by = EXACT
        body = ['    let p = ^ROW[0]', f'    SINK = p[at + {7 + past}] as i64' if how == 'read' else f'    p[at + {7 + past}] = 3']
    elif kind == 'heap over':
        body = heap + [touch(f'p[at + {n + past}]')] + give
        if n * size % 16 == 0:
            by = EVERY
    elif kind == 'heap under':
        body = heap + [touch(f'p[at - {1 + past}]')] + give
    elif kind == 'after free':
        body, by = heap + give + [touch(f'p[at + {r.randrange(n)}]')], EVERY
    elif kind == 'free twice':
        body, by = heap + give + give, EVERY
    elif kind == 'unwritten':
        k = r.randrange(n)
        body = heap[:3] + [f'    loop i in 0..{n} {{ if i != at + {k} {{ p[i] = 1 as {ty} }} }}', f'    if p[at + {k}] == 3 as {ty} {{ SINK = 1 }}'] + give
    elif kind in ('copy over', 'zero over'):
        call = f'mem.zero_bytes(got, at + {n * size + 1 + past})' if kind == 'zero over' else f'mem.{r.choice(["copy", "move"])}_bytes(' + r.choice(['got, ^FAR[0]', '^FAR[0], got']) + f', at + {n * size + 1 + past})'
        body = heap + ['    ' + call] + give
    elif kind == 'other size':
        # (Of nothing `free` does nothing: that is a leak.)
        body = heap + [f'    mem.heap.free(got, (at + {n * size + r.choice([-1 if n * size > 1 else 1, 1, 8])}) as u64, {size})']
    elif kind == 'other place':
        body = heap + [f'    mem.heap.free(^got[at + 1], {n * size}, {size})']
    elif kind == 'threads':
        return threads(r)
    elif kind == 'leak':
        body = heap + ['    SINK = p[at] as i64']
    else:
        body = ['    var room = mem.Arena.pages(4096)', f'    let got = room.alloc({n * size}, {size})', '    if got == null { return }', f'    let p = got as ^{ty}',
                f'    loop i in 0..{n} {{ p[i] = 1 as {ty} }}', touch(f'p[at + {n + past}]'), '    room.destroy()']
    text = ['var SINK: i64 = 0', 'var ROW: [7]i32 = [1; 7]', 'var FAR: [2000]u8 = [1; 2000]', 'fn mistaken(at: i64) {', *body, '}', 'var MISTAKEN: fn(i64) = mistaken']
    return f'{kind}, {how}, [{n}]{ty}, {past} past', '\n'.join(text), by


# (`fuzz_small` goes over 40,000 numbers dozens of times: minutes, an instruction at a time.)
SOUND = [s for s in SOURCES if s != 'fuzz_small']
MAIN = re.compile(r'^(?:up )?fn main\(\).*\{\n', re.M)


def sound(r, k, strata, work):
    path = os.path.join(work, 'sound.str')
    while True:
        make = importlib.import_module(r.choice(SOUND)).program
        src = make(*[random.Random(r.getrandbits(64)), k][:len(inspect.signature(make).parameters)])
        src = src[0] if isinstance(src, tuple) else src
        # (A mistake is put in at the start of `main`.)
        if len(src) > 40000 or not MAIN.search(src):
            continue
        with open(path, 'w', newline='\n', encoding='utf-8') as f:
            f.write(src)
        # (`fuzz_pattern` makes some that are to be refused.)
        if subprocess.run([strata, 'check', path], capture_output=True).returncode == 0:
            return src


def said(rails, engine, path, work):
    p = subprocess.run([rails, *ENGINES[engine], path], capture_output=True, timeout=240, cwd=work)
    return p.returncode, p.stdout.replace(b'\r\n', b'\n').decode('utf-8', 'replace'), p.stderr.decode('utf-8', 'replace')


def check(strata, rails, r, k):
    """What is wrong, or none; the program, and what was put in it."""
    with tempfile.TemporaryDirectory(prefix='strata_check_', ignore_cleanup_errors=True) as work:
        src = sound(r, k, strata, work)
        what, by = 'nothing', ()
        main = MAIN.search(src)
        if r.random() < .7:
            what, text, by = mistake(r)
            uses = ''.join(f'use std.{m}\n' for m in ('mem', 'sync', 'atomic') if m + '.' in text and not re.search(rf'^use std\.{m}\b', src, re.M))
            src = uses + src[:main.start()] + text + '\n\n' + src[main.start():main.end()] + '    MISTAKEN(0)\n' + src[main.end():]
        path = os.path.join(work, 'p.str')
        with open(path, 'w', newline='\n', encoding='utf-8') as f:
            f.write(src)
        want = ''
        if not by:
            exe = os.path.join(work, 'p.exe')
            b = subprocess.run([strata, 'build', path, '-o', exe], capture_output=True, encoding='utf-8', errors='replace')
            if b.returncode:
                return f'refused: {b.stderr[-300:]}', src, what
            want = subprocess.run([exe], capture_output=True, timeout=30, cwd=work).stdout.replace(b'\r\n', b'\n').decode('utf-8', 'replace').strip()
        for engine in ENGINES:
            try:
                rc, out, err = said(rails, engine, path, work)
            except subprocess.TimeoutExpired:
                return f'{engine} did not end', src, what
            if rc == 1 and re.search(r'p\.str:\d+:\d+: error:', err):
                return f'refused: {err[-300:]}', src, what
            found = 'finding:' in out + err
            if 'panicked at' in err or rc not in (0, 1) and not found and not by:
                return f'{engine} stopped ({rc}): {err[-300:]}', src, what
            if not by and (found or want not in out):
                return f'{engine}: ' + ('a finding in a sound program: ' + (out + err).split('finding:')[1][:200] if found else 'not what the program prints'), src, what
            if engine in by and not found:
                return f'{engine} did not find it', src, what
            if engine in by and not (what.startswith('leak') and engine != 'exact' and engine != 'orders'):
                # The first place in the program itself, of those the report gives.
                first = src[:src.index('\nfn mistaken')].count('\n') + 1
                last = src[:src.index('\nvar MISTAKEN')].count('\n') + 1
                place = re.search(r'\bin (?:\S+ \()?p\.str:(\d+)|called from \w+ \(p\.str:(\d+)', (out + err).split('finding:')[1])
                if not place or not first < int(place[1] or place[2]) <= last:
                    return f'{engine} says it is elsewhere: ' + (out + err).split('finding:')[1][:400], src, what
    return None, src, what


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler, with strata-rails beside it')
    ap.add_argument('--count', type=int, default=120)
    ap.add_argument('--seed', type=int, default=7160)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    rails = os.path.join(os.path.dirname(os.path.abspath(a.strata)), 'strata-rails.exe')
    r = random.Random(a.seed)
    failures = 0
    for k in range(a.count):
        bad, src, what = check(a.strata, rails, r, k)
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'rails{k}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(src)
            print(f'rails{k} ({what}): {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
