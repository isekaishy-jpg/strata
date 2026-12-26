"""Windows' images (WIM) with every kind of packing, for `archive_files.py`: Windows makes them only for an administrator. One that 7-Zip has
made, which packs nothing, is written anew here, with Xpress and LZMS from Windows' own libraries and with a small LZX packer of its own.
Whether that is right, 7-Zip says, which compares every file's SHA-1."""
import ctypes, hashlib, heapq, random, struct

def xpress():
    "As Windows' files are packed, in pieces."
    nt = ctypes.WinDLL("ntdll"); a, b = ctypes.c_ulong(), ctypes.c_ulong()
    nt.RtlGetCompressionWorkSpaceSize(4, ctypes.byref(a), ctypes.byref(b)); work = ctypes.create_string_buffer(a.value)
    def pack(d):
        out, n = ctypes.create_string_buffer(len(d) + 1024), ctypes.c_ulong()
        r = nt.RtlCompressBuffer(4, d, len(d), out, len(out), 4096, ctypes.byref(n), work)
        return out.raw[:n.value] if r == 0 else d
    return pack

def lzms():
    cab = ctypes.WinDLL("cabinet"); h, size = ctypes.c_void_p(), ctypes.c_uint32(1 << 26)
    if not cab.CreateCompressor(5 | 1 << 29, None, ctypes.byref(h)): raise OSError("no LZMS here")
    cab.SetCompressorInformation(h, 1, ctypes.byref(size), 4)
    def pack(d):
        out, n = ctypes.create_string_buffer(2 * len(d) + 65536), ctypes.c_size_t()
        return out.raw[:n.value] if cab.Compress(h, d, ctypes.c_size_t(len(d)), out, ctypes.c_size_t(len(out)), ctypes.byref(n)) else d
    return pack

