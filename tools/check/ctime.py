"""Compare how long two compilers take to check large programs, and flag any that takes 30% (and
20 ms) longer with the new one. A compiler that stops at an error would look fast, so that is
said instead of a time, and is a finding where it is the new one alone. Each compiler uses the
libraries it finds for itself.
"""
import argparse
import os
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PROGRAMS = ['kit/tests/ui.str', 'kit/tests/textarea.str', 'kit/tests/window_app.str', 'kit/tests/grapheme.str',
            'examples/self_full_compiler.str', 'examples/glyph_bench.str']


def check_ms(strata, program):
    """The fastest of three checks, in ms, and whether the program checked."""
    best, ok = None, True
    for _ in range(3):
        start = time.perf_counter()
        r = subprocess.run([strata, 'check', program], capture_output=True, encoding='utf-8', errors='replace', cwd=REPO)
        ms = (time.perf_counter() - start) * 1000
        best = ms if best is None else min(best, ms)
        ok = ok and r.returncode == 0
    return best, ok


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('base', help='the compiler to compare with')
    ap.add_argument('new', help='the compiler being checked')
    a = ap.parse_args()
    slower = 0  # Or stopped.
    for program in PROGRAMS:
        base_ms, base_ok = check_ms(os.path.abspath(a.base), program)
        new_ms, new_ok = check_ms(os.path.abspath(a.new), program)
        line = f'{os.path.basename(program)}: {base_ms:.0f} -> {new_ms:.0f} ms'
        if not base_ok or not new_ok:
            line += '  (' + ('the base' if not base_ok else 'the new compiler') + ' stops at an error: not comparable)'
            slower += base_ok
        elif new_ms > base_ms * 1.3 + 20:
            line += '  <-- SLOWER'
            slower += 1
        print(line)
    sys.exit(1 if slower else 0)


if __name__ == '__main__':
    main()
