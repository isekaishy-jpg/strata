"""Whether `kit.compress.patch` agrees with a second implementation, byte for byte. From the repository's folder:

    python tests/measure/patches.py [strata.exe]

There is neither `bsdiff` nor `xdelta3` on this machine, so both formats are here once more by the letter of their descriptions: RFC 3284,
and for what `xdelta3` adds to it (a checksum, parts packed with LZMA, a note at the front) its sources. The patches made here use all there
is: every code at random, runs, copies that go on into what they write, windows that refer to the new version. LZMA is the reference's own
library, from Git for Windows, used as `xdelta3` uses it. It ends with 1 if anything differs."""
import bz2, ctypes, os, random, struct, subprocess, sys, tempfile, zlib

R = random.Random(3)
STRATA = sys.argv[1] if len(sys.argv) > 1 else r"target\release\strata.exe"

def signed(x): return struct.pack("<Q", x if x >= 0 else 1 << 63 | -x)
def plain(b): x = struct.unpack("<Q", b)[0]; return x if x < 1 << 63 else -(x & (1 << 63) - 1)

def bsdiff_apply(old, p):
    assert p[:8] == b"BSDIFF40"
    a, b, n = (plain(p[i:i + 8]) for i in (8, 16, 24))
    steps, added, extra = bz2.decompress(p[32:32 + a]), bz2.decompress(p[32 + a:32 + a + b]), bz2.decompress(p[32 + a + b:])
    out = bytearray(); pos = i = j = 0
    for k in range(0, len(steps), 24):
        add, copy, go = (plain(steps[k + 8 * m:k + 8 * m + 8]) for m in range(3))
        out += bytes((x + (old[pos + m] if 0 <= pos + m < len(old) else 0)) & 255 for m, x in enumerate(added[i:i + add]))
        i += add; pos += add + go; out += extra[j:j + copy]; j += copy
    assert len(out) == n and i == len(added) and j == len(extra)
    return bytes(out)

# Steps to anywhere, also to before the old version and behind it.
def bsdiff_make(old, new):
    steps, added, extra, at, pos = b"", b"", b"", 0, 0
    while at < len(new):
        add = min(R.randrange(3000), len(new) - at); copy = min(R.randrange(300), len(new) - at - add); go = R.randrange(-2000, 2000)
        added += bytes((new[at + m] - (old[pos + m] if 0 <= pos + m < len(old) else 0)) & 255 for m in range(add))
        extra += new[at + add:at + add + copy]; steps += signed(add) + signed(copy) + signed(go); at += add + copy; pos += add + go
    s, a, e = (bz2.compress(x, R.randrange(1, 10)) for x in (steps, added, extra))
    return b"BSDIFF40" + signed(len(s)) + signed(len(a)) + signed(len(new)) + s + a + e

# ---------------------------------------------------------------------------

def table():
    t = [((2, 0, 0), None)] + [((1, n, 0), None) for n in range(18)]
    for m in range(9): t += [((3, 0, m), None)] + [((3, n, m), None) for n in range(4, 19)]
    for m in range(6): t += [((1, a, 0), (3, c, m)) for a in range(1, 5) for c in range(4, 7)]
    for m in range(6, 9): t += [((1, a, 0), (3, 4, m)) for a in range(1, 5)]
    return t + [((3, 4, m), (1, 1, 0)) for m in range(9)]
TABLE = table(); assert len(TABLE) == 256
CODE = {t: i for i, t in enumerate(TABLE)}

def number(x):
    out = [x & 127]; x >>= 7
    while x: out.insert(0, x & 127 | 128); x >>= 7
    return bytes(out)
class In:
    def __init__(s, b): s.b, s.at = b, 0
    def byte(s): s.at += 1; return s.b[s.at - 1]
    def number(s):
        x = 0
        while 1:
            b = s.byte(); x = x << 7 | b & 127
            if b < 128: return x
    def take(s, n): s.at += n; assert s.at <= len(s.b); return s.b[s.at - n:s.at]

