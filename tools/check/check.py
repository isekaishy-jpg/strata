"""The checks a milestone's checkpoint runs beside `cargo clippy` and `cargo test --release`, which
cover the Rust suites and every Strata `test` block:

    python tools/check/check.py fuzz <strata.exe>
        the differential fuzzers (integer arithmetic, statements, `match` lowering, floating point,
        loops over memory, up and down and as rows, with choices, totals and woven items, many values at once, small arrays, values of any type compared
        and hashed, lookups, records copied and read, generic functions with interfaces and callbacks, text, ordinary mixed programs, calls that hand on addresses of locals, places
        gigabytes from their pointer, counts at the ends of their type, pointers stepped by hand, families
        of kits packed and installed, and the others' programs altered at random, and with one mistake put in for rails to find, and small changes made by hand that rails' `--mutate` has judged, and what rails keeps of memory and locks), each checked against Python or against a `--debug` build, in parallel, when the program runs and, through `$`, when it is compiled
    python tools/check/check.py examples <strata.exe> --save DIR [--against EARLIER_DIR]
        every example built and run, compared with an earlier run
    python tools/check/check.py ctime <base_strata.exe> <strata.exe>
        compile times of large programs against another compiler

Each exits with 1 when it finds something: a fuzzer failure, an example that does not build or whose
output changed in more than its numbers, a program that checks 30% slower.
"""
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
FUZZERS = ['fuzz_int', 'fuzz_stmt', 'fuzz_match', 'fuzz_float', 'fuzz_loop', 'fuzz_many', 'fuzz_arrays', 'fuzz_rows', 'fuzz_same', 'fuzz_pattern', 'fuzz_ask', 'fuzz_turns', 'fuzz_sweep', 'fuzz_lanes', 'fuzz_search', 'fuzz_kept', 'fuzz_copies', 'fuzz_down', 'fuzz_leave', 'fuzz_checked', 'fuzz_last', 'fuzz_parts', 'fuzz_given', 'fuzz_held',
           'fuzz_generic', 'fuzz_kits', 'fuzz_text', 'fuzz_world', 'fuzz_frames', 'fuzz_far', 'fuzz_ends', 'fuzz_steps', 'fuzz_nearly', 'fuzz_altered', 'fuzz_rails', 'fuzz_mutate', 'fuzz_marks', 'fuzz_back', 'fuzz_always', 'fuzz_fields', 'fuzz_beside', 'fuzz_shapes', 'fuzz_small']


def fuzz(strata, out):
    def one(name):
        return subprocess.run([sys.executable, '-I', '-X', 'utf8', os.path.join(HERE, name + '.py'), strata, '--out', out],
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding='utf-8', errors='replace')
    failed = False
    # As many at once as there are processors, or the slowest programs run out of their time.
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        for name, p in zip(FUZZERS, pool.map(one, FUZZERS)):
            lines = p.stdout.strip().splitlines()
            for line in lines[:-1]:
                print(f'{name}: {line}')
            print(f'{name}: {lines[-1] if lines else "no output"}', flush=True)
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
