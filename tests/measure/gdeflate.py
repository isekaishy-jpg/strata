"""GDeflate by the letter of its description (draft-uralsky-gdeflate-00), round by round and as slow as that is, for `compress_files.py`:
no program that reads or writes it is on this machine. `unpack` reads it. `deal` makes it from a deflate or Deflate64 stream of another
packer, whose codes stay as they are and are only dealt out to the lanes."""
import struct

TILE = 65536
LENGTHS = [(3 + i, 0) for i in range(8)] + [((4 + i % 4 << i // 4 + 1) + 3, i // 4 + 1) for i in range(20)] + [(3, 16)]
DISTANCES = [(1 + i, 0) for i in range(4)] + [((2 + i % 2 << i // 2 + 1) + 1, i // 2 + 1) for i in range(28)]
assert LENGTHS[27] == (227, 5) and DISTANCES[29] == (24577, 13) and DISTANCES[31] == (49153, 14)
ORDER = 16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15
MORE = {16: (3, 2), 17: (3, 3), 18: (11, 7)}
FIXED = [8] * 144 + [9] * 112 + [7] * 24 + [8] * 8, [5] * 32

def table(lens):
    """A symbol for each of (how long, the code as it comes, its first bit lowest)."""
    code, t = 0, {}
    for n in range(1, 16):
        for s, l in enumerate(lens):
            if l == n: t[n, int(f"{code:0{n}b}"[::-1], 2)] = s; code += 1
        code <<= 1
    return t

class Lanes:
    """The machine of the description's fifth part: at the beginning of a round every lane with fewer than 32 bits fetches a word."""
    def __init__(self, b): self.w = struct.unpack(f"<{len(b) // 4}I", b[:len(b) // 4 * 4]); self.at = 0; self.v = [0] * 32; self.n = [0] * 32
    def round(self):
        for l in range(32):
            if self.n[l] < 32:
                self.v[l] |= (self.w[self.at] if self.at < len(self.w) else 0) << self.n[l]; self.n[l] += 32; self.at += 1
    def take(self, l, k): x = self.v[l] & (1 << k) - 1; self.v[l] >>= k; self.n[l] -= k; return x
    def symbol(self, l, t):
        for n in range(1, 16):
            s = t.get((n, self.v[l] & (1 << n) - 1))
            if s is not None: self.take(l, n); return s
        raise ValueError("no such code")

def tile(b):
    z, out, last = Lanes(b), bytearray(), 0
    while not last:
        z.round(); last = z.take(0, 1); kind = z.take(0, 2)
        if kind == 0:
            z.round(); n = z.take(0, 16)
            for i in range(0, n, 32):
                z.round(); out += bytes(z.take(l, 8) for l in range(min(32, n - i)))
            continue
        if kind == 1: lits, dists = map(table, FIXED)
        else:
            z.round(); a = z.take(0, 5) + 257; c = z.take(0, 5) + 1; k = z.take(0, 4) + 4
            z.round(); short = [0] * 19
            for l in range(k): short[ORDER[l]] = z.take(l, 3)
            t, lens = table(short), []
            while len(lens) < a + c:
                z.round()
                for l in range(32):
                    if len(lens) >= a + c: break
                    s = z.symbol(l, t)
                    lens += [s] if s < 16 else [lens[-1] if s == 16 else 0] * (MORE[s][0] + z.take(l, MORE[s][1]))
            assert len(lens) == a + c
            lits, dists = table(lens[:a]), table(lens[a:])
        waits, end = {}, False
        while not end or waits:
            z.round(); now, waits = waits, {}
            for l in range(32):
                if l in now:
                    at, n = now[l]; base, k = DISTANCES[z.symbol(l, dists)]; far = base + z.take(l, k)
                    assert far <= at
                    for i in range(at, at + n): out[i] = out[i - far]
                elif not end:
                    s = z.symbol(l, lits)
                    if s < 256: out.append(s)
                    elif s == 256: end = True
                    else: base, k = LENGTHS[s - 257]; n = base + z.take(l, k); waits[l] = len(out), n; out += bytes(n)
    # A lane may have fetched what is not there, but not used it.
    assert z.at * 4 <= len(b), "it ends before its reader does"
    return bytes(out)

def unpack(b, size):
    kind, again, count, more = struct.unpack_from("<BBHI", b)
    assert kind == 4 and again == 0xfb and more & 3 == 1 and more >> 20 == 0
    last = more >> 2; assert count * TILE - (TILE - last if last else 0) == size
    at = struct.unpack_from(f"<{count}I", b, 8); all = b[8 + 4 * count:]
    ends = [*at[1:], at[-1] + at[0] if count > 1 else at[0]] if count else []
    assert (ends[-1] if ends else 0) == len(all)
    return b"".join(tile(all[at[i] if i else 0:ends[i]]) for i in range(count))

class Bits:
    def __init__(self, b): self.b = b; self.at = self.v = self.n = 0
    def look(self):
        while self.n < 16: self.v |= (self.b[self.at] if self.at < len(self.b) else 0) << self.n; self.n += 8; self.at += 1
    def take(self, k): self.look(); x = self.v & (1 << k) - 1; self.v >>= k; self.n -= k; return x
    def code(self, t):
        self.look()
        for n in range(1, 16):
            x = self.v & (1 << n) - 1; s = t.get((n, x))
            if s is not None: self.v >>= n; self.n -= n; return s, x, n
        raise ValueError("no such code")

def dealt(b, sister, tight):
    """One tile from one stream. `sister`: it is Deflate64. `tight`: without the words that a reader only fetches."""
    z, rounds, last = Bits(b), [], 0
    def turn(symbols): rounds.extend([(l, *s) for l, s in enumerate(symbols[i:i + 32])] for i in range(0, len(symbols), 32))
    while not last:
        last = z.take(1); kind = z.take(2); rounds.append([(0, last | kind << 1, 3)])
        if kind == 0:
            z.v >>= z.n % 8; z.n -= z.n % 8; n = z.take(16); assert z.take(16) == n ^ 0xffff
            rounds.append([(0, n, 16)]); turn([(z.take(8), 8) for _ in range(n)]); continue
        if kind == 1: lits, dists = map(table, FIXED)
        else:
            a, c, k = z.take(5), z.take(5), z.take(4); rounds.append([(0, a | c << 5 | k << 10, 14)]); a += 257; c += 1; k += 4
            short = [0] * 19
            for i in range(k): short[ORDER[i]] = z.take(3)
            turn([(short[ORDER[i]], 3) for i in range(k)])
            t, lens, runs = table(short), [], []
            while len(lens) < a + c:
                s, x, n = z.code(t)
                if s < 16: lens.append(s)
                else: base, k = MORE[s]; m = z.take(k); lens += [lens[-1] if s == 16 else 0] * (base + m); x |= m << n; n += k
                runs.append((x, n))
            turn(runs); lits, dists = table(lens[:a]), table(lens[a:])
        waits, end = {}, False
        while not end or waits:
            now, waits, this = waits, {}, []
            for l in range(32):
                if l in now: this.append((l, *now[l])); continue
                if end: continue
                s, x, n = z.code(lits)
                if s > 256:
                    base, k = LENGTHS[s - 257]
                    # 285 is 258 in deflate, and has 16 bits after it here.
                    m = 255 if s == 285 and not sister else z.take(k)
                    x |= m << n; n += k
                    d, y, h = z.code(dists); k = DISTANCES[d][1]; waits[l] = y | z.take(k) << h, h + k
                end = s == 256; this.append((l, x, n))
            rounds.append(this)
    # Which word of which lane comes when, and then the words.
    left, given, order, v, n = [0] * 32, [0] * 32, [], [0] * 32, [0] * 32
    for this in rounds + ([] if tight else [[]]):
        for l in range(32):
            if left[l] < 32: order.append((l, given[l])); given[l] += 1; left[l] += 32
        for l, x, k in this: v[l] |= x << n[l]; n[l] += k; left[l] -= k
    lanes = [x.to_bytes(4 * g + 8, "little") for x, g in zip(v, given)]
    return b"".join(lanes[l][4 * i:4 * i + 4] for l, i in order)

def deal(data, packs, sister=False, tight=False):
    """`packs` makes a stream of deflate from at most 64 KB."""
    tiles = [dealt(packs(data[i:i + TILE]), sister, tight) for i in range(0, len(data), TILE)]
    ends = [sum(map(len, tiles[:i])) for i in range(len(tiles))]
    if tiles: ends[0] = len(tiles[-1])
    return struct.pack("<BBHI", 4, 0xfb, len(tiles), 1 | len(data) % TILE << 2) + struct.pack(f"<{len(tiles)}I", *ends) + b"".join(tiles)
