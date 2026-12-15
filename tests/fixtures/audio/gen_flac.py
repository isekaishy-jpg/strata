"""Generate the FLAC fixtures for tests/audio_codecs.str.

Two sources of FLAC files:
  * libsndfile (via soundfile): ordinary encoder output, an independent encoder.
  * a small FLAC encoder in this file, which can emit every subframe type, every stereo
    assignment, wasted bits, both Rice methods, escaped partitions, a SEEKTABLE,
    32-bit samples, 6 channels, an ID3v2 prefix and unknown-length streams.

The expected output is produced by the real miniaudio (an MSVC build of miniaudio.h
0.11.26 wrapped in refdec.exe: `refdec in.flac out.raw s32`), so it is bit-exact
by definition. For files soundfile can also read, the result is cross-checked against it.

Per fixture we store only `<name>.s32.raw` (interleaved little-endian int32, the
left-justified sample). The s16 and f32 outputs are exact functions of it
(`s32 >> 16`, `s32 * 2**-31`); this script asserts that against refdec for every file.

Run from the repo root:  python tests/fixtures/audio/gen_flac.py [path\\to\\refdec.exe]
"""
import os
import struct
import subprocess
import sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REFDEC = os.environ.get(
    "REFDEC",
    r"C:\Users\Weaver\AppData\Local\Temp\claude\s\970699706117\scratchpad\ref\refdec.exe",
)
if len(sys.argv) > 1:
    REFDEC = sys.argv[1]


# ---------------------------------------------------------------------------------
# CRCs and bit writer

def crc8(data):
    crc = 0
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
    return crc


def crc16(data):
    crc = 0
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x8005) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


