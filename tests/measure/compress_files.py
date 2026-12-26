"""Whether `kit.compress` reads what other programs write, byte for byte, and they what it writes. From the repository's folder:

    python tests/measure/compress_files.py [strata.exe] [format]

It makes data of many kinds and lengths, packs it with whatever is on this machine (Python's own zlib, 7-Zip, the libraries that Git for
Windows has), and has `compress_files.str` unpack it, whole and a part at a time; and what that packs it unpacks with the others. A
program that is not there is passed over, and named. It ends with 1 if anything differs."""
import base64, bz2, concurrent.futures, ctypes, gzip, lzma, os, random, shutil, struct, subprocess, sys, tempfile, threading, zlib
import gdeflate

SEVEN = shutil.which("7z") or r"C:\Program Files\7-Zip\7z.exe"
TAR = r"C:\Windows\System32\tar.exe"
GIT = r"C:\Program Files\Git"
R = random.Random(1)

def library(path):
    # Those of a system that is not running are not always let in at the first try.
    for _ in range(20):
        try:
            with os.add_dll_directory(os.path.dirname(path)): return ctypes.CDLL(path)
        except OSError: pass
    print(path, "is not here or does not load")

# The library of LZ4 is one of a system that is not there when Python loads it, so nothing that takes memory by itself works: its blocks
# are the reference's, and the frame around them is written and read here, by the letter of its description.
LZ4 = library(GIT + r"\usr\bin\msys-lz4-1.dll")
STATE = ctypes.create_string_buffer(1 << 20)
def xxh32(b):
    A, B, C, D, E, M = 0x9E3779B1, 0x85EBCA77, 0xC2B2AE3D, 0x27D4EB2F, 0x165667B1, 0xffffffff
    turn = lambda x, n: (x << n | x >> 32 - n) & M
    n, h = len(b), E
    if n >= 16:
        v = [(A + B) & M, B, 0, -A & M]
        words = struct.unpack(f"<{n // 16 * 4}I", b[:n // 16 * 16])
        for k in range(4):
            x = v[k]
            for w in words[k::4]:
                x = (x + w * B) & M
                x = (x << 13 | x >> 19) * A & M
            v[k] = x
        h = (turn(v[0], 1) + turn(v[1], 7) + turn(v[2], 12) + turn(v[3], 18)) & M
    h = (h + n) & M; at = n // 16 * 16
    while at + 4 <= n: h = turn((h + struct.unpack_from("<I", b, at)[0] * C) & M, 17) * D & M; at += 4
    while at < n: h = turn((h + b[at] * E) & M, 11) * A & M; at += 1
    h ^= h >> 15; h = h * B & M; h ^= h >> 13; h = h * C & M
    return h ^ h >> 16
assert xxh32(b"") == 0x02CC5D05 and xxh32(b"abc") == 0x32D153FF
def lz4_block(data, before, level):
    n = len(data) + len(data) // 255 + 16; out = ctypes.create_string_buffer(n); src = ctypes.create_string_buffer(before + data, len(before) + len(data))
    at = ctypes.byref(src, len(before))
    if level: n = LZ4.LZ4_compress_HC_extStateHC(STATE, at, out, len(data), n, level)
    else:
        LZ4.LZ4_initStream(STATE, 1 << 20)
        if before: LZ4.LZ4_loadDict(STATE, src, len(before))
        n = LZ4.LZ4_compress_fast_continue(STATE, at, out, len(data), n, 1)
    assert n > 0
    return out.raw[:n]
def lz4_frame(data, level, block=4, alone=0, sum=0, size=0, block_sum=0):
    long = 1 << (8 + 2 * block); out = b""
    head = bytes([64 | alone << 5 | block_sum << 4 | size << 3 | sum << 2, block << 4]) + (struct.pack("<Q", len(data)) if size else b"")
    for i in range(0, len(data), long):
        part = data[i:i + long]; b = lz4_block(part, b"" if alone or level else data[max(0, i - 65536):i], level); n = len(b)
        if n >= len(part): b = part; n = len(b) | 1 << 31
        out += struct.pack("<I", n) + b + (struct.pack("<I", xxh32(b)) if block_sum else b"")
    return struct.pack("<I", 0x184D2204) + head + bytes([xxh32(head) >> 8 & 255]) + out + bytes(4) + (struct.pack("<I", xxh32(data)) if sum else b"")
def lz4_unframe(b, size):
    assert b[:4] == b"\x04\x22\x4d\x18"
    flags, at, out = b[4], 6, []
    assert flags >> 6 == 1 and flags & 0x20
    if flags & 8: assert struct.unpack_from("<Q", b, 6)[0] == size; at += 8
    assert b[at] == xxh32(b[4:at]) >> 8 & 255; at += 1
    room = ctypes.create_string_buffer(1 << (8 + 2 * (b[5] >> 4)))
    while True:
        n, = struct.unpack_from("<I", b, at); at += 4
        if n == 0: break
        part = b[at:at + (n & 0x7fffffff)]; at += len(part)
        if n >> 31 == 0:
            n = LZ4.LZ4_decompress_safe(part, room, len(part), len(room)); assert n >= 0
            part = room.raw[:n]
        out.append(part)
    out = b"".join(out)
    if flags & 4: assert struct.unpack_from("<I", b, at)[0] == xxh32(out); at += 4
    assert at == len(b)
    return out

ZSTD = library(GIT + r"\mingw64\bin\libzstd.dll")
if ZSTD:
    for f in ("compressBound", "compress2", "decompressDCtx", "CCtx_setParameter", "CCtx_loadDictionary", "DCtx_loadDictionary", "DCtx_setParameter"): getattr(ZSTD, "ZSTD_" + f).restype = ctypes.c_size_t
    for f in ("ZSTD_createCCtx", "ZSTD_createDCtx"): getattr(ZSTD, f).restype = ctypes.c_void_p
    ZSTD.ZDICT_trainFromBuffer.restype = ctypes.c_size_t
def right(n):
    assert n < 1 << 63, "libzstd refuses it"
    return n
def zstd(data, words=b"", **how):
    c = ctypes.c_void_p(ZSTD.ZSTD_createCCtx())
    for k, v in how.items(): right(ZSTD.ZSTD_CCtx_setParameter(c, dict(level=100, window=101, long=160, size=200, sum=201, name=202, block=1015)[k], v))
    if words: right(ZSTD.ZSTD_CCtx_loadDictionary(c, words, ctypes.c_size_t(len(words))))
    n = len(data) + len(data) // 100 + 1000; out = ctypes.create_string_buffer(n)
    n = right(ZSTD.ZSTD_compress2(c, out, ctypes.c_size_t(n), data, ctypes.c_size_t(len(data)))); ZSTD.ZSTD_freeCCtx(c)
    return ctypes.string_at(out, n)
def unzstd(b, size, words=b""):
    c = ctypes.c_void_p(ZSTD.ZSTD_createDCtx()); right(ZSTD.ZSTD_DCtx_setParameter(c, 100, 31))
    if words: right(ZSTD.ZSTD_DCtx_loadDictionary(c, words, ctypes.c_size_t(len(words))))
    out = ctypes.create_string_buffer(size + 1)
    n = right(ZSTD.ZSTD_decompressDCtx(c, out, ctypes.c_size_t(size), b, ctypes.c_size_t(len(b)))); ZSTD.ZSTD_freeDCtx(c)
    return ctypes.string_at(out, n)
def trained():
    """A dictionary by the reference's own training, from what `kinds` calls text."""
    parts = [b" ".join(R.choices([b"name", b"value", b"left", b"right", b"height", b"0", b"1", b"\"", b"{", b"}", b"material"], k=30)) for _ in range(2000)]
    out = ctypes.create_string_buffer(8192); all = b"".join(parts)
    n = right(ZSTD.ZDICT_trainFromBuffer(out, ctypes.c_size_t(8192), all, (ctypes.c_size_t * len(parts))(*map(len, parts)), len(parts)))
    return out.raw[:n], b"".join(parts[:50])

# After its common part, which it asks for by name.
library(GIT + r"\mingw64\bin\libbrotlicommon.dll")
BROTLI, UNBROTLI = library(GIT + r"\mingw64\bin\libbrotlienc.dll"), library(GIT + r"\mingw64\bin\libbrotlidec.dll")
if BROTLI:
    for f in (BROTLI.BrotliEncoderCreateInstance, BROTLI.BrotliEncoderPrepareDictionary, UNBROTLI.BrotliDecoderCreateInstance): f.restype = ctypes.c_void_p
def flow(call, state, data, op, room):
    """One call of either side's stream: what it says, how much of `data` is left, and what came out."""
    into, out = ctypes.create_string_buffer(data, len(data) or 1), ctypes.create_string_buffer(room)
    left, space = ctypes.c_size_t(len(data)), ctypes.c_size_t(room)
    at, to = ctypes.c_void_p(ctypes.addressof(into)), ctypes.c_void_p(ctypes.addressof(out))
    r = call(state, *op, ctypes.byref(left), ctypes.byref(at), ctypes.byref(space), ctypes.byref(to), None)
    return r, left.value, ctypes.string_at(out, room - space.value)
def brotli(data, words=b"", flush=False, **how):
    c = ctypes.c_void_p(BROTLI.BrotliEncoderCreateInstance(None, None, None))
    for k, v in how.items(): assert BROTLI.BrotliEncoderSetParameter(c, dict(mode=0, quality=1, window=2, block=3, plain=4, postfix=7, direct=8)[k], v)
    if words:
        kept = ctypes.create_string_buffer(words, len(words))
        assert BROTLI.BrotliEncoderAttachPreparedDictionary(c, ctypes.c_void_p(BROTLI.BrotliEncoderPrepareDictionary(0, ctypes.c_size_t(len(words)), kept, how.get("quality", 11), None, None, None)))
    out, half = b"", len(data) // 2 if flush else 0
    for some, op in ((data[:half], 1), (data[half:], 2)) if flush else ((data, 2),):
        r, left, b = flow(BROTLI.BrotliEncoderCompressStream, c, some, (op,), len(data) * 2 + 5000)
        assert r and not left
        out += b
    BROTLI.BrotliEncoderDestroyInstance(c)
    return out
def unbrotli(b, size, words=b""):
    c = ctypes.c_void_p(UNBROTLI.BrotliDecoderCreateInstance(None, None, None))
    if words:
        kept = ctypes.create_string_buffer(words, len(words))
        assert UNBROTLI.BrotliDecoderAttachDictionary(c, 0, ctypes.c_size_t(len(words)), kept)
    r, left, out = flow(UNBROTLI.BrotliDecoderDecompressStream, c, b, (), size + 1)
    UNBROTLI.BrotliDecoderDestroyInstance(c)
    assert r == 1 and not left, "libbrotli refuses it, or leaves some"
    return out

LZMA = library(GIT + r"\mingw64\bin\liblzma-5.dll")
def xz(data, preset, check, *filters):
    """By liblzma, with `filters` by their numbers, each with its number of bytes or its beginning."""
    keep, rows = [], b""
    for number, more in filters:
        o = ctypes.create_string_buffer(struct.pack("<II", 0, more) if number == 3 else struct.pack("<I", more), 64); keep.append(o)
        rows += struct.pack("<QQ", number, ctypes.addressof(o))
    o = ctypes.create_string_buffer(512); keep.append(o); assert not LZMA.lzma_lzma_preset(o, ctypes.c_uint32(preset))
    rows += struct.pack("<QQQQ", 0x21, ctypes.addressof(o), 2**64 - 1, 0)
    n = len(data) + len(data) // 10 + 1000; out = ctypes.create_string_buffer(n); at = ctypes.c_size_t(0)
    assert not LZMA.lzma_stream_buffer_encode(rows, check, None, data, ctypes.c_size_t(len(data)), out, ctypes.byref(at), ctypes.c_size_t(n))
    return out.raw[:at.value]
def by_liblzma(coder, *more):
    """Unpacks with one of liblzma's own coders."""
    def back(b, size):
        out = ctypes.create_string_buffer(size + 1); src = ctypes.create_string_buffer(b, len(b))
        s = ctypes.create_string_buffer(struct.pack("<QQQQQ", ctypes.addressof(src), len(b), 0, ctypes.addressof(out), size + 1), 256)
        assert not getattr(LZMA, coder)(s, ctypes.c_uint64(2**62), *more)
        r = LZMA.lzma_code(s, 3); LZMA.lzma_end(s)
        left, _, _, room = struct.unpack_from("<QQQQ", s, 8)
        assert r == 1 and left == 0, f"liblzma says {r}"
        return out.raw[:size + 1 - room]
    return back
def seven_reads(kind):
    def back(b, size):
        with tempfile.TemporaryDirectory() as d:
            open(d + "/a." + kind, "wb").write(b)
            return subprocess.run([SEVEN, "e", "-so", f"-t{kind}", d + "/a." + kind], check=True, capture_output=True).stdout
    return back
# Windows' own: what the kernel's library calls each of the three.
NT = {"lznt1": 2, "xpress-plain": 3, "xpress": 4}
def nt_packs(kind, data, hard=0):
    """With the length in front, as everywhere where these three are used."""
    how = NT[kind] | hard << 8; a, b, n = (ctypes.c_uint32() for _ in range(3))
    assert not ctypes.windll.ntdll.RtlGetCompressionWorkSpaceSize(how, ctypes.byref(a), ctypes.byref(b))
    room = len(data) + len(data) // 4 + 1000; out = ctypes.create_string_buffer(room); work = ctypes.create_string_buffer(a.value)
    r = ctypes.windll.ntdll.RtlCompressBuffer(how, data, len(data), out, room, 4096, ctypes.byref(n), work)
    # What does not get smaller it may refuse as if there were no room.
    if r & 0xffffffff == 0xc0000023: return None
    assert r & 0xffffffff in (0, 0x117), hex(r & 0xffffffff)
    return struct.pack("<I", len(data)) + out.raw[:n.value]
def nt_unpacks(kind):
    def back(b, size):
        a, c, n = (ctypes.c_uint32() for _ in range(3)); b = b[4:]
        assert not ctypes.windll.ntdll.RtlGetCompressionWorkSpaceSize(NT[kind], ctypes.byref(a), ctypes.byref(c))
        out = ctypes.create_string_buffer(size + 1); work = ctypes.create_string_buffer(max(a.value, c.value))
        r = ctypes.windll.ntdll.RtlDecompressBufferEx(NT[kind], out, size, b, len(b), ctypes.byref(n), work) if size else 0
        assert not r, hex(r & 0xffffffff)
        return out.raw[:n.value]
    return back
def seven_opens(kind, image):
    """What 7-Zip finds in an image that holds the one file."""
    with tempfile.TemporaryDirectory() as d:
        open(d + "/a." + kind, "wb").write(image)
        r = subprocess.run([SEVEN, "e", "-so", f"-t{kind}", d + "/a." + kind], capture_output=True)
        assert not r.returncode, r.stderr
        return r.stdout
def as_lzvn(plain):
    """A block with the bytes as they are. 7-Zip 25.01 reads the raw kind only at the very end: it goes on to the end of the input."""
    x = b"".join(bytes([0xe0, len(p) - 16]) + p if len(p) > 15 else bytes([0xe0 | len(p)]) + p for p in (plain[i:i + 271] for i in range(0, len(plain), 271))) + b"\6" + bytes(7)
    return b"bvxn" + struct.pack("<II", len(plain), len(x)) + x
def in_dmg(b, size):
    """LZFSE as Apple's disk images have it, which 7-Zip reads: one part of sectors, filled up by a block of noughts."""
    at, blocks = 0, []
    while b[at:at + 4] != b"bvx$":
        kind = b[at:at + 4]; n, = struct.unpack_from("<I", b, at + 4)
        if kind == b"bvx-": blocks.append(as_lzvn(b[at + 8:at + 8 + n])); at += 8 + n; continue
        if kind == b"bvxn": long = 12 + struct.unpack_from("<I", b, at + 8)[0]
        else:
            assert kind == b"bvx2"
            v = struct.unpack_from("<QQQ", b, at + 8); long = (v[2] & 0xffffffff) + (v[0] >> 20 & 0xfffff) + (v[1] >> 40 & 0xfffff)
        blocks.append(b[at:at + long]); at += long
    assert at + 4 == len(b)
    more = -size % 512
    b = b"".join(blocks) + (as_lzvn(bytes(more)) if more else b"") + b"bvx$"
    sectors = (size + more) // 512
    if not sectors: return b""
    sums = struct.pack(">II128x", 0, 0)
    part = lambda kind, at, n, start, long: struct.pack(">IIQQQQ", kind, 0, at, n, start, long)
    table = b"mish" + struct.pack(">IQQQII24x", 1, 0, sectors, 0, 0, 0) + sums + struct.pack(">I", 2) + part(0x80000007, 0, sectors, 0, len(b)) + part(0xffffffff, sectors, 0, len(b), 0)
    xml = b"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>resource-fork</key><dict><key>blkx</key><array><dict><key>Attributes</key><string>0x0050</string>
<key>CFName</key><string>a</string><key>Data</key><data>%s</data><key>ID</key><string>0</string><key>Name</key><string>a</string></dict></array></dict></dict></plist>""" % base64.b64encode(table)
    end = b"koly" + struct.pack(">IIIQQQQQII16x", 4, 512, 1, 0, 0, len(b), 0, 0, 1, 1) + sums + struct.pack(">QQ120x", len(b), len(xml)) + sums + struct.pack(">IQ12x", 1, sectors)
    assert len(end) == 512
    return seven_opens("dmg", b + xml + end)[:size]
def lzvn_in_dmg(b, size): return in_dmg(b"bvxn" + struct.pack("<II", size, len(b)) + b + b"bvx$", size) if size else b""
def lzo_parts(b, size):
    "The blocks of an `.lzo` file: how long each is to be, and its bytes."
    at = 9; version, _, _, method, level, flags, mode, low, high, long = struct.unpack_from(">HHHBBIIIIB", b, at)
    at += 25 + long; sums, = struct.unpack_from(">I", b, at)
    assert sums == zlib.adler32(b[9:at])
    at += 4; blocks, whole = [], 0
    while (n := struct.unpack_from(">I", b, at)[0]):
        # One sum of what comes out; and one of what is packed, where it is.
        k, = struct.unpack_from(">I", b, at + 4); at += 8
        for bit, there in ((0, 1), (8, 1), (1, k < n), (9, k < n)): at += 4 * (flags >> bit & 1 and there)
        blocks.append((n, b[at:at + k])); at += k
    assert at + 4 == len(b) and sum(n for n, _ in blocks) == size
    return blocks
def in_squashfs(b, size):
    """The blocks of an `.lzo` file as a squashfs has them, which 7-Zip reads."""
    blocks = lzo_parts(b, size)
    if not size: return b""
    room = max(n for n, _ in blocks); room = 1 << max(12, (room - 1).bit_length())
    assert all(n == room for n, _ in blocks[:-1]), "blocks of a length that a squashfs has not"
    meta = lambda x: struct.pack("<H", len(x) | 0x8000) + x
    # A folder with one file, whose blocks come first of all.
    files = struct.pack("<HHHHIIIIII", 2, 0o644, 0, 0, 0, 2, 96, 0xffffffff, 0, size)
    files += b"".join(struct.pack("<I", len(x) | (1 << 24 if len(x) == n else 0)) for n, x in blocks)
    names = struct.pack("<III", 0, 0, 2) + struct.pack("<HhHH", 0, 0, 2, 0) + b"a"
    root = len(files); files += struct.pack("<HHHHIIIIHHI", 1, 0o755, 0, 0, 0, 1, 0, 2, len(names) + 3, 0, 3)
    if len(files) > 8192: raise ValueError("too many blocks for this image")
    body = b"".join(x for _, x in blocks)
    inodes = 96 + len(body); folders = inodes + len(files) + 2
    ids = folders + len(names) + 2; table = ids + 6
    none = 0xffffffffffffffff
    head = b"hsqs" + struct.pack("<IIIIHHHHHHQQQQQQQQ", 2, 0, room, 0, 3, room.bit_length() - 1, 0x10, 1, 4, 0, root, table + 8, table, none, inodes, folders, ids, none)
    return seven_opens("squashfs", head + body + meta(files) + meta(names) + meta(bytes(4)) + struct.pack("<Q", ids))
# LZO's own library, if a Linux under Windows has it. It is only asked, over a pipe, and never looked into: it is under the GPL.
LZO_SIDE = """
import ctypes, struct, sys
L = ctypes.CDLL('liblzo2.so.2'); I, O = sys.stdin.buffer, sys.stdout.buffer
W = ctypes.create_string_buffer(1 << 20)
O.write(b'here'); O.flush()
while True:
    head = I.read(9)
    if len(head) < 9: break
    what, n, room = struct.unpack('<BII', head); data = I.read(n); out = ctypes.create_string_buffer(room + 1); size = ctypes.c_size_t(room)
    call = [L.lzo1x_decompress_safe, L.lzo1x_1_compress, L.lzo1x_1_15_compress, L.lzo1x_999_compress][what]
    e = call(data, ctypes.c_size_t(n), out, ctypes.byref(size), W); b = out.raw[:size.value] if e == 0 else b''
    O.write(struct.pack('<iI', e, len(b)) + b); O.flush()
"""
def lzo_side():
    if "lzo".startswith(sys.argv[2] if len(sys.argv) > 2 else ""):
        try:
            p = subprocess.Popen(["wsl", "-e", "python3", "-c", LZO_SIDE], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            if p.stdout.read(4) == b"here": return p
        except OSError: pass
        print("liblzo2 is not here: of LZO only what is written is checked, by 7-Zip")
LZO, ONE = lzo_side(), threading.Lock()
def lzo_ask(what, data, room):
    with ONE:
        LZO.stdin.write(struct.pack("<BII", what, len(data), room) + data); LZO.stdin.flush()
        e, n = struct.unpack("<iI", LZO.stdout.read(8)); b = LZO.stdout.read(n)
    assert e == 0, f"liblzo2 says {e}"
    return b
def by_liblzo(b, size): return b"".join(x if len(x) == n else lzo_ask(0, x, n) for n, x in lzo_parts(b, size))
def lzo_file(data, what, block=1 << 18, flags=1):
    "An `.lzo` with the sums that `flags` names: 1 and 2 are Adler-32 of what comes out and of what is packed, 256 and 512 CRC-32."
    head = struct.pack(">HHHBBIIIIB", 0x1030, 0x20a0, 0x940, what, 5, flags, 0o100644, 1700000000, 0, 4) + b"name"
    out = [b"\x89LZO\0\r\n\x1a\n", head, struct.pack(">I", zlib.adler32(head))]
    for i in range(0, len(data), block):
        part = data[i:i + block]; b = lzo_ask(what, part, len(part) + len(part) // 16 + 64); less = len(b) < len(part); b = b if less else part
        out.append(struct.pack(">II", len(part), len(b)))
        for bit, f, of in ((1, zlib.adler32, part), (256, zlib.crc32, part), (2, zlib.adler32, b), (512, zlib.crc32, b)):
            if flags & bit and (less or bit in (1, 256)): out.append(struct.pack(">I", f(of)))
        out.append(b)
    return b"".join(out) + bytes(4)
def by_gzip(b, size): return subprocess.run([GIT + r"\usr\bin\gzip.exe", "-dc"], input=b, capture_output=True, check=True).stdout
def both(*all):
    def back(b, size):
        x = [f(b, size) for f in all]
        assert all_same(x), "they differ"
        return x[0]
    return back
def all_same(x): return all(y == x[0] for y in x)

# Format, what the kit packs it with, and what unpacks that here.
BACK = [("deflate", ("Stored", "Fast", "Usual", "Small", "Smallest"), lambda b, n: zlib.decompress(b, -15)), ("zlib", ("Usual",), lambda b, n: zlib.decompress(b)), ("gzip", ("Usual", "Threads"), lambda b, n: gzip.decompress(b)), ("gdeflate", ("Stored", "Fast", "Usual", "Small", "Smallest"), gdeflate.unpack), ("bzip2", ("Usual", "Small blocks", "Threads"), lambda b, n: bz2.decompress(b))]
if os.path.exists(SEVEN):
    BACK += [("ppmd", ("Usual", "Little memory", "Cuts"), seven_reads("ppmd")), ("Z", ("Usual",), both(by_gzip, seven_reads("Z"))), ("lzfse", ("Fast", "Usual", "Small", "Smallest", "Stream"), in_dmg),
        ("lzvn", ("Fast", "Usual", "Smallest"), lzvn_in_dmg), ("lzo", ("Fast", "Usual", "Small", "Smallest"), both(in_squashfs, by_liblzo) if LZO else in_squashfs)]
if hasattr(ctypes, "windll"): BACK += [(k, ("Fast", "Usual", "Small", "Smallest"), nt_unpacks(k)) for k in NT]
if LZ4: BACK.append(("lz4", ("Fast", "Usual", "Small", "Smallest", "Threads"), lz4_unframe))
if ZSTD: BACK.append(("zstd", ("Fast", "Usual", "Small", "Smallest", "Parts", "Threads"), unzstd))

if BROTLI: BACK.append(("brotli", ("Fast", "Usual", "Small", "Smallest", "Stream"), unbrotli))
if LZMA:
    seven = [seven_reads] if os.path.exists(SEVEN) else []
    BACK += [("xz", ("Fast", "Usual", "Smallest", "X86", "PowerPc", "Itanium", "Arm", "Thumb", "Sparc", "Arm64", "RiscV", "Threads"), both(by_liblzma("lzma_stream_decoder", 8), *(f("xz") for f in seven))),
        ("lzma", ("Fast", "Usual"), both(by_liblzma("lzma_alone_decoder"), *(f("lzma") for f in seven))), ("lzip", ("Fast", "Usual"), by_liblzma("lzma_lzip_decoder", 8))]

def kinds():
    """Name and bytes: what is alike, what is not, and lengths around every border there is."""
    words = [bytes(R.choices(b"abcdefghijklmnopqrstuvwxyz", k=R.randint(2, 9))) for _ in range(400)]
    text = lambda n: b" ".join(R.choices(words, k=n // 6 + 1))[:n]
    here = open(__file__, "rb").read()
    exe = open(sys.executable, "rb").read()
    yield "nothing", b""
    for n in (1, 2, 3, 4, 15, 255, 256, 257, 258, 259): yield f"text{n}", text(n)
    yield "this", here
    yield "text", text(1500000)
    yield "noise", R.randbytes(200000)
    yield "zeros", bytes(3000000)
    yield "program", exe[:2000000]
    yield "far", (lambda b: b + bytes(32768 - 5000) + b + bytes(65536 - 5000) + b)(R.randbytes(5000))
    yield "steps", b"".join(struct.pack("<hhI", int(i * 1.7) & 0x7fff, R.randint(-3, 3), i * 1000) for i in range(100000))
    if ZSTD: yield "records", WORDS[1]
    yield "mixed", text(100000) + R.randbytes(100000) + bytes(100000) + exe[:100000] + bytes(range(256)) * 300

def deflates(data):
    for level in (0, 1, 4, 6, 9): yield f"{level}", level, 15, 8, 0
    for name, how in (("filtered", 1), ("huffman", 2), ("runs", 3), ("fixed", 4)): yield name, 9, 15, 8, how
    yield "small window", 9, 9, 1, 0
    yield "much memory", 9, 15, 9, 0

def by_seven(d, name, data, kind, *how):
    a, b = f"{d}/{name}.in", f"{d}/{name}.{kind}"
    open(a, "wb").write(data)
    # Two kinds may be called the same, and it would add to what is there.
    if os.path.exists(b): os.remove(b)
    r = subprocess.run([SEVEN, "a", f"-t{kind}", *how, b, a], capture_output=True, text=True)
    if r.returncode: sys.exit(f"7-Zip {how}: {r.stdout}{r.stderr}")
    return open(b, "rb").read()

def of_zip(b):
    """The packed bytes of a zip's one file."""
    at = b.rindex(b"PK\1\2")
    packed, = struct.unpack_from("<I", b, at + 20)
    n, x = struct.unpack_from("<HH", b, 26)
    return struct.unpack_from("<H", b, 8)[0], b[30 + n + x:30 + n + x + packed]

WORDS = trained() if ZSTD else None
def between(data):
    """A part of it, and a little more: what a dictionary is made of here."""
    return data[len(data) // 3:len(data) // 3 * 2 + 3000]
def packed(d, data, name, only):
    """Format, how it was packed, and the bytes; those that begin with `only`."""
    wants = lambda *forms: any(f.startswith(only) for f in forms)
    for how, level, window, memory, kind in deflates(data) if wants("deflate", "zlib", "gzip") else ():
        for form, bits in (("deflate", -window), ("zlib", window), ("gzip", window + 16)):
            c = zlib.compressobj(level, 8, bits, memory, kind)
            half = c.compress(data[:len(data) // 2]) + c.flush(zlib.Z_SYNC_FLUSH if level == 4 else zlib.Z_NO_FLUSH)
            yield form, how, half + c.compress(data[len(data) // 2:]) + c.flush()
    yield "gzip", "three", gzip.compress(data[:1000]) + gzip.compress(b"") + gzip.compress(data[1000:]) + bytes(300)
    if BROTLI and wants("brotli"):
        for q in range(12): yield "brotli", f"at {q}", brotli(data, quality=q)
        for w in (10, 11, 16, 17, 18, 24): yield "brotli", f"window {w}", brotli(data, quality=6, window=w)
        for m, more in ((1, dict(plain=1)), (2, dict(postfix=2, direct=12 << 2)), (0, dict(postfix=3, direct=8 << 3)), (0, dict(postfix=1, direct=15 << 1))): yield "brotli", f"mode {m} {more}", brotli(data, quality=9, mode=m, **more)
        for q in (2, 6): yield "brotli", f"flushed at {q}", brotli(data, quality=q, flush=True)
        # With what `main` puts beside each file.
        words = between(data)
        if words:
            for q, w in ((5, 22), (9, 16), (11, 18)): yield f"brotli:{d}/{name}.words", f"with a dictionary at {q}", brotli(data, words, quality=q, window=w)
    if wants("bzip2"):
        for level in (1, 9): yield "bzip2", f"at {level}", bz2.compress(data, level)
        yield "bzip2", "several", bz2.compress(data[:70000], 1) + bz2.compress(b"") + bz2.compress(data[70000:], 5) + b"BZ and what follows"
        if os.path.exists(SEVEN) and data:
            for level in (1, 9): yield "bzip2", f"7-Zip {level}", by_seven(d, f"{name}-b{level}", data, "bzip2", f"-mx={level}")
    if os.path.exists(SEVEN) and data and wants("ppmd"):
        # As a zip has it, in its own files' head; what 7-Zip stored instead is passed over.
        for how in ("o=2:mem=20", "o=6:mem=24", "o=8:mem=21", "o=16:mem=20", "o=16:mem=22"):
            method, b = of_zip(by_seven(d, f"{name}-p{how[2:].replace(':mem=', '-')}", data, "zip", "-mm=PPMd:" + how))
            if method == 98:
                v, = struct.unpack("<H", b[:2])
                yield "ppmd", "7-Zip " + how, struct.pack("<IIHHI", 0x84acaf8f, 32, v & 0xfff | 8 << 12, 1 | v >> 12 << 14, 0) + b"x" + b[2:]
    if os.path.exists(TAR) and wants("Z") and data:
        # Always after the same name: what `raw` holds is the one file.
        subprocess.run([TAR, "-cf", f"{d}/{name}.tar.Z", "--format", "raw", "-Z", "-C", d, f"{name}.plain"], check=True)
        yield "Z", "the system's tar", open(f"{d}/{name}.tar.Z", "rb").read()
    for k in NT if hasattr(ctypes, "windll") and data else ():
        for hard in (0, 1) if wants(k) else (): 
            b = nt_packs(k, data, hard)
            if b: yield k, f"Windows' at {hard}", b
    if LZ4 and wants("lz4"):
        for level in (0, 3, 9): yield "lz4", f"at {level}", lz4_frame(data, level)
        yield "lz4", "with all there is", lz4_frame(data, 0, 5, 1, 1, 1, 1)
        yield "lz4", "joined, with all there is", lz4_frame(data, 0, 7, 0, 1, 1, 1)
        yield "lz4", "several", lz4_frame(data[:70000], 0) + b"\x53\x2a\x4d\x18\x05\0\0\0hello" + lz4_frame(data[70000:], 0, sum=1)
        yield "lz4", "as before 2014", struct.pack("<I", 0x184C2102) + b"".join(struct.pack("<I", len(b)) + b for b in [lz4_block(data, b"", 0)])
    if ZSTD and wants("zstd"):
        for level in (-5, 1, 3, 5, 7, 12, 19 if len(data) < 2000000 else 16): yield "zstd", f"at {level}", zstd(data, level=level, sum=1)
        yield "zstd", "without its size", zstd(data, level=3, size=0)
        yield "zstd", "with a window of 1 KB", zstd(data, level=9, window=10, size=0, sum=1)
        yield "zstd", "with a window of 64 KB", zstd(data, level=6, window=16, size=0)
        yield "zstd", "far", zstd(data, level=3, long=1, window=27, sum=1)
        yield "zstd", "several", zstd(data[:70000]) + b"\x53\x2a\x4d\x18\x05\0\0\0hello" + zstd(b"") + zstd(data[70000:], sum=1)
        for words, name in ((WORDS[0], "a dictionary"), (data[:9000], "text before it")):
            open(f"{d}/words-{name[0]}{len(data)}", "wb").write(words)
            for level in (1, 5, 15):
                for window in (0, 12): yield f"zstd:{d}/words-{name[0]}{len(data)}", f"at {level} after {name}, window {window}", zstd(data, words, level=level, sum=1, **({"window": window, "size": 0} if window else {}))
    if LZMA and wants("xz", "lzma", "lzip"):
        for level in (0, 3, 6, 9 | 1 << 31): yield "xz", f"at {level & 31}", xz(data, level, 4)
        for number in range(4, 12): yield "xz", f"with filter {number}", xz(data, 0, (0, 1, 4, 10)[number % 4], (number, 0 if number % 2 else 4096))
        for by in (1, 2, 4, 256): yield "xz", f"with differences to {by} before and jumps", xz(data, 1, 1, (3, by), (4, 0), (8, 0))
        yield "xz", "several", xz(data[:70000], 1, 0) + bytes(8) + xz(b"", 1, 1) + xz(data[70000:], 1, 10) + bytes(4)
        for level in (0, 6):
            for lc, lp, pb in ((3, 0, 2), (0, 2, 2), (4, 0, 0), (0, 4, 4)):
                b = lzma.compress(data, lzma.FORMAT_ALONE, filters=[dict(id=lzma.FILTER_LZMA1, preset=level, lc=lc, lp=lp, pb=pb)])
                yield "lzma", f"at {level} with {lc}, {lp}, {pb}", b
                yield "lzma", f"at {level} with {lc}, {lp}, {pb}, and its size", b[:5] + struct.pack("<Q", len(data)) + b[13:]
            b = lzma.compress(data, lzma.FORMAT_ALONE, preset=level)[13:]
            one = b"LZIP\1" + bytes([23]) + b + struct.pack("<IQQ", zlib.crc32(data), len(data), len(b) + 26)
            if by_liblzma("lzma_lzip_decoder", 8)(one, len(data)) == data: yield "lzip", f"at {level}", one; yield "lzip", f"several at {level}", (one + one)[:len(one)] + b"what follows"
    if wants("gdeflate"):
        for how, level, window, memory, kind in deflates(data):
            def stream(b):
                c = zlib.compressobj(level, 8, -window, memory, kind); half = c.compress(b[:len(b) // 3]) + c.flush(zlib.Z_BLOCK)
                return half + c.compress(b[len(b) // 3:]) + c.flush()
            yield "gdeflate", f"zlib's {how} dealt out", gdeflate.deal(data, stream, tight=level == 6)
        if os.path.exists(SEVEN) and data:
            def stream(b):
                stream.count += 1
                method, x = of_zip(by_seven(d, f"{name}-g{stream.count}", b, "zip", "-mm=Deflate64", "-mx=9"))
                # What it stored instead is a block of its own; a longer one than that has none.
                return x if method == 9 else b"\0" + struct.pack("<HH", len(b) // 2, len(b) // 2 ^ 0xffff) + b[:len(b) // 2] + b"\1" + struct.pack("<HH", len(b) - len(b) // 2, len(b) - len(b) // 2 ^ 0xffff) + b[len(b) // 2:]
            stream.count = 0
            yield "gdeflate", "7-Zip's Deflate64 dealt out", gdeflate.deal(data, stream, sister=True)
    if LZO:
        for what in (1, 2, 3):
            for block, flags in ((1 << 18, 1), (1 << 12, 0), (100000, 0x303)): yield "lzo", f"liblzo2's {what} in blocks of {block}, sums {flags}", lzo_file(data, what, block, flags)
    if os.path.exists(SEVEN) and data:
        for i, how in enumerate((("-mx=1", "-mmt=1"), ("-mx=9", "-ms=100k"), ("-mx=5", "-mf=BCJ"), ("-mx=5", "-mf=ARM64")) if LZMA and wants("xz") else ()): yield "xz", "7-Zip " + " ".join(how), by_seven(d, f"{name}-x{i}", data, "xz", *how)
        for level in (1, 9) if wants("deflate64") else ():
            method, b = of_zip(by_seven(d, f"{name}-{level}", data, "zip", "-mm=Deflate64", f"-mx={level}"))
            if method == 9: yield "deflate64", f"7-Zip {level}", b

def main():
    strata = sys.argv[1] if len(sys.argv) > 1 else "strata"
    only = sys.argv[2] if len(sys.argv) > 2 else ""
    if not os.path.exists(SEVEN): print("7-Zip is not here: deflate64 is not checked")
    with tempfile.TemporaryDirectory() as d:
        exe = f"{d}/files.exe"
        r = subprocess.run([strata, "build", "tests/measure/compress_files.str", "-o", exe], capture_output=True, text=True)
        if not os.path.exists(exe): sys.exit(r.stdout + r.stderr)
        jobs, count = [], {}
        if ZSTD: open(f"{d}/dictionary", "wb").write(WORDS[0])
        for name, data in kinds():
            plain = f"{d}/{name}.plain"
            open(plain, "wb").write(data)
            open(f"{d}/{name}.words", "wb").write(between(data))
            if BROTLI and between(data) and "brotli".startswith(only):
                for effort in ("Fast", "Usual", "Small", "Smallest", "Stream"):
                    p = f"{d}/{name}-{effort}.words.brotli"
                    jobs.append((f"pack\tbrotli\t{effort}\t{plain}\t{p}\t{d}/{name}.words", "brotli packed with words", f"{name}, brotli, packed with {effort} and words", data, p, lambda b, n, half=between(data): unbrotli(b, n, half)))
            if ZSTD and "zstd".startswith(only):
                # Behind the reference's dictionary, or what comes before in the same data; and as a patch to that.
                words, half = f"{d}/{name}.words", between(data)
                for effort in ("Fast", "Usual", "Small", "Smallest"):
                    p = f"{d}/{name}-{effort}.words.zstd"
                    jobs.append((f"pack\tzstd\t{effort}\t{plain}\t{p}\t{words}", "zstd packed with words", f"{name}, zstd, packed with {effort} and words", data, p, lambda b, n, half=half: unzstd(b, n, half)))
                    p = f"{d}/{name}-{effort}.dictionary.zstd"
                    jobs.append((f"pack\tzstd\t{effort}\t{plain}\t{p}\t{d}/dictionary", "zstd packed with a dictionary", f"{name}, zstd, packed with {effort} and a dictionary", data, p, lambda b, n: unzstd(b, n, WORDS[0])))
                p = f"{d}/{name}.after.zstd"
                jobs.append((f"after\tzstd\tUsual\t{plain}\t{p}\t{words}", "zstd patches", f"{name}, zstd, a patch", data, p, lambda b, n, half=half: unzstd(b, n, half)))
            for form, efforts, back in BACK:
                for effort in efforts if form.startswith(only) else ():
                    p = f"{d}/{name}-{effort}.{form}"
                    jobs.append((f"pack\t{form}\t{effort}\t{plain}\t{p}", form + " packed", f"{name}, {form}, packed with {effort}", data, p, back))
            for i, (form, how, b) in enumerate(packed(d, data, name, only)):
                if not form.startswith(only): continue
                form, _, words = form.partition(":"); p = f"{d}/{name}-{i}.{form}"
                open(p, "wb").write(b)
                for way in ("unpack",) if form in ("Z", "gdeflate") or form in NT else ("unpack", "stream"): jobs.append((f"{way}\t{form}\t{p}\t{p}.{way}\t{words}", form, f"{name}, {form}, {how}, {way}", data, f"{p}.{way}", None))
        def part(k):
            some = jobs[k::4]
            if not some: return []
            open(f"{d}/jobs{k}.txt", "w", newline="").write("".join(j[0] + "\n" for j in some))
            out = subprocess.run([exe, f"{d}/jobs{k}.txt"], capture_output=True, text=True)
            said = out.stdout.splitlines()
            bad = [f"stopped: {out.stderr}"] if len(said) != len(some) else []
            for j, s in zip(some, said):
                if s != "ok": bad.append(f"{j[2]}: {s}")
                else:
                    b = open(j[4], "rb").read()
                    if j[5]:
                        try: b = j[5](b, len(j[3]))
                        except Exception as e: b = None
                    if b != j[3]: bad.append(f"{j[2]}: other bytes")
            return bad
        with concurrent.futures.ThreadPoolExecutor(4) as x: bad = [b for some in x.map(part, range(4)) for b in some]
        for j in jobs: count[j[1]] = count.get(j[1], 0) + 1
    print("\n".join(bad[:40]))
    print(", ".join(f"{n} {f}" for f, n in sorted(count.items())), "-", len(bad), "of them wrong")
    sys.exit(1 if bad else 0)

main()
