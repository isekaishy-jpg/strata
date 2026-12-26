"""Is what `strata rails --mutate` says true? A program of a few functions of whole numbers, conditions and loops, with
tests that look at all of what one gives, at a part of it, or that expect it to stop the program: `--mutate` says which
small changes no test notices and which no test reaches. Some of those changes, and some it says nothing of, are then
made in the source by hand and the tests run by `strata test`, which must pass or fail as it said."""
import argparse
import json
import os
import random
import re
import subprocess
import sys
import tempfile

CHANGES = {'<': '<=', '<=': '<', '>': '>=', '>=': '>', '==': '!=', '!=': '==', '+': '-', '-': '+', '*': '+', '||': '&&', '&&': '||'}
# Changes tried of each program.
TRIED = 12


def expr(r, names, depth):
    if depth and r.random() < .6:
        return f'({expr(r, names, depth - 1)} {r.choice("+-*")} {expr(r, names, depth - 1)})'
    return f'{r.choice(names)} {r.choice("+-*")} {r.choice([2, 3, 5, 7, 11, 20, 50])}'


def cond(r, names):
    def one():
        return f'{r.choice(names)} {r.choice(["<", "<=", ">", ">=", "==", "!="])} {r.choice(names + ["3", "9", "24"])}'
    return one() if r.random() < .6 else f'{one()} {r.choice(["||", "&&"])} {one()}'


def body(r, names, indent, depth):
    lines, pad = [], '    ' * indent
    for k in range(r.randint(1, 3)):
        x = r.random()
        if x < .35 or not depth:
            lines.append(pad + f'acc = acc {r.choice("+^")} {expr(r, names, 1)}')
        elif x < .45:
            lines += [pad + f'if {cond(r, names)} {{', pad + '    panic("stopped")', pad + '}']
        elif x < .75:
            lines += [pad + f'if {cond(r, names)} {{'] + body(r, names, indent + 1, depth - 1)
            if r.random() < .5:
                lines += [pad + '} else {'] + body(r, names, indent + 1, depth - 1)
            lines.append(pad + '}')
        else:
            count = f'i{indent}{k}'
            lines += [pad + f'loop {count} in 0..{r.randint(2, 5)} {{'] + body(r, names + [count], indent + 1, depth - 1) + [pad + '}']
    return lines


def said(args, cwd):
    p = subprocess.run(args, cwd=cwd, capture_output=True, encoding='utf-8', errors='replace', timeout=300)
    return p.returncode, p.stdout, p.stderr


def program(r, strata, work):
    """The source, and how many lines of it are the functions'."""
    src, generic = '', []
    for k in range(r.randint(2, 3)):
        generic.append(r.random() < .2)
        names, more = ('[T]', ', t: T') if generic[k] else ('', '')
        src += f'fn f{k}{names}(a: i64, b: i64{more}) -> i64 {{\n    var acc: i64 = a\n' + '\n'.join(body(r, ['a', 'b', 'acc'], 1, 2)) + '\n    return acc\n}\n\n'
    tests, called = '', set()
    for k in range(r.randint(2, 4)):
        f = r.randrange(len(generic))
        call = f'f{f}({r.randint(-9, 9)}, {r.randint(-9, 60)}{", 1 as u8" if generic[f] else ""})'
        with open(os.path.join(work, 'v.str'), 'w', newline='\n') as out:
            out.write('use std.fmt\n\n' + src + 'fn main() {\n    fmt.println("{}", ' + call + ')\n}\n')
        rc, out, err = said([strata, 'run', '--debug', 'v.str'], work)
        if rc and 'stopped' not in err:
            if 'overflow' in err:
                continue
            return None, err
        called.add(f'f{f}')
        gives = out.strip()
        if rc:
            tests += f'test "t{k}" expects panic("stopped") {{\n    let _ = {call}\n}}\n\n'
        elif r.random() < .7:
            tests += f'test "t{k}" {{\n    assert({call} == {gives})\n}}\n\n'
        else:
            tests += f'test "t{k}" {{\n    let v = {call}\n    assert(v % 2 == {gives} % 2)\n}}\n\n'
    return (src + 'fn main() {}\n\n' + tests, src.count('\n'), called) if tests else None, ''


def changes(text, ends, called):
    """Every change a line shows once: its line, how the report says it, and the line with it made."""
    lines, unused = text.split('\n'), False
    for n in range(1, ends + 1):
        line = lines[n - 1]
        if start := re.match(r'fn (f\d)(\[T\])?', line):
            unused = bool(start[2]) and start[1] not in called
        parts = [(m.start(), m.group()) for m in re.finditer(r'\|\||&&|->|<=|>=|==|!=|[<>+*-]|(?<![\w.])\d+(?![\w.])', line)]
        for at, was in parts:
            now = str(int(was) + 1) if was.isdigit() else CHANGES.get(was)
            if now and not unused and sum(w == was for _, w in parts) == 1:
                yield n, f'`{was}` became `{now}`', line[:at] + now + line[at + len(was):]


def check(r, strata, rails):
    with tempfile.TemporaryDirectory(prefix='strata_check_', ignore_cleanup_errors=True) as work:
        made, why = program(r, strata, work)
        if not made:
            return why and f'does not run: {why[:300]}', why, 0
        text, ends, called = made
        path = os.path.join(work, 'm.str')

        def write(lines):
            with open(path, 'w', newline='\n') as f:
                f.write(lines)
        write(text)
        rc, out, err = said([rails, '--mutate', '--json', 'm.str'], work)
        try:
            report = json.loads(out)
        except ValueError:
            return f'no report: {(out + err)[:300]}', text, 0
        if report['failing']:
            return f'tests that pass are said to fail: {report["failing"]}', text, 0
        missed = {(p['line'], p['change']) for kind in ('survived', 'unreached') for p in report[kind]}
        tried = list(changes(text, ends, called))
        r.shuffle(tried)
        lines = text.split('\n')
        for n, change, line in tried[:TRIED]:
            write('\n'.join(lines[:n - 1] + [line] + lines[n:]))
            rc, out, err = said([strata, 'test', '--no-cache', '--debug', 'm.str'], work)
            # What the changed operation itself runs over, rails lets go round.
            if 'overflow' in out + err or 'test result' not in out + err:
                continue
            if (rc == 0) != ((n, change) in missed):
                return f'line {n}, {change}: the tests {"pass" if rc == 0 else "fail"}, but it is said to be {"noticed" if rc == 0 else "not noticed"}', text, 0
        return None, text, len(tried[:TRIED])


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata', help='the compiler, with strata-rails beside it')
    ap.add_argument('--count', type=int, default=16)
    ap.add_argument('--seed', type=int, default=7270)
    ap.add_argument('--out', default='fuzz_failures', help='where a failing program is saved')
    a = ap.parse_args()
    strata = os.path.abspath(a.strata)
    rails = os.path.join(os.path.dirname(strata), 'strata-rails.exe')
    r = random.Random(a.seed)
    failures = 0
    for k in range(a.count):
        bad, text, _ = check(r, strata, rails)
        if bad:
            failures += 1
            os.makedirs(a.out, exist_ok=True)
            path = os.path.join(a.out, f'mutate{k}.str')
            with open(path, 'w', newline='\n', encoding='utf-8') as f:
                f.write(text)
            print(f'mutate{k}: {bad} (source: {path})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
