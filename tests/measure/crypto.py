"""How large and how fast `kit.crypto` is.

    python tests/measure/crypto.py <strata.exe> sizes
        a program for each thing of the kit that calls it alone: how many bytes it is more than an empty one, and which
        modules are in it. Exits with 1 if one is larger than its mark below or holds what it should not.
    python tests/measure/crypto.py <strata.exe> speed [zig.exe] [openssl]
        `crypto.str` beside `crypto.zig` and, with that word, what `openssl speed` says, which takes half a minute more

It writes into a temporary folder alone.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

# The lengths `openssl speed` is asked for, a second each.
OPENSSL = (16, 1024, 16384)

HERE = os.path.dirname(os.path.abspath(__file__))

HEAD = 'var D: [400]u8 = [1; 400]\nvar E: [600]u8 = [1; 600]\nvar K: [32]u8 = [1; 32]\nup fn main() -> i64 {\n'
# What it is, its modules, what `main` does, the most bytes it may add, and what of the kit may be in it.
ALONE = [
    ('raw/aegis: seal', ['kit.crypto.raw.aegis'], 'return aegis.seal(&K, &K, D[0..8], D[..], D[..])[0] as i64', 2048, ['aegis']),
    ('raw/aegis: open', ['kit.crypto.raw.aegis'], 'return if aegis.open(&K, &K, D[0..8], D[0..300], D[300..332], D[..]) { 1 } else { 0 }', 3584, ['aegis']),
    ('raw/aes: Gcm.seal', ['kit.crypto.raw.aes'], 'var g = aes.Gcm.new(K[..])\n return g.seal(^K[0] as *[12]u8, D[0..8], D[..], D[..])[0] as i64', 6656, ['aes', 'wipe']),
    ('raw/aes: CBC both ways', ['kit.crypto.raw.aes'], 'var k = aes.Key.new(K[..])\n var b = k.back()\n k.cbc(^E[0] as *[16]u8, D[..])\n b.cbc(^E[0] as *[16]u8, D[..])\n return D[0] as i64', 4096, ['aes', 'wipe']),
    ('locks: a key there and back', ['kit.crypto.locks'], 'var t = locks.Tools { }\n t.key(K[..])\n t.encrypt(D[..])\n t.decrypt(D[..])\n return D[0] as i64', 4096, ['aes', 'locks', 'sha1', 'wipe']),
    ('raw/x25519: public', ['kit.crypto.raw.x25519'], 'return x25519.public(&K)[0] as i64', 6144, ['field', 'wipe', 'x25519']),
    ('raw/blake2: sum', ['kit.crypto.raw.blake2'], 'return blake2.sum[32](D[..], "")[0] as i64', 3584, ['blake2', 'wipe']),
    ('raw/blake3: sum', ['kit.crypto.raw.blake3'], 'return blake3.sum[32](D[..])[0] as i64', 8192, ['blake3', 'wipe']),
    ('raw/sha3: sum', ['kit.crypto.raw.sha3'], 'return sha3.sum[32](D[..])[0] as i64', 4608, ['sha3', 'wipe']),
    ('raw/sha1: sum', ['kit.crypto.raw.sha1'], 'return sha1.sum(D[..])[0] as i64', 3072, ['sha1']),
    ('raw/hkdf: derive', ['kit.crypto.raw.hkdf'], 'hkdf.derive(K[..], K[..], "a", D[..])\n return D[0] as i64', 6144, ['hkdf', 'wipe']),
    ('raw/nist: Key.read and sign', ['kit.crypto.raw.nist'], 'var k = nist.Key.read[nist.P256](D[..]) catch { return 1 }\n return k.sign(D[..])[0] as i64', 9216, ['cng', 'der', 'nist', 'wipe']),
    ('raw/nist: Public.of, right', ['kit.crypto.raw.nist'], 'var k = nist.Public.of[nist.P256](D[0..65]) catch { return 1 }\n return if k.right(D[..], D[0..64]) { 1 } else { 0 }', 5632, ['cng', 'der', 'nist', 'wipe']),
    ('raw/rsa: Public.read, right', ['kit.crypto.raw.rsa'], 'var k = rsa.Public.read(D[..]) catch { return 1 }\n return if k.right_pkcs1[rsa.SHA256](D[..], D[0..256]) { 1 } else { 0 }', 9728, ['cng', 'der', 'rsa', 'wipe']),
    ('token: sign_hs256', ['std.mem', 'kit.crypto.token'], 'var a = mem.Arena.pages(8192)\n return token.sign_hs256("{}", K[..], "", &a).len', 10752, ['token']),
    ('token: check_hs256', ['std.mem', 'kit.crypto.token'], 'var a = mem.Arena.pages(8192)\n let t = token.check_hs256(D[..] as str, K[..], token.Want {}, &a) catch { return 1 }\n return t.len', 17408, ['token']),
    ('token: check_eddsa', ['std.mem', 'kit.crypto.token'], 'var a = mem.Arena.pages(8192)\n let t = token.check_eddsa(D[..] as str, &K, token.Want {}, &a) catch { return 1 }\n return t.len', 37376, ['field', 'sign', 'token', 'wipe']),
    ('token: check_es256', ['std.mem', 'kit.crypto.token', 'kit.crypto.raw.nist'], 'var a = mem.Arena.pages(8192)\n var k = nist.Public.of[nist.P256](D[0..65]) catch { return 2 }\n let t = token.check_es256(D[..] as str, &k, token.Want {}, &a) catch { return 1 }\n return t.len', 17920, ['nist', 'token', 'wipe']),
    ('token: check_rs256', ['std.mem', 'kit.crypto.token', 'kit.crypto.raw.rsa'], 'var a = mem.Arena.pages(8192)\n var k = rsa.Public.of(D[..], D[0..3]) catch { return 2 }\n let t = token.check_rs256(D[..] as str, &k, token.Want {}, &a) catch { return 1 }\n return t.len', 19456, ['rsa', 'token', 'wipe']),
    ('otp: check', ['kit.crypto.otp'], 'var k = otp.Key.of(K[..])\n return if k.check("123456", 0, 0) == null { 1 } else { 0 }', 10240, ['otp', 'sha1', 'wipe']),
    ('otp: Address there and back', ['std.mem', 'kit.crypto.otp'], 'var m = mem.Arena.pages(8192)\n var a = otp.Address.read(D[..] as str, &m) catch { return 1 }\n return a.text(&m).len', 22016, ['otp', 'wipe']),
    ('raw/chacha: seal', ['kit.crypto.raw.chacha'], 'let t = chacha.seal(&K, ^E[0] as *[12]u8, D[0..0], D[..], D[..])\n return t[0] as i64', 6144, ['chacha', 'wipe']),
    ('raw/chacha: seal and open', ['kit.crypto.raw.chacha'], 'let t = chacha.seal(&K, ^E[0] as *[24]u8, D[0..0], D[..], D[..])\n return if chacha.open(&K, ^E[0] as *[24]u8, D[0..0], D[..], t[..], D[..]) { 1 } else { 0 }', 7168, ['chacha', 'wipe']),
    ('box: seal', ['std.mem', 'kit.crypto.box'], 'var a = mem.Arena.pages(8192)\n let s = box.seal(&K, D[..], D[0..4], D[0..0], &a) catch { return 1 }\n return s.len', 23552, ['box', 'chacha', 'field', 'wipe', 'x25519']),
    ('box: seal and open', ['std.mem', 'kit.crypto.box'], 'var a = mem.Arena.pages(8192)\n var k = box.X25519.new()\n let s = box.seal(&k.public, D[..], D[0..4], D[0..0], &a) catch { return 1 }\n let t = box.open(&k, s, D[0..4], D[0..0], &a) catch { return 2 }\n return t.len', 25600, ['box', 'chacha', 'field', 'wipe', 'x25519']),
    ('raw/mlkem: Key.of', ['kit.crypto.raw.mlkem'], 'let k = mlkem.Key.of[mlkem.K768](^E[0] as *[64]u8)\n return k.public.bytes[0] as i64', 18944, ['mlkem', 'sha3', 'wipe']),
    ('raw/mlkem: encapsulate', ['kit.crypto.raw.mlkem'], 'var k = mlkem.Public.of[mlkem.K768](D[..]) catch { return 1 }\n return k.encapsulate().secret[0] as i64', 23552, ['mlkem', 'sha3', 'wipe']),
    ('raw/mlkem: all of it', ['kit.crypto.raw.mlkem'], 'var k = mlkem.Key.of[mlkem.K768](^E[0] as *[64]u8)\n let w = k.public.encapsulate()\n return k.decapsulate(&w.sealed)[0] as i64', 27648, ['mlkem', 'sha3', 'wipe']),
    ('raw/mldsa: Key.of and sign', ['kit.crypto.raw.mldsa'], 'var k = mldsa.Key.of(^E[0] as *[32]u8)\n return k.sign(D[..], "")[0] as i64', 31744, ['mldsa', 'sha3', 'wipe']),
    ('raw/mldsa: Public.of, right', ['kit.crypto.raw.mldsa'], 'var k = mldsa.Public.of(D[..]) catch { return 1 }\n return if k.right(D[..], E[..], "") { 1 } else { 0 }', 15360, ['mldsa', 'sha3', 'wipe']),
    ('password: hash and check', ['std.mem', 'kit.crypto.password'], 'var a = mem.Arena.pages(8192)\n let c = password.Cost {}\n return if password.check("a", password.hash("a", c, &a), c) == password.Answer.Right { 1 } else { 0 }', 15360, ['blake2', 'password', 'wipe']),
    ('sign: Key.of and sign', ['kit.crypto.sign'], 'var k = sign.Key.of(&K)\n return k.sign(D[..])[0] as i64', 24064, ['field', 'sign', 'wipe']),
    ('sign: right', ['kit.crypto.sign'], 'return if sign.right(&K, D[..], D[0..64]) { 1 } else { 0 }', 24576, ['field', 'sign', 'wipe']),
    ('seal: seal and open', ['kit.crypto.seal'],
     'var k = seal.Key.new()\n let s = seal.seal_into(&k, D[..], D[0..8], E[..])\n let t = seal.open_into(&k, s, D[0..8], D[..]) catch { return 1 }\n return t[0] as i64', 5632, ['aegis', 'seal']),
]


def build(strata, folder, name, text):
    path = os.path.join(folder, name + '.str')
    with open(path, 'w', encoding='utf-8') as f:
        f.write(text)
    p = subprocess.run([strata, 'build', path, '-o', path[:-3] + 'exe'], capture_output=True, encoding='utf-8', errors='replace')
    if p.returncode:
        sys.exit(f'{name}: {p.stdout}{p.stderr}')
    return path


def sizes(strata, folder):
    empty = os.path.getsize(build(strata, folder, 'empty', HEAD + 'return D[0] as i64\n}\n')[:-3] + 'exe')
    print(f'an empty program: {empty} bytes')
    wrong = False
    root = os.path.join(HERE, '..', '..', 'kit', 'crypto')
    kit = {f[:-4] for d in (root, os.path.join(root, 'raw')) for f in os.listdir(d) if f.endswith('.str')}
    for i, (what, modules, body, most, may) in enumerate(ALONE):
        path = build(strata, folder, f'alone{i}', ''.join(f'use {m}\n' for m in modules) + HEAD + body + '\n}\n')
        more = os.path.getsize(path[:-3] + 'exe') - empty
        ours = set()
        for line in subprocess.run([strata, 'disasm', path, '--lines'], capture_output=True, encoding='utf-8', errors='replace').stdout.splitlines():
            m = re.match(r'\s*; (\w+)\.str:', line)
            if m and m[1] in kit:
                ours.add(m[1])
        extra = sorted(ours - set(may))
        note = '' if more <= most else f'   MORE THAN {most}'
        note += f'   HOLDS {", ".join(extra)}' if extra else ''
        wrong |= bool(note)
        print(f'{what:28} +{more:6}   {", ".join(sorted(ours))}{note}')
    return 1 if wrong else 0


def speed(strata, folder, zig):
    def lines(command):
        p = subprocess.run(command, capture_output=True, encoding='utf-8', errors='replace')
        return dict(((a, int(n)), float(t)) for a, n, t in re.findall(r'^(\w+) (\d+) ([\d.]+)\s*$', p.stdout + p.stderr, re.M))
    path = os.path.join(folder, 'speed.exe')
    subprocess.run([strata, 'build', os.path.join(HERE, 'crypto.str'), '-o', path], check=True, stdout=subprocess.DEVNULL)
    ours, theirs = lines([path]), {}
    if zig:
        other = os.path.join(folder, 'zig.exe')
        subprocess.run([zig, 'build-exe', os.path.join(HERE, 'crypto.zig'), '-O', 'ReleaseFast', '-mcpu=x86_64_v3+aes+pclmul', '-femit-bin=' + other], check=True, cwd=folder)
        theirs = lines([other])
    others = {}
    if 'openssl' in sys.argv[3:] and shutil.which('openssl'):
        # Its own measure, a second for each length.
        def ask(name, *how):
            for n in OPENSSL:
                p = subprocess.run(['openssl', 'speed', '-seconds', '1', '-bytes', str(n), '-mr', *how], capture_output=True, encoding='utf-8', errors='replace')
                m = re.search(r'^\+F:.*:([\d.]+)\s*$', p.stdout, re.M)
                if m:
                    others[(name, n)] = round(n / float(m[1]) * 1e9, 1)
        for name, how in (('gcm', ['-evp', 'aes-256-gcm']), ('ctr', ['-evp', 'aes-256-ctr']), ('cbc', ['-evp', 'aes-256-cbc']), ('cbc_back', ['-decrypt', '-evp', 'aes-256-cbc']), ('chacha', ['-evp', 'chacha20-poly1305']), ('blake2b', ['blake2b512']), ('sha3', ['sha3-256']), ('sha1', ['sha1'])):
            ask(name, *how)
        # Signing and looking at it, or an exchange alone.
        for names, what, line, n in (
            (('x25519',), 'ecdhx25519', r'\(X25519\)\s+\S+\s+([\d.]+)', 32),
            (('p256_shared',), 'ecdhp256', r'\(nistp256\)\s+\S+\s+([\d.]+)', 65),
            (('sign', 'right'), 'ed25519', r'\(Ed25519\)\s+\S+\s+\S+\s+([\d.]+)\s+([\d.]+)', 100),
            (('p256_sign', 'p256_right'), 'ecdsap256', r'\(nistp256\)\s+\S+\s+\S+\s+([\d.]+)\s+([\d.]+)', 100),
            (('p384_sign', 'p384_right'), 'ecdsap384', r'\(nistp384\)\s+\S+\s+\S+\s+([\d.]+)\s+([\d.]+)', 100),
            (('rsa_sign', 'rsa_right'), 'rsa2048', r'^rsa\s+2048 bits\s+\S+\s+\S+\s+\S+\s+\S+\s+([\d.]+)\s+([\d.]+)', 100),
        ):
            p = subprocess.run(['openssl', 'speed', '-seconds', '1', what], capture_output=True, encoding='utf-8', errors='replace')
            m = re.search(line, p.stdout, re.M)
            for i, name in enumerate(names):
                if m:
                    others[(name, n)] = round(1e9 / float(m[i + 1]), 1)
        for n in (768, 1024):
            p = subprocess.run(['openssl', 'speed', '-seconds', '1', f'ML-KEM-{n}'], capture_output=True, encoding='utf-8', errors='replace')
            m = re.search(rf'^\s*ML-KEM-{n}\s+\S+\s+\S+\s+\S+\s+([\d.]+)\s+([\d.]+)\s+([\d.]+)', p.stdout, re.M)
            for i, name in enumerate(('mlkem_key', 'mlkem_wrap', 'mlkem_open')):
                if m:
                    others[(name, n)] = round(1e9 / float(m[i + 1]), 1)
    print(f'{"":14}{"bytes":>9}{"ns":>12}{"MB/s":>8}{"Zig ns":>12}{"OpenSSL ns":>12}')
    for (name, n), t in ours.items():
        z = theirs.get((name, n))
        print(f'{name:14}{n:>9}{t:>12.1f}{n / t * 1e3 if n else 0:>8.0f}{z if z else "":>12}{others.get((name, n), ""):>12}')
    return 0


if __name__ == '__main__':
    if len(sys.argv) < 3 or sys.argv[2] not in ('sizes', 'speed'):
        sys.exit(__doc__)
    folder = tempfile.mkdtemp(prefix='strata_crypto_')
    try:
        strata = os.path.abspath(sys.argv[1])
        sys.exit(sizes(strata, folder) if sys.argv[2] == 'sizes' else speed(strata, folder, next((a for a in sys.argv[3:] if a != 'openssl'), shutil.which('zig'))))
    finally:
        shutil.rmtree(folder, ignore_errors=True)
