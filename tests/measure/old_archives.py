"""LHA and ARJ with every kind of packing, for `archive_files.py`: no program for Windows 10 that writes them is at hand. Written here by the
descriptions, with small packers that look for nothing clever. Whether they are right 7-Zip says, which unpacks them and compares the sums."""
import os, struct, zlib
from windows_images import codes, lengths

class Bits:
    "The highest bit first."
    def __init__(s): s.all = []
    def put(s, v, n):
        if n: s.all.append(format(v, f"0{n}b"))
    def bytes(s):
        b = "".join(s.all); b += "0" * (-len(b) % 8)
        return int(b, 2).to_bytes(len(b) // 8, "big") if b else b""

def paired(lens):
    c = codes(lens); return [c.get(s, (0, 0)) for s in range(len(lens))]

def steps(data, window, most, blanks):
    "A byte, or how far back and how long. In front of all stand blanks, where a format has them."
    front = 300 if blanks else 0; d = b" " * front + data; last, out, i, n = {}, [], front, len(d)
    for k in range(front - 2): last[d[k:k + 3]] = k
    while i < n:
        key = d[i:i + 3]; p = last.get(key) if len(key) == 3 else None; long = 0
        if p is not None and i - p <= window:
            low, long = 3, min(most, n - i)
            while low < long:
                m = (low + long + 1) // 2
                if d[p:p + m] == d[i:i + m]: low = m
                else: long = m - 1
        if long >= 3: out.append((i - p, long))
        else: out.append(d[i]); long = 1
        for k in range(i, i + long): last[d[k:k + 3]] = k
        i += long
    return out

def by_codes(data, window, fars, wide, blanks):
    b = Bits()
    def few(lens, bits, gap):
        some = [i for i, l in enumerate(lens) if l]
        if len(some) == 1: b.put(0, bits); b.put(some[0], bits); return
        n = some[-1] + 1; b.put(n, bits); i = 0
        while i < n:
            l = lens[i]; i += 1
            if l < 7: b.put(l, 3)
            else: b.put((1 << (l - 3)) - 2, l - 3)
            if gap and i == 3:
                k = 0
                while k < 3 and i < len(lens) and not lens[i]: i += 1; k += 1
                b.put(k, 2)
    def made(often, most):
        some = [i for i, f in enumerate(often) if f]
        if not some: some = [0]; often = [1] + often[1:]
        if len(some) == 1: return [int(i == some[0]) for i in range(len(often))], [(0, 0)] * len(often)
        lens = lengths(often, most); return lens, paired(lens)
    all = steps(data, window, 256, blanks)
    for at in range(0, len(all), 20000):
        part = all[at:at + 20000]; main, far = [0] * 510, [0] * fars
        for t in part:
            if type(t) is int: main[t] += 1
            else: main[t[1] + 253] += 1; far[(t[0] - 1).bit_length()] += 1
        (ml, mc), (fl, fc) = made(main, 16), made(far, 16); some = [i for i, l in enumerate(ml) if l]
        b.put(len(part), 16)
        if len(some) == 1: b.put(0, 5); b.put(0, 5); b.put(0, 9); b.put(some[0], 9)
        else:
            n = some[-1] + 1; says, i = [], 0
            while i < n:
                if ml[i]: says.append((ml[i] + 2, 0, 0)); i += 1; continue
                k = 1
                while not ml[i + k]: k += 1
                i += k
                if k < 3: says += [(0, 0, 0)] * k
                elif k < 19: says.append((1, k - 3, 4))
                elif k == 19: says += [(0, 0, 0), (1, 15, 4)]
                else: says.append((2, k - 20, 9))
            often = [0] * 19
            for s, _, _ in says: often[s] += 1
            sl, sc = made(often, 16); few(sl, 5, True); b.put(n, 9)
            for s, x, k in says: b.put(*sc[s]); b.put(x, k)
        few(fl, wide, False)
        for t in part:
            if type(t) is int: b.put(*mc[t]); continue
            b.put(*mc[t[1] + 253]); f = t[0] - 1; k = f.bit_length(); b.put(*fc[k])
            if k > 1: b.put(f - (1 << (k - 1)), k - 1)
    return b.bytes()

def by_tree(data):
    "`lh1`, as Yoshizaki's LZHUF of 1988 has it."
    N, T = 314, 627; R = T - 1
    freq = [1] * N + [0] * (T - N) + [0xffff]; son = [i + T for i in range(N)] + [0] * (T - N); up = [0] * T + list(range(N)); i = 0
    for j in range(N, T): freq[j] = freq[i] + freq[i + 1]; son[j] = i; up[i] = up[i + 1] = j; i += 2
    def halve():
        leaves = [((freq[i] + 1) // 2, son[i]) for i in range(T) if son[i] >= T]; f, s = [x for x, _ in leaves], [x for _, x in leaves]
        for j in range(N, T):
            i = 2 * (j - N); c = f[i] + f[i + 1]; k = j
            while c < f[k - 1]: k -= 1
            f.insert(k, c); s.insert(k, i)
        freq[:T], son[:] = f, s
        for i, k in enumerate(son):
            up[k] = i
            if k < T: up[k + 1] = i
    def more(c):
        if freq[R] == 0x8000: halve()
        c = up[c + T]
        while 1:
            freq[c] += 1; k = freq[c]; l = c + 1
            if k > freq[l]:
                while k > freq[l + 1]: l += 1
                freq[c], freq[l] = freq[l], k; i, j = son[c], son[l]
                up[i] = l
                if i < T: up[i + 1] = l
                up[j] = c
                if j < T: up[j + 1] = c
                son[l], son[c] = i, j; c = l
            c = up[c]
            if c == 0: return
    far = [(l, c) for l, n in ((3, 1), (4, 3), (5, 8), (6, 12), (7, 24), (8, 16)) for c in range(n)]
    lens = [l for l, _ in far]; fc = paired(lens); b = Bits()
    for t in steps(data, 4096, 60, True):
        c = t if type(t) is int else t[1] + 253; k, says = up[c + T], []
        while k != R: says.append("01"[k & 1]); k = up[k]
        b.all.append("".join(reversed(says))); more(c)
        if type(t) is not int: f = t[0] - 1; b.put(*fc[f >> 6]); b.put(f & 63, 6)
    return b.bytes()

def by_steps(data):
    "ARJ's fourth."
    b = Bits()
    def number(v, least, most):
        k = least
        while k < most and v >= 1 << k: v -= 1 << k; b.put(1, 1); k += 1
        if k < most: b.put(0, 1)
        b.put(v, k)
    for t in steps(data, 15872, 256, False):
        if type(t) is int: number(0, 0, 7); b.put(t, 8)
        else: number(t[1] - 2, 0, 7); number(t[0] - 1, 9, 13)
    return b.bytes()

CRC = []
for i in range(256):
    for _ in range(8): i = i >> 1 ^ (0xa001 if i & 1 else 0)
    CRC.append(i)
def crc16(b):
    r = 0
    for c in b: r = r >> 8 ^ CRC[(r ^ c) & 255]
    return r

LHA = {"lh0": lambda d: d, "lh1": by_tree, "lh4": lambda d: by_codes(d, 4096, 14, 4, True), "lh5": lambda d: by_codes(d, 8192, 14, 4, True),
       "lh6": lambda d: by_codes(d, 32768, 16, 5, True), "lh7": lambda d: by_codes(d, 65536, 17, 5, True)}
ARJ = [lambda d: d, lambda d: by_codes(d, 26624, 17, 5, False), None, None, by_steps]
DOS, UNIX = (44 << 9 | 7 << 5 | 9) << 16 | 12 << 11, 1720526400

def tree(src):
    for at, dirs, names in sorted(os.walk(src)):
        rel = os.path.relpath(at, src).replace("\\", "/"); front = "" if rel == "." else rel + "/"
        if front and not dirs and not names: yield front, None
        for n in names: yield front + n, open(os.path.join(at, n), "rb").read()

def lha(src, to, method, level):
    out = []
    for name, data in tree(src):
        word, d = b"-lhd-" if data is None else b"-%s-" % method.encode(), data or b""; packed = LHA[method](d)
        if len(packed) >= len(d) and data is not None: word, packed = b"-lh0-", d
        folder, _, own = name.rpartition("/"); folder = folder.encode().replace(b"/", b"\xff") + b"\xff" if folder else b""; own = own.encode()
        if level == 0:
            n = name.replace("/", "\\").encode(); h = struct.pack("<5sIIIBBB", word, len(packed), len(d), DOS, 32, 0, len(n)) + n + struct.pack("<H", crc16(d))
            out.append(bytes([len(h), sum(h) & 255]) + h + packed); continue
        form, size = ("<I", 4) if level == 3 else ("<H", 2)
        more = [(b"\1", own)] * (level > 1 or len(own) > 100) + [(b"\2", folder)] * bool(folder) + [(b"\x54", struct.pack("<I", UNIX))]
        if level > 1: more.insert(0, (b"\0", b"\0\0"))
        chain = struct.pack(form, len(more[0][1]) + 1 + size)
        for i, (k, b) in enumerate(more): chain += k + b + struct.pack(form, len(more[i + 1][1]) + 1 + size if i + 1 < len(more) else 0)
        if level == 1:
            n = b"" if len(own) > 100 else own
            h = struct.pack("<5sIIIBBB", word, len(packed) + len(chain) - 2, len(d), DOS, 32, 1, len(n)) + n + struct.pack("<HB", crc16(d), 77) + chain[:2]
            out.append(bytes([len(h), sum(h) & 255]) + h + chain[2:] + packed); continue
        h = struct.pack("<5sIIIBBHB", word, len(packed), len(d), UNIX, 32, level, crc16(d), 85); n = 2 + len(h) + len(chain) + (4 if level == 3 else 0)
        if level == 2 and not n & 255: chain += b"\0"; n += 1
        h = bytearray((struct.pack("<H", 4) + h + struct.pack("<I", n) if level == 3 else struct.pack("<H", n) + h) + chain)
        at = len(h) - len(chain) + size + 1; struct.pack_into("<H", h, at, crc16(h)); out.append(bytes(h) + packed)
    open(to, "wb").write(b"".join(out) + b"\0")

def arj(src, to, method):
    def head(method, kind, name, packed=0, size=0, sum=0):
        h = struct.pack("<BBBBBBBBIIIIHHH", 30, 11, 1, 0, 0x10, method, kind, 0, DOS, packed, size, sum, 0, 32, 0) + name.encode() + b"\0\0"
        return b"\x60\xea" + struct.pack("<H", len(h)) + h + struct.pack("<IH", zlib.crc32(h), 0)
    out = [head(0, 2, "test.arj")]
    for name, data in tree(src):
        if data is None: out.append(head(0, 3, name[:-1])); continue
        packed = ARJ[method](data); how = method
        if len(packed) >= len(data): packed, how = data, 0
        out.append(head(how, 0, name, len(packed), len(data), zlib.crc32(data)) + packed)
    open(to, "wb").write(b"".join(out) + b"\x60\xea\0\0")
