"""Programs of the other fuzzers, altered at random: another operator, number, type or name, a cast put in, a
line taken out, said twice, moved, brought from another place or put under an `if` that is asked somewhere else.
What comes out has shapes that nobody thought to write. No oracle knows what such a program prints, so a
`--debug` build says it: where that runs to its end, a release build has to print the same. And the compiler
is to refuse a program or build it, and never to stop itself.

An altered program may read or write past what is its own by a bare pointer, and then nothing it prints is
wrong: `strata-rails --memory --exact` is asked about each one whose two builds differ. Programs that take
memory, or use anything but numbers, text and printing, are left out.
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
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import remove_soon  # noqa: E402

SOURCES = ['fuzz_always', 'fuzz_arrays', 'fuzz_back', 'fuzz_copies', 'fuzz_down', 'fuzz_ends', 'fuzz_float', 'fuzz_frames', 'fuzz_generic', 'fuzz_given', 'fuzz_held', 'fuzz_int', 'fuzz_kept', 'fuzz_lanes', 'fuzz_leave',
           'fuzz_loop', 'fuzz_many', 'fuzz_nearly', 'fuzz_parts', 'fuzz_pattern', 'fuzz_rows', 'fuzz_same', 'fuzz_search', 'fuzz_small', 'fuzz_steps', 'fuzz_stmt', 'fuzz_sweep', 'fuzz_turns']
ENOUGH = 1 << 20  # the bytes a program may print
# Memory that is asked for: altered, it could be all there is.
TAKES = re.compile(r'\bmem\.|\ballocator|\bAlloc|\bextern\b')
# All that a program may use: it works things out and prints them, and can touch nothing else.
USES = {'std.io', 'std.fmt', 'std.math', 'std.iter', 'std.hash', 'std.bits', 'std.reflect'}

ALIKE = [['+%', '-%', '*%', '&', '|', '^'], ['<', '<=', '>', '>=', '==', '!='], ['&&', '||'], ['<<', '>>'], ['+', '-', '*'], ['/', '%'], ['+%=', '-%='], ['+=', '-=']]
OPERATOR = re.compile(r' (\+%=|-%=|\+=|-=|\+%|-%|\*%|<<|>>|<=|>=|==|!=|&&|\|\||[-+*/%&|^<>]) ')
NUMBER = re.compile(r'(?<![\w.])\d+(?![\w.])')
TYPE = re.compile(r'\b[iu](?:8|16|32|64)\b')
NAME = re.compile(r'(?<![\w.])[a-z_]\w*(?![\w(])')
WORDS = {'let', 'var', 'if', 'else', 'loop', 'in', 'return', 'break', 'continue', 'match', 'as', 'true', 'false', 'null', 'fn', 'up', 'use', 'type', 'try', 'ok', 'err', 'defer', 'catch'}


def sources(r):
    """A program of some fuzzer that holds nothing it could do harm with."""
    while True:
        make = importlib.import_module(r.choice(SOURCES)).program
        takes = len(inspect.signature(make).parameters)
        try:
            src = make(*[random.Random(r.getrandbits(64)), r.randrange(100)][:takes])
        except Exception:  # (One that needs its own way of being called.)
            continue
        src = src[0] if isinstance(src, tuple) else src
        if isinstance(src, str) and not TAKES.search(src) and set(re.findall(r'\buse ([\w.]+)', src)) <= USES and len(src) < 60000:
            return src


def functions(lines):
    """Where each function's lines are, without its first and last."""
    out, start = [], None
    for k, line in enumerate(lines):
        if re.match(r'(up )?fn ', line) and line.endswith('{'):
            start = k + 1
        elif line == '}' and start is not None:
            if k > start:
                out.append((start, k))
            start = None
    return out


def whole(line):
    """A line that is a statement of its own."""
    s = line.strip()
    return s and s.count('{') == s.count('}') and s.count('(') == s.count(')') and not s.startswith(('}', '//')) and '=>' not in s


def swap(r, line, what, by):
    all_ = list(what.finditer(line))
    if not all_:
        return line
    m = r.choice(all_)
    return line[:m.start()] + by(m) + line[m.end():]


def alter(r, src):
    lines = src.split('\n')
    for _ in range(r.choice([1, 2, 2, 3, 4, 6, 8])):
        some = functions(lines)
        if not some:
            return src
        a, b = r.choice(some)
        k = r.randrange(a, b)
        line, how = lines[k], r.random()
        pad = line[:len(line) - len(line.lstrip())]
        if how < .22:
            def other(m):
                kind = next((c for c in ALIKE if m[1] in c), [m[1]])
                return f' {r.choice(kind)} '
            lines[k] = swap(r, line, OPERATOR, other)
        elif how < .38:
            lines[k] = swap(r, line, NUMBER, lambda m: str(r.choice([0, 1, 1, 2, 3, 4, 7, 8, 15, 16, 31, 32, 63, 64, 127, 255, 256, 32768, 65535, 2147483647, 4294967295, int(m[0]) + 1, max(int(m[0]) - 1, 0)])))
        elif how < .46:
            lines[k] = swap(r, line, TYPE, lambda m: r.choice(['i8', 'u8', 'i16', 'u16', 'i32', 'u32', 'i64', 'u64']))
        elif how < .54:
            # A number cut to another type and made what it was.
            lines[k] = swap(r, line, re.compile(r'\bas ([iu](?:8|16|32|64))\b'), lambda m: f'as {r.choice(["i8", "u8", "i16", "u16", "i32", "u32"])} as {m[1]}')
        elif how < .66:
            names = [n for x in lines[a - 1:b] for n in NAME.findall(x) if n not in WORDS]
            if names:
                lines[k] = swap(r, line, NAME, lambda m: r.choice(names) if m[0] not in WORDS else m[0])
        elif not whole(line):
            continue
        elif how < .72:
            if not line.strip().startswith(('let ', 'var ', 'return')):
                del lines[k]
        elif how < .80:
            lines.insert(k, line)
        elif how < .88:
            to = r.randrange(a, b)
            lines.insert(to, lines.pop(k))
        else:
            asks = [m[1] for x in lines[a:b] for m in re.finditer(r'\bif (.*?) \{', x)] or ['true']
            others = [x.strip() for x in lines[a:b] if whole(x) and not x.strip().startswith(('let ', 'var '))]
            if line.strip().startswith(('let ', 'var ')):
                continue
            if others and r.random() < .5:
                lines[k] = f'{pad}if {r.choice(asks)} {{\n{pad}    {line.strip()}\n{pad}}} else {{\n{pad}    {r.choice(others)}\n{pad}}}'
            else:
                lines[k] = f'{pad}if {r.choice(asks)} {{\n{pad}    {line.strip()}\n{pad}}}'
            lines = '\n'.join(lines).split('\n')
    return '\n'.join(lines)