def vcdiff_apply(old, p):
    z = In(p); assert z.take(5) == b"\xD6\xC3\xC4\0\0"; out = b""
    while z.at < len(p):
        how = z.byte(); seg = b""
        if how & 3: n, pos = z.number(), z.number(); seg = (old if how & 1 else out)[pos:pos + n]; assert len(seg) == n
        z.number(); size = z.number(); assert z.byte() == 0
        parts = [z.number() for _ in range(3)]; sum = z.take(4) if how & 4 else None
        data, what, where = (In(z.take(n)) for n in parts); u = bytearray(seg); near = [0] * 4; k = 0; same = [0] * 768
        while what.at < len(what.b):
            for h in TABLE[what.byte()]:
                if not h: continue
                do, n, m = h; n = n or what.number()
                if do == 1: u += data.take(n)
                elif do == 2: u += data.take(1) * n
                else:
                    here = len(u)
                    a = where.number() if m == 0 else here - where.number() if m == 1 else near[m - 2] + where.number() if m < 6 else same[(m - 6) * 256 + where.byte()]
                    near[k] = a; k = (k + 1) % 4; same[a % 768] = a
                    for i in range(n): u.append(u[a + i])
        new = bytes(u[len(seg):]); assert len(new) == size and data.at == len(data.b) and where.at == len(where.b)
        assert sum is None or struct.unpack(">I", sum)[0] == zlib.adler32(new)
        out += new
    return out

class Stream(ctypes.Structure):
    _fields_ = [("next_in", ctypes.c_char_p), ("avail_in", ctypes.c_size_t), ("total_in", ctypes.c_uint64), ("next_out", ctypes.c_void_p), ("avail_out", ctypes.c_size_t),
                ("total_out", ctypes.c_uint64), ("more", ctypes.c_uint64 * 12)]
class Filter(ctypes.Structure): _fields_ = [("id", ctypes.c_uint64), ("options", ctypes.c_void_p)]
try:
    with os.add_dll_directory(r"C:\Program Files\Git\mingw64\bin"): LZMA = ctypes.CDLL(r"C:\Program Files\Git\mingw64\bin\liblzma-5.dll")
except OSError: LZMA = None; print("without the library for LZMA")
class Lzma:
    def __init__(s, preset):
        s.s = Stream(); s.o = ctypes.create_string_buffer(512); assert LZMA.lzma_lzma_preset(s.o, preset) == 0
        s.f = (Filter * 2)(Filter(0x21, ctypes.addressof(s.o)), Filter(2 ** 64 - 1, None)); assert LZMA.lzma_stream_encoder(ctypes.byref(s.s), s.f, 0) == 0
    def part(s, b):
        out = ctypes.create_string_buffer(len(b) * 2 + 1000); s.s.next_in, s.s.avail_in, s.s.next_out, s.s.avail_out = b, len(b), ctypes.addressof(out), len(out)
        while (r := LZMA.lzma_code(ctypes.byref(s.s), 1)) != 1: assert r == 0
        return number(len(b)) + out.raw[:len(out) - s.s.avail_out]

