"""Build and run every top-level example with a compiler, save what each printed, and compare it
with an earlier saved run: the same, different only in its numbers (timings), or different.

Examples that need a network, a terminal or a host program (`http_server`, `self_repl`,
`mathlib`) are left out. Each runs in the save folder, so what it writes stays there.
"""
import argparse
import os
import re
import subprocess
import sys

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SKIP = {'http_server', 'self_repl', 'mathlib'}


def run_examples(strata, save, timeout=60):
    os.makedirs(save, exist_ok=True)
    names = sorted(f[:-4] for f in os.listdir(os.path.join(REPO, 'examples')) if f.endswith('.str') and f[:-4] not in SKIP)
    for name in names:
        exe = os.path.join(save, name + '.exe')
        b = subprocess.run([strata, 'build', os.path.join('examples', name + '.str'), '-o', exe], capture_output=True, encoding='utf-8', errors='replace', cwd=REPO)
        with open(os.path.join(save, name + '.build'), 'w', encoding='utf-8') as f:
            f.write(b.stdout + b.stderr)
        if b.returncode != 0:
            text = 'BUILD-FAIL\n'
        else:
            try:
                r = subprocess.run([exe], capture_output=True, encoding='utf-8', errors='replace', timeout=timeout, cwd=save, stdin=subprocess.DEVNULL)
                text = r.stdout.replace('\r\n', '\n') + r.stderr.replace('\r\n', '\n') + f'exit={r.returncode}\n'
            except subprocess.TimeoutExpired:
                text = f'TIMEOUT after {timeout} s\n'
        with open(os.path.join(save, name + '.run'), 'w', newline='\n', encoding='utf-8') as f:
            f.write(text)
    return names


def numbers_out(text):
    return re.sub(r'[0-9][0-9.]*', 'N', text)


def compare(save, against):
    """Each example's run in `save` against `against`: returns (same, numbers_only, different, new)."""
    same, numbers, different, new = [], [], [], []
    for f in sorted(os.listdir(save)):
        if not f.endswith('.run'):
            continue
        name = f[:-4]
        old_path = os.path.join(against, f)
        now = open(os.path.join(save, f), encoding='utf-8', errors='replace').read()
        if not os.path.exists(old_path):
            new.append(name)
            continue
        old = open(old_path, encoding='utf-8', errors='replace').read()
        if now == old:
            same.append(name)
        elif numbers_out(now) == numbers_out(old):
            numbers.append(name)
        else:
            different.append(name)
    return same, numbers, different, new


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler to build the examples with')
    ap.add_argument('--save', required=True, help='the folder to keep this run in')
    ap.add_argument('--against', help='a folder of an earlier run to compare with')
    a = ap.parse_args()
    names = run_examples(os.path.abspath(a.strata), os.path.abspath(a.save))
    print(f'{len(names)} examples run, kept in {a.save}')
    if not a.against:
        return
    same, numbers, different, new = compare(a.save, a.against)
    print(f'the same: {len(same)}; only numbers differ: {len(numbers)} {" ".join(numbers)}')
    if new:
        print(f'new since the earlier run: {" ".join(new)}')
    if different:
        print(f'DIFFERENT: {" ".join(different)}')
        sys.exit(1)


if __name__ == '__main__':
    main()