def run(exe, limit):
    """What it prints, up to a length, and how it ends; none where it takes too long or prints too much."""
    p = subprocess.Popen([exe], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=os.path.dirname(exe))
    late = threading.Timer(limit, p.kill)
    late.start()
    try:
        out = p.stdout.read(ENOUGH)
        if len(out) == ENOUGH:
            p.kill()
        p.stdout.close()
        rc = p.wait()
    finally:
        still = late.is_alive()
        late.cancel()
    return (out, rc) if still and len(out) < ENOUGH else None


def at_fault(rails, src, work):
    """Whether the program itself does what no program may."""
    path = os.path.join(work, 'p.str')
    with open(path, 'w', newline='\n', encoding='utf-8') as f:
        f.write(src)
    try:
        r = subprocess.run([rails, '--memory', '--exact', '--deny-findings', path], capture_output=True, timeout=300, cwd=work)
    except subprocess.TimeoutExpired:
        return False
    return r.returncode == 3


def tells_places(strata, src, work, was):
    """Whether what it prints has to do with where it is in memory: a second copy of the `--debug` program, which
    Windows puts elsewhere, prints something else."""
    exe = os.path.join(work, 'again.exe')
    b = subprocess.run([strata, 'build', '-', '-o', exe, '--debug'], input=src, capture_output=True, encoding='utf-8', errors='replace', timeout=60, cwd=work)
    return b.returncode == 0 and run(exe, 15) != was


def judge(strata, rails, src):
    """What is wrong with how `src` is built, or none; and whether it said anything."""
    with tempfile.TemporaryDirectory(prefix='strata_check_', ignore_cleanup_errors=True) as work:
        said = []
        for debug in (True, False):
            exe = os.path.join(work, f'p{int(debug)}.exe')
            try:
                b = subprocess.run([strata, 'build', '-', '-o', exe] + ['--debug'] * debug, input=src, capture_output=True, encoding='utf-8', errors='replace', timeout=60, cwd=work)
            except subprocess.TimeoutExpired:
                return 'was not built in 60 s', True
            told = b.stdout + b.stderr
            if b.returncode not in (0, 1) or 'panicked at' in told:
                return f'the compiler stopped: {told.strip()[-400:]}', True
            if b.returncode:
                return (None, False) if debug else (f'built by --debug alone: {told.strip()[:300]}', True)
            got = run(exe, 5 if debug else 15)
            remove_soon(exe)
            if debug and (got is None or got[1] != 0):
                return None, False
            said.append(got)
        if said[0] != said[1]:
            if at_fault(rails, src, work) or tells_places(strata, src, work, said[0]):
                return None, True
            if said[1] is None:
                return 'a release build does not end', True
            a, b = said[0][0].split(b'\n'), said[1][0].split(b'\n')
            at = next((i for i in range(max(len(a), len(b))) if a[i:i + 1] != b[i:i + 1]), 0)
            return f'line {at}: --debug {a[at:at + 1]}, release {b[at:at + 1]} (ends with {said[1][1]})', True
        return None, True


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to check')
    ap.add_argument('--count', type=int, default=300, help='how many that run to their end')
    ap.add_argument('--seed', type=int, default=7150)
    ap.add_argument('--minutes', type=float, default=1e9, help='when to stop, done or not')
    ap.add_argument('--rails', help='the strata-rails to ask, where it is not beside the compiler')
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    rails = a.rails or os.path.join(os.path.dirname(os.path.abspath(a.strata)), 'strata-rails.exe')
    if not os.path.isfile(rails):
        ap.error(f'there is no {rails}: name it with --rails')
    r = random.Random(a.seed)
    done = made = failures = 0
    end = time.monotonic() + 60 * a.minutes
    while done < a.count and made < 40 * a.count and time.monotonic() < end:
        src = sources(r)
        for _ in range(8):
            made += 1
            new = alter(r, src)
            bad, ran = judge(a.strata, rails, new)
            done += ran
            if bad:
                failures += 1
                os.makedirs(a.out, exist_ok=True)
                path = os.path.join(a.out, f'altered{made}.str')
                with open(path, 'w', newline='\n', encoding='utf-8') as f:
                    f.write(new)
                print(f'altered{made}: {bad} (source: {path})', flush=True)
    print(f'done {done} of {made}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
