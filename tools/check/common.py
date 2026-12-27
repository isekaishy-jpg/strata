"""What the checkpoint tools share: building a generated program from memory and running it.

A generated program is never written to disk: its source goes to `strata build -` through
standard input. Only its executable is written, to a temporary folder, and removed after it ran;
a program that fails is saved, so that it can be run again by hand.
"""
import os
import random
import subprocess
import tempfile
import time


def remove_soon(path):
    """Remove a file a virus scanner may still hold open for a moment."""
    for _ in range(20):
        try:
            os.remove(path)
            return
        except FileNotFoundError:
            return
        except PermissionError:
            time.sleep(0.25)


def build_and_run(strata, src, debug, timeout=20, build_timeout=180):
    """Build `src` with `strata` (from memory) and run it, neither for longer than its limit in seconds.

    Returns `(error, stdout, returncode, stderr)`: `error` is a message when the build failed,
    else None.
    """
    with tempfile.TemporaryDirectory(prefix='strata_check_') as work:
        exe = os.path.join(work, 'p.exe')
        args = [strata, 'build', '-', '-o', exe] + (['--debug'] if debug else [])
        try:
            b = subprocess.run(args, input=src, capture_output=True, encoding='utf-8', errors='replace', timeout=build_timeout, cwd=work)
        except subprocess.TimeoutExpired:
            return f'was not built{" --debug" if debug else ""} within {build_timeout} s', '', -1, ''
        if b.returncode != 0:
            return f'build failed{" --debug" if debug else ""}: {(b.stdout + b.stderr).strip()[:400]}', '', b.returncode, ''
        try:
            r = subprocess.run([exe], capture_output=True, encoding='utf-8', errors='replace', timeout=timeout, cwd=work)
        except subprocess.TimeoutExpired:
            return f'did not finish within {timeout} s', '', -1, ''
        finally:
            remove_soon(exe)
        return None, r.stdout.replace('\r\n', '\n'), r.returncode, r.stderr


def fuzz(name, strata, out, count, seed, program, compare, debug_every=3):
    """Generate `count` programs with `program(rng, it) -> (src, expected)`, build each from memory
    (every `debug_every`th one in `--debug` as well, unless it is 0) and check what it prints
    with `compare(stdout, returncode, stderr, expected) -> None | message`. A failing program's
    source is saved in `out`. Prints each failure and a last line `done N, failures F`; returns F.
    """
    rng = random.Random(seed)
    failures = 0
    for it in range(count):
        src, expected = program(rng, it)
        modes = [True, False] if debug_every and it % debug_every == 0 else [False]
        bad = None
        for debug in modes:
            error, stdout, rc, stderr = build_and_run(strata, src, debug)
            bad = error or compare(stdout, rc, stderr, expected)
            if bad:
                bad = f'{"--debug " if debug else ""}{bad}'
                break
        if bad:
            failures += 1
            os.makedirs(out, exist_ok=True)
            path = os.path.join(out, f'{name}{it}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(src)
            print(f'{name}{it}: {bad} (source: {path})', flush=True)
    print(f'done {count}, failures {failures}', flush=True)
    return failures


def compare_lines(stdout, rc, stderr, expected):
    """The program must end with 0 and print `expected`, one integer a line."""
    want = '\n'.join(map(str, expected)) + '\n'
    if rc == 0 and stdout == want:
        return None
    got_lines, want_lines = stdout.split('\n'), want.split('\n')
    at = next((i for i in range(max(len(got_lines), len(want_lines))) if got_lines[i:i + 1] != want_lines[i:i + 1]), 0)
    return f'rc={rc} line {at}: got {got_lines[at:at + 1]} want {want_lines[at:at + 1]} {stderr.strip()[:200]}'


def alike(stdout, rc, stderr, expected):
    """For a program whose answer nobody has worked out, whose `expected` is `[]`: its builds must print the
    same. With `debug_every=1` they are the `--debug` build and then the release build."""
    if rc != 0 or not stdout.strip():
        return f'rc={rc} {stderr.strip()[:200]}'
    expected.append(stdout)
    return None if stdout == expected[0] else f'printed {stdout.strip()[:120]!r}, and the --debug build {expected[0].strip()[:120]!r}'
