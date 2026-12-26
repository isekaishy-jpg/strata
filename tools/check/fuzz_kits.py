"""Fuzzer for `strata kit pack` and `install` and what a program takes from the store
(`src/project/store.rs`): random families of kits and megakits, each needing others whole or by
member, some at two versions, packed, installed into the store or an empty one, and used by programs
that are run where they were written and, packed, where nothing else is installed. A model says which
must be refused, and what each program gives."""
import argparse
import os
import random
import shutil
import subprocess
import sys
import tempfile


def base(name):
    return name.split('.')[0]


def member(name):
    """The member a name is of, '' for a kit that is no megakit."""
    return name.split('.')[1] if '.' in name else ''


class Wrong(Exception):
    pass


class Family:
    """`kits` has, by name and version, whether it is a megakit, its dependencies, and its members (one
    named '' for a plain kit), each with the siblings and the outside modules it imports and a number."""

    def __init__(self, strata, rng, root):
        self.strata, self.r, self.root, self.kits, self.log = strata, rng, root, {}, []

    def put(self, path, text):
        path = os.path.join(self.root, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, 'w', encoding='utf-8', newline='\n') as f:
            f.write(text)

    def run(self, folder, store, *args):
        env = dict(os.environ, STRATA_KITSTORE=os.path.join(self.root, store))
        r = subprocess.run([self.strata, *args], cwd=os.path.join(self.root, folder), env=env, capture_output=True, encoding='utf-8', errors='replace', timeout=120)
        self.log.append(f'{folder}, store {store}: strata {" ".join(args)} gave {r.returncode}\n{r.stdout}{r.stderr}')
        return r.returncode, r.stdout + r.stderr

    def need(self, holds, what):
        if not holds:
            raise Wrong(what)

    def brings(self, wanted):
        """The version of each kit that `wanted` brings, or None where one is wanted at two."""
        seen, versions, queue = set(), {}, list(wanted)
        while queue:
            name, version = queue.pop(0)
            if (name, version) in seen:
                continue
            seen.add((name, version))
            if versions.setdefault(base(name), version) != version:
                return None
            kit = self.kits[base(name), version]
            if '.' not in name:
                queue += kit['deps']
                continue
            take = [member(name)]
            for m in take:
                take += [s for s in kit['members'][m]['siblings'] if s not in take]
            used = {base(u) for m in take for u in kit['members'][m]['uses']}
            queue += [d for d in kit['deps'] if base(d[0]) in used]
        return versions

    def value(self, versions, name):
        """What the module `name` gives."""
        m = self.kits[base(name), versions[base(name)]]['members'][member(name)]
        return (m['number'] + sum(self.value(versions, f'{base(name)}.{s}') for s in m['siblings']) + sum(self.value(versions, u) for u in m['uses'])) % 100

    def importable(self, deps):
        names = set()
        for name, version in deps:
            kit = self.kits[base(name), version]
            names |= {f'{name}.{m}' for m in kit['members']} if kit['mega'] and '.' not in name else {name}
        return sorted(names)

    def dependencies(self, most):
        deps = {}
        for _ in range(self.r.randint(0, most) if self.kits else 0):
            name, version = self.r.choice(sorted(self.kits))
            kit = self.kits[name, version]
            whole = not kit['mega'] or self.r.random() < 0.3
            deps[name if whole else f'{name}.{self.r.choice(sorted(kit["members"]))}'] = version
        return sorted(deps.items())

    def manifest(self, name, version, kind, deps):
        text = f'[package]\nname = "{name}"\nkind = "{kind}"\n' + (f'version = "{version}"\n' if version else '')
        return text + ('[dependencies]\n' + ''.join(f'"{n}" = "{v}"\n' for n, v in deps) if deps else '')

    def module(self, head, number, imports):
        uses = ''.join(f'use kit.{name}.core as m{i}\n' for i, name in enumerate(imports))
        return f'{uses}\n{head} -> i64 {{\n    return ({" + ".join([str(number)] + [f"m{i}.n()" for i in range(len(imports))])}) % 100\n}}\n'

    def kit(self, i):
        r = self.r
        name, version, folder = f'k{r.choice([i, max(0, i - 1)])}', f'{i}.0', f'kit{i}'
        deps = [d for d in self.dependencies(3) if base(d[0]) != name]
        can, mega, members = self.importable(deps), r.random() < 0.6, {}
        for m in [f'm{j}' for j in range(r.randint(1, 4))] if mega else ['']:
            siblings = r.sample(sorted(members), r.randint(0, min(2, len(members))))
            members[m] = {'siblings': siblings, 'uses': r.sample(can, r.randint(0, min(2, len(can)))), 'number': r.randint(0, 40)}
        workspace = '[workspace]\nmembers = [' + ', '.join(f'"{m}"' for m in members) + ']\n' if mega else ''
        self.put(f'{folder}/strata.toml', self.manifest(name, version, 'megakit' if mega else 'kit', deps) + workspace)
        for m, has in members.items():
            at = f'{folder}/{m}' if mega else folder
            if mega:
                self.put(f'{at}/strata.toml', self.manifest(m, '', 'kit', []))
            self.put(f'{at}/src/core.str', self.module('up fn n()', has['number'], [f'{name}.{s}' for s in has['siblings']] + has['uses']))
        self.kits[name, version] = {'mega': mega, 'deps': deps, 'members': members}
        fits = self.brings([(name, version)]) is not None
        code, said = self.run(folder, 'store', 'kit', 'pack', '-o', f'../packed{i}')
        self.need((code == 0) == fits, f'kit {name} {version} is {"to be packed" if fits else "of two versions of one kit"}, and pack gave {code}')
        if not fits:
            self.need('one version of a kit' in said, f'kit {name} {version} was refused for something else')
            del self.kits[name, version]
            return
        for store in [f'empty{i}', 'store'] if r.random() < 0.5 else ['store']:
            self.need(self.run(f'packed{i}', store, 'kit', 'install')[0] == 0, f'kit {name} {version} is not installed as it was packed')

    def program(self, i):
        deps, folder = self.dependencies(4), f'app{i}'
        can = self.importable(deps)
        uses = self.r.sample(can, self.r.randint(0, min(3, len(can))))
        self.put(f'{folder}/strata.toml', self.manifest('app', '1', 'exe', deps))
        self.put(f'{folder}/src/main.str', self.module('up fn main()', 1, uses))
        versions = self.brings(deps)
        code, said = self.run(folder, 'store', 'run')
        if versions is None:
            self.need(code == 1 and 'one version of a kit' in said, f'{folder} takes two versions of one kit, and run gave {code}')
            return
        want = (1 + sum(self.value(versions, u) for u in uses)) % 100
        self.need(code == want and not said.strip(), f'{folder} gave {code}, not {want}')
        self.need(self.run(folder, 'store', 'kit', 'pack', '-o', f'../sent{i}')[0] == 0, f'{folder} is not packed')
        if deps:
            self.need(self.run(f'sent{i}', f'there{i}', 'kit', 'install')[0] == 0, f'{folder} is not installed as it was packed')
        code = self.run(f'sent{i}', f'there{i}', 'run')[0]
        self.need(code == want, f'{folder} gave {code} where it was sent, not {want}')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('strata')
    ap.add_argument('--count', type=int, default=60)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default='target/checkpoint/fuzz_kits')
    a = ap.parse_args()
    failures = 0
    for it in range(a.count):
        with tempfile.TemporaryDirectory(prefix='strata_kits_', ignore_cleanup_errors=True) as root:
            family = Family(os.path.abspath(a.strata), random.Random(f'{a.seed}/{it}'), root)
            try:
                for i in range(family.r.randint(2, 6)):
                    family.kit(i)
                for i in range(3):
                    family.program(i)
            except (Wrong, subprocess.TimeoutExpired) as e:
                failures += 1
                saved = os.path.join(a.out, f'kits{a.seed}_{it}')
                shutil.copytree(root, saved, dirs_exist_ok=True)
                with open(os.path.join(saved, 'log.txt'), 'w', encoding='utf-8') as f:
                    f.write('\n'.join(family.log))
                print(f'kits{it}: {e} (all of it: {saved})', flush=True)
    print(f'done {a.count}, failures {failures}', flush=True)
    return 1 if failures else 0


if __name__ == '__main__':
    sys.exit(main())
