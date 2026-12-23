"""The checks a milestone's checkpoint runs beside `cargo clippy` and `cargo test --release`, which
cover the Rust suites and every Strata `test` block:

    python tools/check/check.py fuzz <strata.exe>
        the differential fuzzers (integer arithmetic, statements, `match` lowering, floating point,
        loops over memory and as rows, many values at once, small arrays, values of any type compared
        and hashed, lookups), each checked against Python, in parallel, when the program runs and,
        through `$`, when it is compiled
    python tools/check/check.py examples <strata.exe> --save DIR [--against EARLIER_DIR]
        every example built and run, compared with an earlier run
    python tools/check/check.py ctime <base_strata.exe> <strata.exe>
        compile times of large programs against another compiler

Each exits with 1 when it finds something: a fuzzer failure, an example whose output changed in
more than its numbers, a program that checks 30% slower.
"""
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
FUZZERS = ['fuzz_int', 'fuzz_stmt', 'fuzz_match', 'fuzz_float', 'fuzz_loop', 'fuzz_many', 'fuzz_arrays', 'fuzz_rows', 'fuzz_same', 'fuzz_pattern', 'fuzz_ask', 'fuzz_turns', 'fuzz_lanes', 'fuzz_search', 'fuzz_kept']


def fuzz(strata, out):
    procs = [(name, subprocess.Popen([sys.executable, '-I', '-X', 'utf8', os.path.join(HERE, name + '.py'), strata, '--out', out],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding='utf-8', errors='replace')) for name in FUZZERS]
    failed = False
    for name, p in procs:
        out_text, _ = p.communicate()
        lines = out_text.strip().splitlines()
        for line in lines[:-1]:
            print(f'{name}: {line}')
        print(f'{name}: {lines[-1] if lines else "no output"}')
        failed = failed or p.returncode != 0
    return 1 if failed else 0


def main():
    if len(sys.argv) < 3 or sys.argv[1] not in ('fuzz', 'examples', 'ctime'):
        print(__doc__)
        sys.exit(2)
    what = sys.argv[1]
    if what == 'fuzz':
        sys.exit(fuzz(os.path.abspath(sys.argv[2]), os.path.abspath('fuzz_failures')))
    script = os.path.join(HERE, what + '.py')
    sys.exit(subprocess.run([sys.executable, '-I', script] + sys.argv[2:]).returncode)


if __name__ == '__main__':
    main()