class BW:
    def __init__(self):
        self.v = 0
        self.n = 0

    def put(self, val, bits):
        if bits == 0:
            return
        self.v = (self.v << bits) | (val & ((1 << bits) - 1))
        self.n += bits

    def signed(self, val, bits):
        self.put(val & ((1 << bits) - 1), bits)

    def unary(self, q):
        self.put(1, q + 1)

    def pad(self):
        if self.n % 8:
            self.put(0, 8 - self.n % 8)

    def bytes(self):
        assert self.n % 8 == 0
        return self.v.to_bytes(self.n // 8, "big") if self.n else b""


def utf8_num(n):
    if n < 0x80:
        return bytes([n])
    for count, lim in ((2, 1 << 11), (3, 1 << 16), (4, 1 << 21), (5, 1 << 26), (6, 1 << 31), (7, 1 << 36)):
        if n < lim:
            break
    out = []
    for _ in range(count - 1):
        out.append(0x80 | (n & 0x3F))
        n >>= 6
    lead = (0xFF << (8 - count)) & 0xFF
    out.append(lead | n)
    return bytes(reversed(out))


# ---------------------------------------------------------------------------------
# Residual coding

def zigzag(r):
    return (r << 1) if r >= 0 else ((-r << 1) - 1)


def rice_bits(vals, k):
    return sum((zigzag(int(v)) >> k) + 1 + k for v in vals)


def write_residual(bw, resid, block, order, method, porder, escape_parts=()):
    """`resid` are the residuals of samples order..block-1."""
    bw.put(method, 2)
    bw.put(porder, 4)
    nparts = 1 << porder
    pos = 0
    kbits = 4 if method == 0 else 5
    kmax = (1 << kbits) - 2
    for p in range(nparts):
        n = block // nparts - (order if p == 0 else 0)
        part = resid[pos:pos + n]
        pos += n
        if p in escape_parts:
            width = max([int(v).bit_length() + 1 for v in part] + [1])
            bw.put((1 << kbits) - 1, kbits)
            bw.put(width, 5)
            for v in part:
                bw.signed(int(v), width)
            continue
        best = min(range(0, kmax + 1), key=lambda k: rice_bits(part, k))
        bw.put(best, kbits)
        for v in part:
            u = zigzag(int(v))
            bw.unary(u >> best)
            bw.put(u & ((1 << best) - 1), best)


FIXED = {0: [], 1: [1], 2: [2, -1], 3: [3, -3, 1], 4: [4, -6, 4, -1]}


def lpc_coefs(x, order, prec):
    """Quantised LPC coefficients (floating point least squares, then rounded)."""
    x = np.asarray(x, dtype=np.float64)
    n = len(x)
    rows = np.array([x[i - order:i][::-1] for i in range(order, n)])
    target = x[order:]
    c, *_ = np.linalg.lstsq(rows, target, rcond=None)
    cmax = max(abs(c).max(), 1e-9)
    shift = 0
    while cmax * (1 << (shift + 1)) < (1 << (prec - 1)) and shift < 15:
        shift += 1
    q = [int(round(v * (1 << shift))) for v in c]
    lim = (1 << (prec - 1)) - 1
    q = [max(-lim - 1, min(lim, v)) for v in q]
    return q, shift


def write_subframe(bw, x, bits, plan):
    """Write one subframe. `x` are the (already wasted-bit-shifted) samples."""
    kind = plan["kind"]
    wasted = plan.get("wasted", 0)
    block = len(x)
    code = {"const": 0, "verbatim": 1}.get(kind)
    if kind == "fixed":
        code = 8 | plan["order"]
    if kind == "lpc":
        code = 32 | (plan["order"] - 1)
    bw.put(0, 1)
    bw.put(code, 6)
    bw.put(1 if wasted else 0, 1)
    if wasted:
        bw.put(1, wasted)  # wasted-1 zeros then a one
    if kind == "const":
        bw.signed(int(x[0]), bits)
    elif kind == "verbatim":
        for v in x:
            bw.signed(int(v), bits)
    elif kind == "fixed":
        order = plan["order"]
        for v in x[:order]:
            bw.signed(int(v), bits)
        coef = FIXED[order]
        resid = [int(x[i]) - sum(c * int(x[i - 1 - j]) for j, c in enumerate(coef)) for i in range(order, block)]
        write_residual(bw, resid, block, order, plan.get("method", 0), plan.get("porder", 0), plan.get("escape", ()))
    else:
        order = plan["order"]
        prec = plan.get("prec", 12)
        for v in x[:order]:
            bw.signed(int(v), bits)
        q, shift = lpc_coefs(x, order, prec)
        bw.put(prec - 1, 4)
        bw.signed(shift, 5)
        for c in q:
            bw.signed(c, prec)
        resid = [int(x[i]) - (sum(c * int(x[i - 1 - j]) for j, c in enumerate(q)) >> shift) for i in range(order, block)]
        write_residual(bw, resid, block, order, plan.get("method", 0), plan.get("porder", 0), plan.get("escape", ()))


RATE_CODES = {88200: 1, 176400: 2, 192000: 3, 8000: 4, 16000: 5, 22050: 6, 24000: 7, 32000: 8, 44100: 9, 48000: 10, 96000: 11}
BPS_CODES = {8: 1, 12: 2, 16: 4, 20: 5, 24: 6, 32: 7}
BLOCK_CODES = {192: 1, 576: 2, 1152: 3, 2304: 4, 4608: 5, 256: 8, 512: 9, 1024: 10, 2048: 11, 4096: 12, 8192: 13, 16384: 14, 32768: 15}


def encode_frame(chans, bps, rate, assign, plans, frame_no, sample_no, variable, rate_code=None, bps_code=True):
    """chans: list of per-channel int arrays (already in coded form for stereo modes)."""
    block = len(chans[0])
    hdr = bytearray([0xFF, 0xF8 | (1 if variable else 0)])
    extra_block = b""
    if block in BLOCK_CODES:
        bcode = BLOCK_CODES[block]
    elif block <= 256:
        bcode, extra_block = 6, bytes([block - 1])
    else:
        bcode, extra_block = 7, struct.pack(">H", block - 1)
    extra_rate = b""
    if rate_code is not None:
        rcode, extra_rate = rate_code
    elif rate in RATE_CODES:
        rcode = RATE_CODES[rate]
    elif rate % 1000 == 0 and rate // 1000 < 256:
        rcode, extra_rate = 12, bytes([rate // 1000])
    elif rate < 65536:
        rcode, extra_rate = 13, struct.pack(">H", rate)
    else:
        rcode, extra_rate = 14, struct.pack(">H", rate // 10)
    bpscode = BPS_CODES[bps] if bps_code else 0
    hdr.append((bcode << 4) | rcode)
    hdr.append((assign << 4) | (bpscode << 1))
    hdr += utf8_num(sample_no if variable else frame_no)
    hdr += extra_block + extra_rate
    hdr.append(crc8(bytes(hdr)))
    bw = BW()
    for x, plan in zip(chans, plans):
        side_extra = 0
        if (assign in (8, 10) and plan["idx"] == 1) or (assign == 9 and plan["idx"] == 0):
            side_extra = 1
        w = plan.get("wasted", 0)
        xs = [int(v) >> w for v in x]
        if w:
            assert all((int(v) & ((1 << w) - 1)) == 0 for v in x), "samples not multiples of 2**wasted"
        write_subframe(bw, xs, bps + side_extra - w, plan)
    bw.pad()
    body = bytes(hdr) + bw.bytes()
    return body + struct.pack(">H", crc16(body))


def streaminfo(minb, maxb, rate, ch, bps, total):
    v = (rate << 44) | ((ch - 1) << 41) | ((bps - 1) << 36) | total
    return struct.pack(">HH", minb, maxb) + b"\x00" * 6 + struct.pack(">Q", v) + b"\x00" * 16


def meta_block(typ, data, last):
    return bytes([(0x80 if last else 0) | typ]) + len(data).to_bytes(3, "big") + data


def build_flac(frames, rate, ch, bps, total, maxb, seek_every=0, extra_meta=(), id3=False, unknown_total=False, placeholders=0):
    """frames: list of already-encoded frame bytes with (first_sample, nsamples)."""
    minb = min(f[2] for f in frames)
    blocks = [meta_block(0, streaminfo(minb, maxb, rate, ch, bps, 0 if unknown_total else total), False)]
    offs = []
    off = 0
    for data, first, n in frames:
        offs.append((first, off, n))
        off += len(data)
    if seek_every:
        pts = offs[::seek_every]
        sp = b"".join(struct.pack(">QQH", a, b, c) for a, b, c in pts)
        sp += b"".join(struct.pack(">QQH", 0xFFFFFFFFFFFFFFFF, 0, 0) for _ in range(placeholders))
        blocks.append(meta_block(3, sp, False))
    for t, d in extra_meta:
        blocks.append(meta_block(t, d, False))
    # mark the last metadata block
    last = blocks[-1]
    blocks[-1] = bytes([last[0] | 0x80]) + last[1:]
    head = b"fLaC" + b"".join(blocks)
    out = head + b"".join(f[0] for f in frames)
    base = len(head)
    build_flac.offsets = []
    for data, first, n in frames:
        build_flac.offsets.append(base)
        base += len(data)
    if id3:
        body = b"\x00" * 37
        sz = len(body)
        syn = bytes([(sz >> 21) & 0x7F, (sz >> 14) & 0x7F, (sz >> 7) & 0x7F, sz & 0x7F])
        out = b"ID3\x04\x00\x00" + syn + body + out
    return out


# ---------------------------------------------------------------------------------
# Test signals

def signal(n, ch, bps, seed, amp=0.6):
    rng = np.random.default_rng(seed)
    t = np.arange(n)
    base = (np.sin(t / 17.0) * 0.5 + np.sin(t / 5.3) * 0.3 + np.sin(t / 91.0) * 0.2)
    out = []
    for c in range(ch):
        x = base * (1.0 - 0.15 * c) + 0.006 * rng.standard_normal(n) + 0.1 * np.sin(t / (11.0 + 3 * c))
        out.append(np.round(x * amp * (2 ** (bps - 1) - 1) / 1.1).astype(np.int64))
    return out


def stereo_modes(l, r, assign):
    if assign == 1:
        return [l, r]
    side = l - r
    if assign == 8:
        return [l, side]
    if assign == 9:
        return [side, r]
    mid = (l + r) >> 1
    return [mid, side]


def refdec(path, fmt="s32"):
    out = path + "." + fmt + ".tmp"
    r = subprocess.run([REFDEC, path, out, fmt], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError("refdec failed: " + r.stdout + r.stderr)
    dtype = {"s32": "<i4", "s16": "<i2", "f32": "<f4"}[fmt]
    data = np.fromfile(out, dtype=dtype)
    os.remove(out)
    return data, r.stdout.strip()


def save(name, data):
    path = os.path.join(HERE, name)
    with open(path, "wb") as f:
        f.write(data)
    return path


def reference(name):
    """Write <name>.s32.raw from refdec and check s16/f32 are exact functions of it."""
    path = os.path.join(HERE, name)
    s32, info = refdec(path, "s32")
    s16, _ = refdec(path, "s16")
    f32, _ = refdec(path, "f32")
    assert np.array_equal(s16.astype(np.int64), s32.astype(np.int64) >> 16), name + ": s16"
    assert np.array_equal(f32, (s32.astype(np.float64) / 2147483648.0).astype(np.float32)), name + ": f32"
    s32.astype("<i4").tofile(path + ".s32.raw")
    print("%-28s %6d bytes  %s" % (name, os.path.getsize(path), info))
    return s32


def plan_for(rng, idx, block, kinds, bps=16):
    kind = kinds[rng.integers(len(kinds))]
    p = {"idx": idx, "kind": kind}
    if kind == "fixed":
        p["order"] = int(rng.integers(0, 5))
    elif kind == "lpc":
        p["order"] = int(rng.integers(1, 13))
        p["prec"] = int(rng.integers(8, 15))
    if kind in ("fixed", "lpc"):
        order = p["order"]
        for po in range(4, -1, -1):
            if block % (1 << po) == 0 and block // (1 << po) > order:
                p["porder"] = int(rng.integers(0, po + 1))
                break
        p["method"] = 1 if bps >= 20 else int(rng.integers(0, 2))
        if p["porder"] > 0 and rng.random() < 0.25:
            p["escape"] = (0,)
    return p


import collections
STATS = collections.Counter()


def make_file(frames_spec, rate, ch, bps, seed, kinds, assign_for, **kw):
    """frames_spec: list of block sizes. assign_for(frame_index) -> channel assignment."""
    total = sum(frames_spec)
    rng = np.random.default_rng(seed)
    sig = signal(total, ch, bps, seed + 1)
    frames = []
    pos = 0
    for fi, block in enumerate(frames_spec):
        seg = [s[pos:pos + block] for s in sig]
        assign = assign_for(fi)
        coded = stereo_modes(seg[0], seg[1], assign) if ch == 2 else seg
        plans = [plan_for(rng, i, block, kinds, bps) for i in range(ch)]
        # a quiet frame every so often exercises constant subframes
        if fi % 5 == 2:
            for i in range(ch):
                coded[i] = np.full(block, 12345 >> (16 - min(bps, 16)) if bps < 16 else 12345, dtype=np.int64)
                plans[i] = {"idx": i, "kind": "const"}
        if fi % 7 == 3:
            # wasted bits on channel 0: multiples of 8
            coded[0] = (coded[0] >> 3) << 3
            plans[0]["wasted"] = 3
        for pl in plans:
            STATS[pl["kind"]] += 1
            STATS["assign%d" % assign] += 1
            if pl.get("escape"):
                STATS["escape"] += 1
            if pl.get("wasted"):
                STATS["wasted"] += 1
            if "method" in pl:
                STATS["rice%d" % pl["method"]] += 1
            if pl.get("porder"):
                STATS["partitioned"] += 1
            if pl["kind"] == "lpc" and bps + pl.get("prec", 12) + max(pl["order"], 1).bit_length() > 32:
                STATS["lpc64"] += 1
        data = encode_frame(coded, bps, rate, assign, plans, fi, pos, kw.get("variable", False),
                            rate_code=kw.get("rate_code"))
        frames.append((data, pos, block))
        pos += block
    return build_flac(frames, rate, ch, bps, total, max(frames_spec), **{k: v for k, v in kw.items() if k in (
        "seek_every", "extra_meta", "id3", "unknown_total", "placeholders")}), sig


def main():
    made = []

    # --- libsndfile-encoded files (independent encoder)
    import soundfile as sf
    rng = np.random.default_rng(7)
    n = 1500
    t = np.arange(n)
    l = (np.sin(t / 19.0) * 16000 + rng.integers(-300, 300, n)).astype(np.int16)
    r = (l * 0.6 + np.sin(t / 7.0) * 3000).astype(np.int16)
    sf.write(os.path.join(HERE, "flac_sf_s16_stereo.flac"), np.stack([l, r], 1), 44100, format="FLAC", subtype="PCM_16")
    m24 = (np.sin(t / 23.0) * 5_000_000 + rng.integers(-5000, 5000, n)).astype(np.int32)
    sf.write(os.path.join(HERE, "flac_sf_s24_mono.flac"), m24, 48000, format="FLAC", subtype="PCM_24")
    s8 = (np.sin(t / 13.0) * 90).astype(np.int32) << 24
    sf.write(os.path.join(HERE, "flac_sf_s8_mono.flac"), s8, 8000, format="FLAC", subtype="PCM_S8")
    for name in ("flac_sf_s16_stereo.flac", "flac_sf_s24_mono.flac", "flac_sf_s8_mono.flac"):
        s32 = reference(name)
        # soundfile reads the same file back: it must agree with refdec exactly
        back, _ = sf.read(os.path.join(HERE, name), dtype="int32")
        assert np.array_equal(back.reshape(-1), s32), name + ": soundfile and miniaudio disagree"
        made.append(name)

    # --- own encoder: every subframe type, all stereo modes, SEEKTABLE, wasted bits
    kinds = ["fixed", "lpc", "verbatim", "lpc", "fixed"]
    modes = [1, 8, 9, 10]
    data, _ = make_file([256] * 6 + [100], 44100, 2, 16, 11, kinds, lambda i: modes[i % 4],
                        seek_every=2, placeholders=1)
    SEEK_FRAMES = list(build_flac.offsets)
    save("flac_my_seek.flac", data)
    reference("flac_my_seek.flac")

    # no seek table, unknown total length: forces the brute-force seek path
    data, _ = make_file([256, 256, 300, 256, 100], 22050, 2, 16, 12, kinds, lambda i: modes[(i + 1) % 4], unknown_total=True,
                        variable=True)
    save("flac_my_unknown_length.flac", data)
    reference("flac_my_unknown_length.flac")

    # seek table absent but length known: the binary-search path
    data, _ = make_file([128] * 8 + [50], 48000, 2, 16, 13, kinds, lambda i: modes[i % 4])
    save("flac_my_noseektable.flac", data)
    reference("flac_my_noseektable.flac")

    # 24-bit stereo, variable block size (UTF-8 sample numbers), an odd sample-rate code
    data, _ = make_file([200, 400, 200, 333], 11025, 2, 24, 14, kinds, lambda i: modes[(i + 2) % 4],
                        variable=True)
    save("flac_my_s24_var.flac", data)
    reference("flac_my_s24_var.flac")

    # 32-bit stereo: dr_flac decodes this one in 64-bit integers
    data, _ = make_file([256, 256, 100], 96000, 2, 32, 15, ["fixed", "verbatim", "lpc"], lambda i: modes[i % 4])
    save("flac_my_s32.flac", data)
    reference("flac_my_s32.flac")

    # six channels, 20-bit, escaped partitions via the plan below
    data, _ = make_file([128, 128, 64], 48000, 6, 20, 16, kinds, lambda i: 5)
    save("flac_my_6ch_s20.flac", data)
    reference("flac_my_6ch_s20.flac")

    # 12-bit mono, small constant rates via the 'kHz' rate code, blocks of 100 (8-bit size code)
    data, _ = make_file([100, 100, 100, 100, 37], 12000, 1, 12, 17, kinds, lambda i: 0)
    save("flac_my_s12_mono.flac", data)
    reference("flac_my_s12_mono.flac")

    # ID3v2 tag in front, plus padding, application and vorbis comment blocks to skip
    extra = ((1, b"\x00" * 50), (2, b"abcdXYZ"), (4, b"\x08\x00\x00\x00vendor!!" + b"\x00\x00\x00\x00"))
    data, _ = make_file([256, 256, 256], 44100, 2, 16, 18, kinds, lambda i: modes[i % 4], seek_every=1, extra_meta=extra, id3=True)
    save("flac_my_id3.flac", data)
    reference("flac_my_id3.flac")

    # --- damaged copies of flac_my_seek.flac
    src = open(os.path.join(HERE, "flac_my_seek.flac"), "rb").read()
    # truncated in the middle of a frame
    save("flac_my_truncated.flac", src[: len(src) * 3 // 5])
    reference("flac_my_truncated.flac")
    # one byte flipped inside the payload of the 3rd frame: its CRC-16 fails
    bad = bytearray(src)
    bad[SEEK_FRAMES[2] + 60] ^= 0x55
    save("flac_my_badcrc.flac", bytes(bad))
    reference("flac_my_badcrc.flac")

    # A PADDING block that claims to be longer than the file: dr_flac gives up on the
    # metadata ("invalid data"), goes back to byte 42 and finds the first frame by its
    # sync code.
    src2 = open(os.path.join(HERE, "flac_my_noseektable.flac"), "rb").read()
    info = bytearray(src2[4:42])
    info[0] &= 0x7F
    pad = bytes([0x81]) + (5000).to_bytes(3, "big") + b"\x00" * 30
    save("flac_my_badmeta.flac", b"fLaC" + bytes(info) + pad + src2[42:])
    reference("flac_my_badmeta.flac")

    print("subframe/feature coverage across the own-encoder fixtures:", dict(sorted(STATS.items())))
    print("done")


if __name__ == "__main__":
    main()