def lengths(often, most):
    "How long each symbol's code is."
    if sum(1 for f in often if f) == 1: often = [f or i < 2 for i, f in enumerate(often)]
    while 1:
        heap = [(f, i, (i,)) for i, f in enumerate(often) if f]; heapq.heapify(heap); lens = [0] * len(often); n = len(often)
        while len(heap) > 1:
            (f, _, a), (g, _, b) = heapq.heappop(heap), heapq.heappop(heap)
            for s in a + b: lens[s] += 1
            heapq.heappush(heap, (f + g, n, a + b)); n += 1
        if max(lens) <= most: return lens
        often = [(f + 1) // 2 if f else 0 for f in often]

def codes(lens):
    out, code = {}, 0
    for l in range(1, max(lens, default=0) + 1):
        for s, x in enumerate(lens):
            if x == l: out[s] = (code, l); code += 1
        code <<= 1
    return out

def lzx():
    R = random.Random(1); bits = [0, 0] + [k for k in range(14) for _ in (0, 1)]; base = [0]
    for k in bits: base.append(base[-1] + (1 << k))
    def pack(d):
        n = len(d); b = bytearray(d)
        # The targets of jumps count from the front.
        i = 0
        while i < n - 10:
            if b[i] != 0xe8: i += 1; continue
            to = struct.unpack_from("<i", b, i + 1)[0]
            if -i <= to < 12000000: struct.pack_into("<i", b, i + 1, to + i if to < 12000000 - i else to - 12000000)
            i += 5
        b = bytes(b); out, kinds, last, main_was, long_was = [], R.sample(range(1, 4), 3), [1, 1, 1], [0] * 496, [0] * 249
        put = lambda x, k: out.append(format(x, f"0{k}b")) if k else None
        def tree(lens, was):
            "Lengths, as how they differ from those before, with a code of their own."
            i, all = 0, []
            while i < len(lens):
                j = i
                while j < len(lens) and lens[j] == lens[i] and j - i < 51: j += 1
                if lens[i] == 0 and j - i >= 20: all.append((18, j - i - 20, 5)); i = j
                elif lens[i] == 0 and j - i >= 4: k = min(j - i, 19); all.append((17, k - 4, 4)); i += k
                elif j - i >= 4: k = min(j - i, 5); all += [(19, k - 4, 1), ((was[i] - lens[i]) % 17, 0, 0)]; i += k
                else: all.append(((was[i] - lens[i]) % 17, 0, 0)); i += 1
            often = [0] * 20
            for s, _, _ in all: often[s] += 1
            own = lengths(often, 15); c = codes(own)
            for l in own: put(l, 4)
            for s, x, k in all: put(*c[s]); put(x, k)
        at = 0; seen = {}
        while at < n:
            end = min(n, at + R.choice((n, n, 5000, 999))); kind = kinds.pop() if len(kinds) else R.randint(1, 2)
            put(kind, 3); put(end - at == 32768, 1)
            if end - at != 32768: put(end - at, 16)
            if kind == 3:
                have = sum(map(len, out)) % 16; put(0, 16 - have)
                for x in last + [None]:
                    if x: out.append("".join(format(w, "016b") for w in struct.unpack("<2H", struct.pack("<I", x))))
                raw = b[at:end] + bytes(end - at & 1); out.append("".join(format(w, "016b") for w in struct.unpack(f"<{len(raw) // 2}H", raw))); at = end; continue
            items, main, long, low = [], [0] * 496, [0] * 249, [0] * 8
            while at < end:
                far = at - seen.get(b[at:at + 3], -1 << 40); len_ = 0
                for x in (*last, far):
                    if x > at: continue
                    k = 0
                    while k < 257 and at + k < end and b[at + k] == b[at + k - x]: k += 1
                    if k > len_ and (k > 2 or x in last and k > 1): len_, dist = k, x
                if not len_: seen[b[at:at + 3]] = at; main[b[at]] += 1; items.append((b[at], None, 0, 0)); at += 1; continue
                if dist in last: slot = last.index(dist); last[0], last[slot] = last[slot], last[0]; x = 0
                else:
                    slot = next(s for s in range(29, 2, -1) if base[s] <= dist + 2); x = dist + 2 - base[slot]; last = [dist, *last[:2]]
                s = 256 + slot * 8 + min(len_ - 2, 7); main[s] += 1
                if len_ >= 9: long[len_ - 9] += 1
                if bits[slot] >= 3: low[x & 7] += 1
                items.append((s, len_ - 9 if len_ >= 9 else None, x, bits[slot]))
                for k in range(at, at + len_): seen[b[k:k + 3]] = k
                at += len_
            m, l = lengths(main, 16), lengths(long, 16) if any(long) else [0] * 249
            if kind == 2:
                a = lengths(low, 7) if any(low) else [3] * 8; ca = codes(a)
                for x in a: put(x, 3)
            tree(m[:256], main_was[:256]); tree(m[256:], main_was[256:]); tree(l, long_was); main_was, long_was = m, l; cm, cl = codes(m), codes(l)
            for s, more, x, k in items:
                put(*cm[s])
                if more is not None: put(*cl[more])
                if kind == 2 and k >= 3: put(x >> 3, k - 3); put(*ca[x & 7])
                else: put(x, k)
        s = "".join(out); s += "0" * (-len(s) % 16)
        made = struct.pack(f"<{len(s) // 16}H", *(int(s[i:i + 16], 2) for i in range(0, len(s), 16)))
        return made if len(made) < n else d
    return pack

KINDS = {"Xpress": (1, 0x20002, xpress), "LZX": (2, 0x40002, lzx), "LZMS": (3, 0x80002, lzms)}

def made_anew(src, to, kind, piece=32768, solid=False):
    "The image `src`, whose files are not packed, written to `to` with them packed as `kind`; `solid`: all as one."
    number, flags, how = KINDS[kind]; pack = how(); b = open(src, "rb").read(); head = bytearray(b[:208]); out = bytearray(208)
    field = lambda at: (int.from_bytes(b[at:at + 7], "little"), b[at + 7], *struct.unpack_from("<QQ", b, at + 8))
    says = lambda size, flag, at, whole: size.to_bytes(7, "little") + bytes([flag]) + struct.pack("<QQ", at, whole)
    def small(d): p = pack(d); return p if len(p) < len(d) else d
    size, _, at, _ = field(48); table, files, one = [], [], b""
    def packed(d):
        if not d: return d
        p = [small(d[i:i + piece]) for i in range(0, len(d), piece)]; at, where = 0, []
        for x in p[:-1]: at += len(x); where.append(at)
        return struct.pack(f"<{len(where)}I", *where) + b"".join(p)
    for i in range(at, at + size, 50):
        n, flag, where, whole = field(i); d = b[where:where + whole]; rest = b[i + 24:i + 50]; assert hashlib.sha1(d).digest() == rest[6:]
        if solid and not flag & 2: files.append(says(len(d), 16, len(one), 0) + rest); one += d; continue
        p = packed(d); less = len(p) < len(d); table.append(says(len(p) if less else len(d), flag & 2 | 4 * less, len(out), len(d)) + rest); out += p if less else d
        if flag & 2 and field(96)[2] == where: head[96:120] = table[-1][:24]
    if solid:
        p = [small(one[i:i + piece]) for i in range(0, len(one), piece)]; res = struct.pack("<QII", len(one), piece, number) + struct.pack(f"<{len(p)}I", *map(len, p)) + b"".join(p)
        files.insert(1, says(len(res), 16, len(out), 1 << 32) + struct.pack("<HI", 1, 1) + bytes(20)); table += files; out += res; struct.pack_into("<I", head, 12, 0xe00)
    n, flag, where, whole = field(72); head[48:72] = says(50 * len(table), 2, len(out), 50 * len(table)); out += b"".join(table)
    head[72:96] = says(n, flag, len(out), whole); out += b[where:where + n]; struct.pack_into("<II", head, 16, flags, piece); out[:208] = head
    open(to, "wb").write(out)