# A new version out of steps at random, and the patch that says them.
def vcdiff_make(old, windows, packed):
    note = R.random() < .3
    out = b"\xD6\xC3\xC4\0" + bytes([packed | note << 2]) + (b"\x02" if packed else b"") + (number(200) + b"n" * 200 if note else b"")
    packers = [Lzma(R.randrange(10)) for _ in range(3)] if packed else None; new = b""
    for _ in range(windows):
        how = R.choice([0, 1, 1, 2] if new else [0, 1, 1]) if old else 0; seg = pos = 0
        if how: src = old if how == 1 else new; pos = R.randrange(len(src)); seg = R.randrange(1, len(src) - pos + 1); u = bytearray(src[pos:pos + seg])
        else: u = bytearray()
        data, what, where = b"", b"", b""; near = [0] * 4; k = 0; same = [0] * 768; wait = None
        def half(do, n, m):
            nonlocal what, wait
            # Two in one byte where there is a code for them, sometimes not.
            if wait and R.random() < .8 and (wait, (do, n, m)) in CODE: what += bytes([CODE[wait, (do, n, m)]]); wait = None; return
            if wait: what += code(wait)
            wait = do, n, m
        def code(h): return bytes([CODE[h, None]]) if (h, None) in CODE and h[1] and R.random() < .9 else bytes([CODE[(h[0], 0, h[2]), None]]) + number(h[1])
        for _ in range(R.randrange(1, 400)):
            n = R.choice([1, 2, 3, 4, 5, 6, 17, 18, 19, R.randrange(1, 300), R.randrange(1, 9000) if R.random() < .1 else 7])
            do = R.choice([1, 1, 2, 3, 3, 3, 3]) if u else 1
            if do == 1: some = bytes(R.choice(b"abcdefgh") for _ in range(n)); data += some; u += some; half(1, n, 0)
            elif do == 2: b = bytes([R.randrange(256)]); data += b; u += b * n; half(2, n, 0)
            else:
                here = len(u); a = R.choice([R.randrange(here), max(here - R.randrange(1, 9), 0), min(R.choice(near) + R.randrange(50), here - 1), R.choice([x for x in same if x < here])])
                ways = [(0, number(a)), (1, number(here - a))] + [(2 + i, number(a - x)) for i, x in enumerate(near) if x <= a] + ([(6 + a % 768 // 256, bytes([a % 256]))] if same[a % 768] == a else [])
                ways = [w for w in ways if w[0] > 5] or ways if R.random() < .7 else ways
                m, w = R.choice(ways); where += w if m < 6 else bytes([a % 768 % 256]); near[k] = a; k = (k + 1) % 4; same[a % 768] = a
                for i in range(n): u.append(u[a + i])
                half(3, n, m)
        if wait: what += code(wait)
        part = bytes(u[seg:]); ind = 0; parts = [data, what, where]
        for i in range(3):
            if packed and parts[i] and R.random() < .8: parts[i] = packers[i].part(parts[i]); ind |= 1 << i
        sum = R.random() < .7; tail = number(len(part)) + bytes([ind]) + b"".join(number(len(x)) for x in parts) + (struct.pack(">I", zlib.adler32(part)) if sum else b"") + b"".join(parts)
        out += bytes([how | sum << 2]) + (number(seg) + number(pos) if how else b"") + number(len(tail)) + tail; new += part
    return new, out

def main():
    with tempfile.TemporaryDirectory() as d:
        exe = os.path.join(d, "p.exe"); subprocess.run([STRATA, "build", "tests/measure/patches.str", "-o", exe], check=True, stdout=subprocess.DEVNULL)
        lines, want, n = [], [], 0
        def file(b):
            nonlocal n; n += 1; p = os.path.join(d, str(n)); open(p, "wb").write(b); return p
        source = b"".join(open(os.path.join("src", f), "rb").read() for f in sorted(os.listdir("src")) if f.endswith(".rs"))[:400000]
        program = open(STRATA, "rb").read()[4096:404096]
        def changed(b):
            b = bytearray(b)
            for _ in range(R.randrange(1, 60)):
                at = R.randrange(len(b) + 1); k = R.randrange(4)
                if k == 0: b[at:at] = bytes(R.randrange(256) for _ in range(R.randrange(1, 90)))
                elif k == 1: del b[at:at + R.randrange(1, 900)]
                elif k == 2: b[at:at] = b[(q := R.randrange(len(b) + 1)):q + R.randrange(20000)]
                else: b[at:at + 400] = bytes(x + (i % 7 == 0) & 255 for i, x in enumerate(b[at:at + 400]))
            return bytes(b)
        for i in range(60):
            base = [source, program, b"", b"\0" * 5000, bytes(R.randrange(256) for _ in range(3000))][i % 5]
            at = R.randrange(max(len(base) // 2, 1)); old = base[at:at + R.choice([50, 5000, 100000, 200000])]; new = changed(old) if i % 7 else b""
            a, b = file(old), file(new)
            for kind, apply in (("bsdiff", bsdiff_apply), ("vcdiff", vcdiff_apply)):
                n += 1; to = os.path.join(d, str(n)); lines.append(f"make|{kind}|{a}|{b}|{to}"); want.append((kind + " made", lambda b, old=old, apply=apply: apply(old, b), new, to))
            n += 1; to = os.path.join(d, str(n)); lines.append(f"apply|bsdiff|{a}|{file(bsdiff_make(old, new))}|{to}"); want.append(("bsdiff applied", bytes, new, to))
            for packed in (0, 1) if LZMA else (0,):
                new2, p = vcdiff_make(old, R.randrange(1, 6), packed); n += 1; to = os.path.join(d, str(n))
                lines.append(f"apply|vcdiff|{a}|{file(p)}|{to}"); want.append(("vcdiff applied" + ", packed" * packed, bytes, new2, to))
        r = subprocess.run([exe, file("\n".join(lines).encode())], capture_output=True, text=True); print(r.stdout[:3000], r.stderr[:2000], end="")
        count, wrong = {}, 0
        for (name, look, right, path), line in zip(want, lines):
            count[name] = count.get(name, 0) + 1
            try: good = look(open(path, "rb").read()) == right
            except Exception as e: good = False; print(type(e).__name__, e)
            if not good: wrong += 1; print("wrong:", name, line[:200])
        print(", ".join(f"{v} {k}" for k, v in count.items()), "-", wrong, "of them wrong")
        return wrong > 0 or r.returncode != 0
if __name__ == "__main__": sys.exit(main())
