"""Regenerate every oracle_* fixture used by tests/audio_oracle.str.

The expected outputs come from the REAL miniaudio 0.11.26 driven by tests/fixtures/audio/refcore.c, built
with MSVC (the same cl and the same miniaudio.h that gen_codecs.py uses). Run from a normal prompt: the
script writes a small .bat that calls vcvars64.bat and then cl, so no developer prompt is needed. The
four builds it makes are, by hand (from a "x64 Native Tools" prompt, in an empty build directory, with
<ma> the directory that contains miniaudio.h):

    cl /nologo /O1 /fp:precise /I<ma>                                      /Fe:refcore_sse2.exe  refcore.c
    cl /nologo /O1 /fp:precise /I<ma> /DMA_USE_REFERENCE_CONVERSION_APIS   /Fe:refcore_ref.exe   refcore.c
    cl /nologo /O2 /fp:precise /I<ma>                                      /Fe:refcore_o2.exe    refcore.c
    cl /nologo /O2 /fp:precise /I<ma> /DMA_USE_REFERENCE_CONVERSION_APIS   /Fe:refcore_o2ref.exe refcore.c

`refcore_sse2` is the default x64 build (miniaudio then runs its SSE2 f32 -> s16 path whenever both
buffers are 16 byte aligned and at least 8 samples are converted). `refcore_ref` forces the reference
conversions, which is what kit/audio/convert.str ports, and is the source of every fixture. The other
two prove that the results do not depend on the optimizer. miniaudio's asserts are on (no NDEBUG).

usage (from the `kit` folder):
    python tests/fixtures/audio/gen_oracle.py --miniaudio <dir with miniaudio.h> [--work <build dir>] [--vcvars <vcvars64.bat>] [--only conv,misc,lcg,ring,src,buf]

Needs numpy. Inputs are seeded (numpy default_rng) or fixed formulas: a rerun gives byte-identical files.
Besides the fixtures it runs these checks and writes what it finds to oracle_report.txt:
  * the SSE2 build against the reference build on every conversion (only f32 -> s16 differs),
  * the /O2 builds against the /O1 builds (identical),
  * dithered conversions run as the first call in a fresh process against the reseeded in-process runs,
  * a Python transcription of the dithering converters using miniaudio's ma_lcg (an ma_uint32 state)
    against the real output, and the same transcription with the port's signed generator
    (oracle_conv_modelA.bin, so that the port's dither LOGIC can be tested while its generator differs).

Files (everything starts with oracle_, all little endian). A file is a stream of records:
int32 kind, a, b, c, d, nbytes, then nbytes of data padded to a multiple of 4.

    oracle_conv_in.bin        kind 1: input arrays (a = id, c = samples) used by conv and misc
    oracle_conv_ref.bin       kind 2: ma_pcm_convert, reference build. a = in id | out format << 8, b = dither,
                              c = samples, d = 1 when the destination was misaligned
    oracle_conv_sse2diff.bin  the kind 2 records where the default (SSE2) build differs from the reference build
    oracle_conv_modelA.bin    kind 2 for the dithering pairs with the port's generator (see above)
    oracle_misc_ref.bin       kinds 50-56: interleave, clip, volume, volume + clip, db, mix
    oracle_lcg_in.bin, oracle_lcg_ref.bin   kinds 40-46: ma_lcg, ma_align, frame helpers, ma_aligned_malloc
    oracle_ring_trace.bin, oracle_ring_ref.bin   kinds 60/61: ma_rb / ma_pcm_rb operation traces and results
    oracle_src_scn.bin, oracle_src_ref.bin, oracle_src_names.txt   kinds 70/71: ma_data_source scenarios
    oracle_buf_scn.bin, oracle_buf_ref.bin       kinds 80/81: ma_audio_buffer_ref / ma_audio_buffer scenarios
    oracle_port_patches.diff  the changes to kit/audio/{util,source_base}.str that make the port match every
                              fixture (written by hand, applied to a scratch copy to prove it)
    oracle_report.txt         what the last full run found
"""
import argparse
import os
import struct
import subprocess
import sys
import tempfile

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
DEFAULT_VCVARS = r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat"

# --------------------------------------------------------------------------- container


def rec(kind, a=0, b=0, c=0, d=0, data=b""):
    data = bytes(data)
    pad = (-len(data)) % 4
    return struct.pack("<6i", kind, a, b, c, d, len(data)) + data + b"\0" * pad


def read_recs(path):
    buf = open(path, "rb").read()
    out = []
    i = 0
    while i < len(buf):
        kind, a, b, c, d, n = struct.unpack_from("<6i", buf, i)
        i += 24
        out.append((kind, a, b, c, d, buf[i:i + n]))
        i += (n + 3) & ~3
    return out


def write(name, recs):
    path = os.path.join(HERE, name)
    with open(path, "wb") as f:
        for r in recs:
            f.write(r)
    return path


# --------------------------------------------------------------------------- inputs

N = 611  # not a multiple of 8, so the SSE2 loop and its leftover loop both run

IN_U8, IN_S16, IN_S24, IN_S32, IN_F32, IN_F32X, IN_S32V, IN_I64F, IN_I64S, IN_I32S, IN_U8H, IN_S16H, IN_S24H, IN_S32H, IN_S16S = range(15)
IN_DB_LIN, IN_DB_DB, IN_VOLS = 30, 31, 40


def pack_s24(vals):
    out = bytearray()
    for v in vals:
        v = int(v) & 0xFFFFFF
        out += bytes((v & 255, (v >> 8) & 255, (v >> 16) & 255))
    return bytes(out)


def fill(rng, specials, n, lo, hi, near_lo=None, near_hi=None, ramp=True):
    """specials, then a ramp across the range, then values hugging both ends, then uniform random."""
    vals = list(specials)
    if ramp:
        vals += [int(x) for x in np.linspace(lo, hi, 64)]
    if near_hi is not None:
        vals += [int(hi - x) for x in rng.integers(0, near_hi, 60)]
        vals += [int(lo + x) for x in rng.integers(0, near_lo, 60)]
    k = n - len(vals)
    vals += [int(x) for x in rng.integers(lo, hi + 1, k, dtype=np.int64)]
    return vals[:n]


def conv_inputs():
    rng = np.random.default_rng(20260901)
    r = []
    u8 = fill(rng, [0, 1, 2, 126, 127, 128, 129, 130, 253, 254, 255], N, 0, 255, 8, 8)
    r.append(rec(1, IN_U8, 0, N, 0, bytes(u8)))
    s16 = fill(rng, [-32768, -32767, -32766, -1, 0, 1, 32766, 32767, -128, 127, 128, -129, 255, 256, -256, -255,
                     32640, 32639, -32640, -32641, 0x7F7F, 0x7F80, 0x7FFF, 0x4000, -0x4000], N, -32768, 32767, 300, 300)
    r.append(rec(1, IN_S16, 0, N, 0, np.array(s16, "<i2").tobytes()))
    s24v = fill(rng, [-8388608, -8388607, -1, 0, 1, 8388606, 8388607, 0x7FFF00, 0x7FFFFF, -0x7FFF00, 0x7F0000, 255, 256,
                      -255, -256, 0x800000 - 0x80, 0x123456, -0x123456], N, -8388608, 8388607, 0x900000, 0x900000)
    r.append(rec(1, IN_S24, 0, N, 0, pack_s24(s24v)))
    s32 = fill(rng, [-2147483648, -2147483647, -1, 0, 1, 2147483646, 2147483647, 0x7FFFFF00, 0x7FFFFFFF - 0x7FFFFF,
                     -2147483648 + 0x7FFFFF, 0x7FFF0000, 65535, 65536, -65536, 0x00800000, 0x00FFFFFF, 0x7F800000], N,
               -2147483648, 2147483647, 0x900000, 0x900000)
    r.append(rec(1, IN_S32, 0, N, 0, np.array(s32, "<i4").tobytes()))

    # f32 in range: thresholds, ends, then dense random
    spec = [-1.0, 1.0, 0.0, -0.0, 0.5, -0.5, 1 / 32767, -1 / 32767, 1 / 32768, -1 / 32768, 0.99999, -0.99999,
            1 - 2 ** -24, -(1 - 2 ** -24), 127.5 / 127.5 - 1e-7, 1e-40, -1e-40, 0.003921568627, 1 / 127, -1 / 128,
            0.99998, 0.5 + 2 ** -17, 2 ** -24, 3 / 32767]
    f = list(spec)
    f += [float(np.float32(k / 127.5 - 1)) for k in range(0, 256, 5)]
    f += [float(np.float32(k / 32767)) for k in range(-32767, 32768, 1311)]
    k = N - len(f) - 100
    f += [float(x) for x in rng.uniform(-1, 1, k)]
    f += [float(x) for x in rng.normal(0, 0.4, 50).clip(-1, 1)]
    f += [float(np.float32(1 - x)) for x in rng.uniform(0, 2e-4, 25)]
    f += [float(np.float32(-1 + x)) for x in rng.uniform(0, 2e-4, 25)]
    f = np.array(f[:N], "<f4")
    r.append(rec(1, IN_F32, 0, N, 0, f.tobytes()))

    # f32 outside [-1, 1] (finite and infinite, never NaN); around -1.0000305 = -32768/32767
    spec = [1.0001, -1.0001, 1.5, -1.5, 2.0, -2.0, 4.0, -4.0, 100.0, -100.0, 1e10, -1e10, 1e30, -1e30,
            3.4028234e38, -3.4028234e38, float("inf"), float("-inf"), 1.00003, -1.00003, -1.0000305, -1.0000306,
            -1.0000304, -1.000031, 1.0000305, 1.0000306, -1.00005, 1.00004, -1.0, 1.0, 0.0]
    f = list(spec)
    f += [float(x) for x in rng.uniform(-4, 4, 160)]
    f += [float(x) for x in rng.uniform(-1.0002, 1.0002, 160)]
    f += [float(x) for x in rng.uniform(-1, 1, N - len(f))]
    f = np.array(f[:N], "<f4")
    r.append(rec(1, IN_F32X, 0, N, 0, f.tobytes()))

    # s32 kept below 2^31 - 128 so that float(x) stays inside int32 (volume factor tests)
    v = np.array(s32, np.int64).clip(-2147483648, 2147483520)
    r.append(rec(1, IN_S32V, 0, N, 0, v.astype("<i4").tobytes()))

    i64 = [-2 ** 63, 2 ** 63 - 1, 0, 1, -1, 2 ** 62, -2 ** 62, 2 ** 31, -2 ** 31, 2 ** 31 - 1, -2 ** 31 - 1, 2 ** 31 + 1,
           8388607, 8388608, -8388608, -8388609, 8388606, -8388607, 2 ** 40, -2 ** 40]
    i64 += [int(x) for x in rng.integers(-2 ** 63, 2 ** 63 - 1, 100, dtype=np.int64, endpoint=True)]
    i64 += [int(x) for x in rng.integers(-2 ** 33, 2 ** 33, 120)]
    i64 += [int(x) for x in rng.integers(-9000000, 9000000, 200)]
    i64 += [int(x) for x in rng.integers(-2 ** 31 - 300, 2 ** 31 + 300, N - len(i64))]
    r.append(rec(1, IN_I64F, 0, N, 0, np.array(i64[:N], "<i8").tobytes()))
    i64s = [0, 1, -1, 2 ** 40, -2 ** 40, 8388607, -8388608, 8388608, -8388609, 2 ** 31, -2 ** 31, 2 ** 31 - 1]
    i64s += [int(x) for x in rng.integers(-2 ** 40, 2 ** 40, 200)]
    i64s += [int(x) for x in rng.integers(-2 ** 24, 2 ** 24, 200)]
    i64s += [int(x) for x in rng.integers(-2 ** 33, 2 ** 33, N - len(i64s))]
    r.append(rec(1, IN_I64S, 0, N, 0, np.array(i64s[:N], "<i8").tobytes()))
    i32s = [0, 1, -1, 4000000, -4000000, 100000, -100000, 32767, -32768, 32768, -32769, 255, -256, 127, -128, 128]
    i32s += [int(x) for x in rng.integers(-4000000, 4000001, 200)]
    i32s += [int(x) for x in rng.integers(-40000, 40001, 200)]
    i32s += [int(x) for x in rng.integers(-4000, 4001, N - len(i32s))]
    r.append(rec(1, IN_I32S, 0, N, 0, np.array(i32s[:N], "<i4").tobytes()))

    # half scale (|x| <= max/2) for volume factors above 1 and below 0
    r.append(rec(1, IN_U8H, 0, N, 0, bytes(min(x, 127) for x in u8)))
    r.append(rec(1, IN_S16H, 0, N, 0, np.array(s16, np.int64).clip(-16384, 16383).astype("<i2").tobytes()))
    r.append(rec(1, IN_S24H, 0, N, 0, pack_s24(np.array(s24v, np.int64).clip(-4194304, 4194303))))
    r.append(rec(1, IN_S32H, 0, N, 0, np.array(s32, np.int64).clip(-1073741824, 1073741823).astype("<i4").tobytes()))

    s16s = [0, 1, -1, 127, -128, 128, -129, 16000, -16000, 255, -255, 256, -256, 1000, -1000, 8000, -8000, 16383, -16384]
    s16s += [int(x) for x in rng.integers(-2000, 2001, 300)]
    s16s += [int(x) for x in rng.integers(-16000, 16001, N - len(s16s))]
    r.append(rec(1, IN_S16S, 0, N, 0, np.array(s16s[:N], '<i2').tobytes()))

    # db
    lin = [1.0, 0.5, 2.0, 0.1, 10.0, 1e-3, 1e-6, 100.0, 0.7071068, 0.25, 4.0, 1000.0, 0.99, 1.0001]
    lin += [float(x) for x in np.exp(rng.uniform(np.log(1e-6), np.log(1e3), 120))]
    r.append(rec(1, IN_DB_LIN, 0, len(lin), 0, np.array(lin, "<f4").tobytes()))
    db = [0.0, -6.0206, 6.0206, -20.0, 20.0, -60.0, -120.0, 40.0, -3.0103, -0.1, 0.1, -96.0, 12.0, -1.0, 1.0]
    db += [float(x) for x in rng.uniform(-120, 60, 120)]
    r.append(rec(1, IN_DB_DB, 0, len(db), 0, np.array(db, "<f4").tobytes()))
    vols = [0.0, 0.25, 0.5, 0.75, 1.0, 0.999, 1 / 3, 0.0039, 0.004,                      # volume factors
            -1.0, -0.5, 1.5, 2.0,                                                          # big and negative
            0.0, 1.0, 0.5, 0.3, 1.5, 2.0, -0.5, -1.0, 0.0039, 0.99, 1 / 3,                  # volume and clip
            0.0, 1.0, 0.5, -0.3, 2.5, 0.0039, 1.0000001,                                   # mix
            0.5, -1.25, 3.0]                                                               # per channel gains
    r.append(rec(1, IN_VOLS, 0, len(vols), 0, np.array(vols, "<f4").tobytes()))
    return r


def lcg_inputs():
    seeds = [4321, 1, 2, 44487, 44488, 44489, 2147483646, 987654321, 0, -1, -4321, -2147483647, 123456789, 7]
    out = [rec(40, s, 0, 256, 0) for s in seeds]
    rng = np.random.default_rng(7)
    steps = [1, 2, 3, 100, 4321, 20000, 44486, 44487] + [int(x) for x in rng.integers(1, 44488, 150)]
    return out + [rec(45, s) for s in steps]


# --------------------------------------------------------------------------- dither emulation
#
# miniaudio's ma_lcg keeps its state in an ma_uint32: state = (48271 * state) % 2147483647 is plain
# unsigned arithmetic (the 32-bit product wraps). Model "E" below is that. The port (util.str) wraps
# a SIGNED state and takes C's truncated remainder instead (model "A"), which yields negative states.
# These emulations transcribe the reference converters; E must reproduce the real miniaudio output
# byte for byte (checked below), and A is what the port computes (kept as oracle_conv_modelA.bin so the
# port's dither logic can be tested on its own while its generator differs).


def _wrap32(x):
    x &= 0xFFFFFFFF
    return x - (1 << 32) if x >= (1 << 31) else x


class Lcg:
    M = 2147483647

    def __init__(self, model, seed=4321):
        self.model = model
        self.st = seed & 0xFFFFFFFF if model == "E" else _wrap32(seed)

    def s32(self):
        if self.model == "E":
            self.st = ((48271 * self.st) & 0xFFFFFFFF) % self.M
        else:
            p = _wrap32(48271 * self.st)
            q = abs(p) % self.M
            self.st = -q if p < 0 else q
        return self.st

    def u32(self):
        return self.s32() & 0xFFFFFFFF

    def rf(self, lo, hi):
        lo, hi = np.float32(lo), np.float32(hi)
        x = np.float32(self.s32() / 2147483647.0)
        return np.float32(lo + np.float32(x * np.float32(hi - lo)))

    def rs(self, lo, hi):
        if lo == hi:
            return lo
        return lo + self.u32() // (0xFFFFFFFF // (hi - lo + 1) + 1)


def _df(l, dm, lo, hi):
    if dm == 0:
        return np.float32(0)
    if dm == 1:
        return l.rf(lo, hi)
    a = l.rf(lo, 0)
    b = l.rf(0, hi)
    return np.float32(a + b)


def _ds(l, dm, lo, hi):
    if dm == 0:
        return 0
    if dm == 1:
        return l.rs(lo, hi)
    a = l.rs(lo, 0)
    b = l.rs(0, hi)
    return a + b


def _clip(x):
    return np.float32(-1) if x < -1 else (np.float32(1) if x > 1 else x)


def emulate_dither(model, fin, fout, dm, vals):
    """Reference (non SIMD) conversion of the dithering pairs. vals: python ints (integer formats,
    24-bit already sign extended) or np.float32. Returns the output bytes. None if the pair does not dither."""
    l = Lcg(model)
    out = []
    with np.errstate(all="ignore"):
        if fin == 2 and fout == 1:       # s16 -> u8
            for x in vals:
                x = int(x)
                d = _ds(l, dm, -0x80, 0x7F)
                x = _wrap32(x + d) if x + d <= 0x7FFF else 0x7FFF
                x = ((x + 0x8000) & 0xFFFF) - 0x8000      # (ma_int16) narrowing
                out.append(((x >> 8) + 128) & 255)
            return bytes(out)
        if fin in (3, 4) and fout in (1, 2):   # s24 / s32 -> u8 / s16
            lo, hi = (-0x800000, 0x7FFFFF) if fout == 1 else (-0x8000, 0x7FFF)
            for x in vals:
                x = int(x) << 8 if fin == 3 else int(x)
                d = _ds(l, dm, lo, hi)
                x = _wrap32(x + d) if x + d <= 0x7FFFFFFF else 0x7FFFFFFF
                out.append(((x >> 24) + 128) & 255 if fout == 1 else (x >> 16) & 0xFFFF)
            return bytes(out) if fout == 1 else np.array(out, "<u2").tobytes()
        if fin == 5 and fout in (1, 2):  # f32 -> u8 / s16
            if fout == 1:
                lo, hi = np.float32(1) / np.float32(-128), np.float32(1) / np.float32(127)
            else:
                lo, hi = np.float32(1) / np.float32(-32768), np.float32(1) / np.float32(32767)
            for x in vals:
                x = np.float32(np.float32(x) + _df(l, dm, lo, hi))
                x = _clip(x)
                if fout == 1:
                    x = np.float32(np.float32(x + np.float32(1)) * np.float32(127.5))
                    out.append(int(x))
                else:
                    out.append(int(np.float32(x * np.float32(32767))) & 0xFFFF)
            return bytes(out) if fout == 1 else np.array(out, "<u2").tobytes()
    return None


def unpack_input(r):
    """The input record as python values: signed ints, or float32."""
    id_, data = r[1], r[5]
    fmt = {IN_U8: 1, IN_S16: 2, IN_S24: 3, IN_S32: 4, IN_F32: 5, IN_F32X: 5}[id_]
    if fmt == 2:
        return fmt, np.frombuffer(data, "<i2")
    if fmt == 3:
        a = np.frombuffer(data, np.uint8).reshape(-1, 3).astype(np.int64)
        v = a[:, 0] | (a[:, 1] << 8) | (a[:, 2] << 16)
        return fmt, np.where(v >= (1 << 23), v - (1 << 24), v)
    if fmt == 4:
        return fmt, np.frombuffer(data, "<i4")
    if fmt == 5:
        return fmt, np.frombuffer(data, "<f4")
    return fmt, np.frombuffer(data, np.uint8)


def sect_dither(ref_recs, ins):
    """Check the transcription of the converters against the real output (model E), write model A."""
    outs = []
    checked = 0
    bad = 0
    for x in ref_recs:
        id_, fout = x[1] & 255, x[1] >> 8
        if id_ not in (IN_S16, IN_S24, IN_S32, IN_F32, IN_F32X) or x[2] == 0 or x[4] != 0:
            continue
        fin, vals = unpack_input(ins[id_])
        vals = vals[: x[3]]
        e = emulate_dither("E", fin, fout, x[2], vals)
        if e is None:
            continue
        checked += 1
        if e != x[5]:
            bad += 1
            say(f"dither: transcription of the reference converter (model E) differs from miniaudio: in={id_} out={fout} dither={x[2]} count={x[3]}")
        a = emulate_dither("A", fin, fout, x[2], vals)
        outs.append(rec(2, x[1], x[2], x[3], x[4], a))
    write("oracle_conv_modelA.bin", outs)
    say(f"dither: {checked} dithered records: miniaudio's ma_lcg (uint32 state) emulation reproduces {checked - bad} of them byte for byte")


# --------------------------------------------------------------------------- build and run


def vc_run(vcvars, cmd, cwd):
    """Run a command line inside a VS developer environment (through a throwaway .bat file)."""
    bat = os.path.join(cwd, "_build.bat")
    with open(bat, "w", newline="") as f:
        f.write("@echo off\r\n" + 'call "' + vcvars + '" >nul\r\n' + cmd + "\r\n")
    return subprocess.run(["cmd", "/c", bat], cwd=cwd, capture_output=True, text=True)


def build(args, work):
    os.makedirs(work, exist_ok=True)
    src = os.path.join(HERE, "refcore.c")
    inc = os.path.abspath(args.miniaudio)
    exes = {}
    for tag, flags in (("sse2", "/O1"), ("ref", "/O1 /DMA_USE_REFERENCE_CONVERSION_APIS"), ("o2", "/O2"),
                       ("o2ref", "/O2 /DMA_USE_REFERENCE_CONVERSION_APIS")):
        exe = os.path.join(work, f"refcore_{tag}.exe")
        obj = os.path.join(work, f"refcore_{tag}.obj")
        cmd = f'cl /nologo {flags} /fp:precise /I"{inc}" /Fo:"{obj}" /Fe:"{exe}" "{src}"'
        print("==", cmd, flush=True)
        p = vc_run(args.vcvars, cmd, work)
        if p.returncode != 0 or not os.path.exists(exe):
            print(p.stdout, p.stderr)
            sys.exit("build failed")
        exes[tag] = exe
    return exes


def run(exe, *a):
    p = subprocess.run([exe, *map(str, a)], capture_output=True, text=True)
    if p.returncode != 0:
        print(p.stdout, p.stderr)
        sys.exit(f"{exe} {' '.join(map(str, a))} failed with {p.returncode}")
    return p.stdout


# --------------------------------------------------------------------------- sections

report = []
EXTRA = {}


def say(msg):
    print(msg, flush=True)
    report.append(msg)


def sect_lcg(exes):
    inp = write("oracle_lcg_in.bin", lcg_inputs())
    out = os.path.join(HERE, "oracle_lcg_ref.bin")
    run(exes["ref"], "lcg", inp, out)
    for tag in ("sse2", "o2", "o2ref"):
        tmp = out + "." + tag
        run(exes[tag], "lcg", inp, tmp)
        if open(tmp, "rb").read() != open(out, "rb").read():
            say(f"lcg/util: the {tag} build differs from the reference build")
        os.remove(tmp)


def sect_conv(exes, work):
    inp = write("oracle_conv_in.bin", conv_inputs())
    ref = os.path.join(HERE, "oracle_conv_ref.bin")
    run(exes["ref"], "conv", inp, ref)
    sse = os.path.join(work, "conv_sse2.bin")
    o2 = os.path.join(work, "conv_o2.bin")
    o2ref = os.path.join(work, "conv_o2ref.bin")
    run(exes["sse2"], "conv", inp, sse)
    run(exes["o2"], "conv", inp, o2)
    run(exes["o2ref"], "conv", inp, o2ref)
    if open(o2ref, "rb").read() != open(ref, "rb").read():
        say("conv: the /O2 reference build differs from the /O1 reference build")
    else:
        say("conv: /O2 and /O1 builds of the reference conversions are identical")
    a = read_recs(ref)
    b = read_recs(sse)
    assert len(a) == len(b)
    diffs = []
    names = ["?", "u8", "s16", "s24", "s32", "f32"]
    for x, y in zip(a, b):
        assert x[:5] == y[:5]
        if x[5] != y[5]:
            diffs.append(y)
            say(f"conv: SSE2 build differs from reference: in={x[1] & 255} -> {names[x[1] >> 8]} dither={x[2]} count={x[3]} dst_misaligned={x[4]}")
    write("oracle_conv_sse2diff.bin", [rec(*d[:5], d[5]) for d in diffs])
    sect_dither(a, {r[1]: r for r in read_recs(inp) if r[0] == 1})
    say(f"conv: {len(a)} reference records, {len(diffs)} differ in the SSE2 build")
    # the O2 build is the SSE2 path again: it must equal the SSE2 build exactly (optimizer independence)
    if open(o2, "rb").read() != open(sse, "rb").read():
        say("conv: /O2 and /O1 builds of the default (SSE2) path differ")
    else:
        say("conv: /O2 and /O1 builds of the default (SSE2) path are identical")
    # fresh processes: the first dithered call in a process, no reseeding
    fresh_ok = True
    recs = {(r[1], r[2], r[3], r[4]): r for r in a}
    for (fid, ofmt, dm, count) in [(IN_S16, 1, 2, 611), (IN_S32, 2, 1, 611), (IN_F32, 2, 2, 611), (IN_F32, 1, 2, 33), (IN_S24, 2, 2, 611), (IN_S24, 1, 1, 611), (IN_F32X, 2, 1, 9), (IN_S32, 1, 2, 611)]:
        for tag in ("ref", "sse2"):
            h = run(exes[tag], "fresh", inp, fid, ofmt, dm, count).strip()
            want = None
            src = a if tag == "ref" else b
            for x in src:
                if x[1] == (fid | (ofmt << 8)) and x[2] == dm and x[3] == count and x[4] == 0:
                    want = fnv(x[5])
            if want is None or h != "%08x" % want:
                fresh_ok = False
                say(f"conv: fresh-process result differs from the reseeded one: {tag} in={fid} out={ofmt} dither={dm} count={count}")
    if fresh_ok:
        say("conv: fresh-process dithered conversions equal the reseeded ones (ref and SSE2 builds)")


def fnv(b):
    h = 2166136261
    for x in b:
        h = ((h ^ x) * 16777619) & 0xFFFFFFFF
    return h


def sect_misc(exes):
    inp = os.path.join(HERE, "oracle_conv_in.bin")
    out = os.path.join(HERE, "oracle_misc_ref.bin")
    run(exes["ref"], "misc", inp, out)
    for tag in ("sse2", "o2", "o2ref"):
        tmp = out + "." + tag
        run(exes[tag], "misc", inp, tmp)
        if open(tmp, "rb").read() != open(out, "rb").read():
            a = read_recs(out)
            b = read_recs(tmp)
            bad = [(x[0], x[1], x[2]) for x, y in zip(a, b) if x != y]
            say(f"misc: the {tag} build differs from the reference build in records (kind,a,b): {bad[:10]}")
        os.remove(tmp)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--miniaudio", required=True, help="directory containing miniaudio.h (0.11.26)")
    ap.add_argument("--work", default=os.path.join(tempfile.gettempdir(), "strata_oracle_work"))
    ap.add_argument("--vcvars", default=DEFAULT_VCVARS)
    ap.add_argument("--only", default="conv,misc,lcg,ring,src,buf")
    args = ap.parse_args()
    only = set(args.only.split(","))
    exes = build(args, args.work)
    if "conv" in only or "misc" in only:
        if "conv" in only:
            sect_conv(exes, args.work)
        else:
            write("oracle_conv_in.bin", conv_inputs())
    if "misc" in only:
        sect_misc(exes)
    if "lcg" in only:
        sect_lcg(exes)
    for name in ("ring", "src", "buf"):
        if name in only and name in globals().get("EXTRA", {}):
            EXTRA[name](exes)
    with open(os.path.join(HERE, "oracle_report.txt"), "w") as f:
        f.write("\n".join(report) + "\n")


# --------------------------------------------------------------------------- ring traces

OP_INIT, OP_ACQ_W, OP_COMMIT_W, OP_ACQ_R, OP_COMMIT_R, OP_SEEK_R, OP_SEEK_W, OP_RESET, OP_DS_READ, OP_NOP = range(10)


def ring_traces():
    """Seeded random operation traces for ma_rb (mode 0, bytes) and ma_pcm_rb (mode 1, frames).
    Commits are expressed as a fraction (/256) of the last acquired region, so a trace stays
    well formed whatever the ring does; traces flagged misuse (d = 1) add extra bytes to commits."""
    rng = np.random.default_rng(424242)
    out = []
    tid = 0

    def make(mode, sub, count, stride, flags, fmt, ch, nops, misuse, reinit=False):
        nonlocal tid
        ops = []

        def add(op, a=0, b=0, c=0, d=0):
            ops.append((op, a, b, c, d))

        add(OP_INIT, sub, count, stride, flags | (fmt << 8) | (ch << 16))
        size = sub
        while len(ops) < nops:
            wts = np.array([0.28, 0.24, 0.12, 0.08, 0.08, 0.02, 0.10 if mode else 0.0, 0.02, 0.01 if reinit else 0.0])
            kind = rng.choice(["w", "r", "wr", "sr", "sw", "reset", "ds", "nop", "init"], p=wts / wts.sum())
            kind = str(kind)

            def n_acq():
                return int(rng.choice([0, 1, 2, max(1, size // 3), max(1, size // 2), size, size + 1, size * 2,
                                       int(rng.integers(0, 2 * size + 2))]))

            def frac():
                return int(rng.choice([256, 256, 256, 128, 0, 1, int(rng.integers(0, 257))]))

            def extra():
                if misuse:
                    return int(rng.integers(0, size + 1)) if rng.random() < 0.3 else 0
                return size + 1 if rng.random() < 0.02 else 0

            if kind == "w":
                add(OP_ACQ_W, n_acq()); add(OP_COMMIT_W, frac(), extra())
            elif kind == "r":
                add(OP_ACQ_R, n_acq()); add(OP_COMMIT_R, frac(), extra())
            elif kind == "wr":
                add(OP_ACQ_W, n_acq()); add(OP_ACQ_R, n_acq()); add(OP_COMMIT_W, frac(), extra()); add(OP_COMMIT_R, frac(), extra())
            elif kind == "sr":
                # raw (b = 0) seeks can push a pointer past the other one, so only misuse traces and the
                # invalid size + 1 are raw; the others are clamped to what is available (b = 1)
                v = int(rng.choice([0, 1, 2, size // 2, size, size + 1, int(rng.integers(0, size + 2))]))
                add(OP_SEEK_R, v, 0 if (misuse or v == size + 1) else 1)
            elif kind == "sw":
                v = int(rng.choice([0, 1, 2, size // 3, size // 2, size, int(rng.integers(0, size + 1))]))
                add(OP_SEEK_W, v, 0 if misuse else 1)
            elif kind == "reset":
                add(OP_RESET)
            elif kind == "ds":
                add(OP_DS_READ, int(rng.choice([0, 1, 2, max(1, size // 2), size, size + 3, int(rng.integers(0, 2 * size + 2))])))
            elif kind == "nop":
                add(OP_NOP)
            elif kind == "init":
                add(OP_INIT, sub, count, stride, flags | (fmt << 8) | (ch << 16))
        data = b"".join(struct.pack("<5i", *o) for o in ops)
        out.append(rec(60, tid, mode, len(ops), 1 if misuse else 0, data))
        tid += 1

    # byte rings: size, sub-buffer count, stride (caller buffer only), flags 1 = caller buffer, 2 = clear on write acquire
    for sub in (1, 2, 3, 7, 8, 13, 32, 100, 255):
        make(0, sub, 1, 0, 0, 0, 0, 160, False)
    for sub, count, stride, flags in ((8, 3, 0, 0), (20, 3, 0, 1), (20, 4, 40, 1), (16, 2, 16, 1 | 2), (64, 1, 0, 2), (33, 1, 0, 1 | 2), (9, 1, 12, 1)):
        make(0, sub, count, stride, flags, 0, 0, 160, False)
    make(0, 40, 2, 0, 0, 0, 0, 200, False, reinit=True)
    # pcm rings: format 1 u8, 2 s16, 3 s24, 4 s32, 5 f32
    for sub, fmt, ch in ((1, 2, 2), (2, 1, 1), (5, 2, 1), (8, 3, 2), (16, 5, 2), (33, 4, 3), (64, 2, 2), (128, 5, 1), (7, 3, 5)):
        make(1, sub, 1, 0, 0, fmt, ch, 160, False)
    make(1, 12, 3, 0, 1 | 2, 2, 2, 160, False)
    make(1, 12, 3, 16, 1, 5, 2, 160, False)
    make(1, 20, 1, 0, 0, 2, 2, 200, False, reinit=True)
    # misuse: commits larger than what was acquired
    for sub in (8, 32, 100):
        make(0, sub, 1, 0, 0, 0, 0, 160, True)
    for sub, fmt, ch in ((16, 2, 2), (10, 5, 1)):
        make(1, sub, 1, 0, 0, fmt, ch, 160, True)
    # init errors, one op each: byte ring size 0 / sub count 0 / too big, pcm channels 0
    for mode, a, b, c, d in ((0, 0, 1, 0, 0), (0, 4, 0, 0, 0), (0, 0x7FFFFFFF, 1, 0, 0), (0, 0x7FFFFFE1, 1, 0, 0x100000),
                             (1, 0, 1, 0, 2 << 8 | 2 << 16), (1, 4, 1, 0, 2 << 8 | 0 << 16), (1, 4, 0, 0, 2 << 8 | 2 << 16)):
        if a == 0x7FFFFFE1:
            continue   # would allocate 2 GB when valid
        data = struct.pack("<5i", OP_INIT, a, b, c, d) + struct.pack("<5i", OP_ACQ_W, 4, 0, 0, 0) + struct.pack("<5i", OP_NOP, 0, 0, 0, 0)
        out.append(rec(60, tid, mode, 3, 0, data))
        tid += 1
    return out


def sect_ring(exes):
    inp = write("oracle_ring_trace.bin", ring_traces())
    out = os.path.join(HERE, "oracle_ring_ref.bin")
    run(exes["ref"], "ring", inp, out)
    for tag in ("sse2", "o2"):
        tmp = out + "." + tag
        run(exes[tag], "ring", inp, tmp)
        if open(tmp, "rb").read() != open(out, "rb").read():
            say(f"ring: the {tag} build differs from the reference build")
        os.remove(tmp)
    say(f"ring: {len(read_recs(inp))} traces")


EXTRA["ring"] = sect_ring


# --------------------------------------------------------------------------- data source scenarios

(S_LOOP, S_RANGE, S_LP, S_NEXT, S_CUR, S_CB, S_READ, S_SEEK, S_FWD, S_Q, S_SEC, S_SECS) = range(12)

# scenario classes (the `d`-less id ranges tests/audio_oracle.str uses): see src_scenarios()
SRC_CLASSES = {}


def src_scenarios():
    """Scenarios for ma_data_source_*: a list of (class, record). Every scenario is a few mono f32 ramp
    sources (length, base), a setup (loop flag, range, loop points, chain links) and a mixed run of reads,
    seeks, forward seeks and queries. Classes keep every read short enough that the documented loop-point
    deviation cannot show, except class 'wild' and the hand written divergence scenarios."""
    rng = np.random.default_rng(777001)
    out = []

    def pack(cls, lens, ops, mode=0):
        data = b"".join(struct.pack("<2i", n, 100 * (i + 1)) for i, n in enumerate(lens))
        data += b"".join(struct.pack("<5i", *o) for o in ops)
        out.append((cls, rec(70, len(out), len(lens), len(ops), mode, data)))

    def common(ops, ln, pos, rl, readmax, allow_fwd=True, loop=False, cnt=28):
        """Append a random run on source 0 whose reads are at most readmax and whose cursor (pos, kept
        exactly when `pos` is not None) lets forward seeks stay inside a lap. ln = length of the lap
        (range or source), rl = start of the lap in source frames."""
        for _ in range(cnt):
            r = rng.random()
            if r < 0.50:
                k = int(rng.integers(1, readmax + 1))
                ops.append((S_READ, 0, k, 0, 0))
                if pos is not None:
                    rem = k
                    while rem > 0:
                        av = ln - pos
                        if rem <= av:
                            pos += rem
                            rem = 0
                        elif loop:
                            rem -= av
                            pos = 0
                        else:
                            rem = 0
                            pos = ln
            elif r < 0.65:
                f = int(rng.integers(0, ln + 1))
                ops.append((S_SEEK, 0, f, 0, 0))
                pos = f
            elif r < 0.75 and allow_fwd and pos is not None and ln - pos >= 1:
                m = int(rng.integers(1, ln - pos + 1))
                ops.append((S_FWD, 0, m, 0, 0))
                pos += m
            elif r < 0.90:
                ops.append((S_Q, 0, 0, 0, 0))
            elif r < 0.95:
                ops.append((S_SEC, 0, int(rng.integers(0, ln + 1)), 0, 0))
                pos = None
            elif allow_fwd and pos is not None and ln - pos >= 1:
                # seek_seconds is a forward seek: keep it inside the lap (see the hand written
                # scenarios for what miniaudio does when a forward seek crosses the end of a source)
                ops.append((S_SECS, 0, int(rng.integers(1, ln - pos + 1)), 0, 0))
                pos = None
            else:
                ops.append((S_Q, 0, 0, 0, 0))
        return ops

    # A: plain sources
    for _ in range(14):
        n = int(rng.integers(1, 21))
        out_ops = [(S_Q, 0, 0, 0, 0)]
        common(out_ops, n, 0, 0, n + 3, loop=False)
        pack("plain", [n], out_ops)
    # B: looping sources, reads up to three laps (every read here ends a lap with a short read, or exactly)
    for _ in range(14):
        n = int(rng.integers(1, 21))
        ops = [(S_LOOP, 0, 1, 0, 0)]
        common(ops, n, 0, 0, 3 * n, loop=True)
        if rng.random() < 0.5:
            ops += [(S_LOOP, 0, 0, 0, 0), (S_Q, 0, 0, 0, 0)]
            common(ops, n, None, 0, n + 2, loop=False, cnt=8)
        pack("loop", [n], ops)
    # C: ranges, not looping
    for _ in range(14):
        n = int(rng.integers(6, 31))
        beg = int(rng.integers(0, n // 2))
        end = int(rng.integers(beg + 1, n + 1)) if rng.random() < 0.8 else -1
        ln = (end if end >= 0 else n) - beg
        ops = [(S_RANGE, 0, beg, end, 0), (S_Q, 0, 0, 0, 0)]
        common(ops, ln, 0, beg, ln + 3, loop=False)
        pack("range", [n], ops)
    # D: ranges, looping, no loop points: reads up to one lap
    for _ in range(14):
        n = int(rng.integers(6, 31))
        beg = int(rng.integers(0, n // 2))
        end = int(rng.integers(beg + 2, n + 1))
        ln = end - beg
        ops = [(S_RANGE, 0, beg, end, 0), (S_LOOP, 0, 1, 0, 0), (S_Q, 0, 0, 0, 0)]
        common(ops, ln, 0, beg, ln, loop=True)
        pack("range_loop", [n], ops)
    # E: loop points (with and without a range): reads up to the length of the loop section
    for _ in range(18):
        n = int(rng.integers(8, 31))
        beg, end, setup = 0, n, []
        if rng.random() < 0.4:
            beg = int(rng.integers(0, n // 3))
            end = int(rng.integers(beg + 4, n + 1))
            setup.append((S_RANGE, 0, beg, end, 0))
        ln = end - beg
        lb = int(rng.integers(0, ln // 2 + 1))
        le = int(rng.integers(lb + 1, ln + 1))
        setup += [(S_LP, 0, lb, le, 0), (S_LOOP, 0, 1, 0, 0), (S_Q, 0, 0, 0, 0)]
        ops = list(setup)
        # seek positions stay below the loop end: pretend the lap is le long
        common(ops, le, 0, beg, le - lb, allow_fwd=False, loop=True)
        pack("loop_points", [n], ops)
    # F: chains of 2-4 sources: set_next, set_next_callback, set_current; not looping
    for _ in range(18):
        ns = int(rng.integers(2, 5))
        lens = [int(rng.integers(1, 12)) for _ in range(ns)]
        ops = []
        style = int(rng.integers(0, 3))
        if style == 0:
            ops += [(S_NEXT, i, i + 1, 0, 0) for i in range(ns - 1)]
        elif style == 1:
            ops += [(S_CB, i, i + 1 if i < ns - 1 else -1, 0, 0) for i in range(ns)]
        else:
            ops += [(S_NEXT, i, i + 1, 0, 0) for i in range(ns - 1)] + [(S_CUR, 0, 0, 0, 0)]
        if rng.random() < 0.3:
            ops.append((S_RANGE, 1, 0, max(1, lens[1] // 2), 0))
        for _ in range(16):
            r = rng.random()
            if r < 0.7:
                ops.append((S_READ, 0, int(rng.integers(1, sum(lens) + 4)), 0, 0))
            elif r < 0.78:
                ops.append((S_Q, 0, 0, 0, 0))
            elif r < 0.86:
                ops.append((S_SEEK, 0, 0, 0, 0))
                ops.append((S_CUR, 0, 0, 0, 0))
            elif r < 0.93:
                s = int(rng.integers(0, ns))
                ops.append((S_Q, s, 0, 0, 0))
            else:
                ops.append((S_CUR, 0, int(rng.integers(0, ns)), 0, 0))
        pack("chain", lens, ops)
    # a source whose onRead never signals the end together with data (returns success on short reads)
    # is mode 1; kept separate so its behaviour is documented, see tests
    # wild: everything at once, any read size (these find the documented deviation and its relatives)
    for _ in range(40):
        ns = int(rng.integers(1, 4))
        lens = [int(rng.integers(1, 25)) for _ in range(ns)]
        ops = []
        if rng.random() < 0.5:
            beg = int(rng.integers(0, lens[0] // 2 + 1))
            ops.append((S_RANGE, 0, beg, int(rng.integers(beg, lens[0] + 1)) if rng.random() < 0.8 else -1, 0))
        if rng.random() < 0.6:
            lb = int(rng.integers(0, lens[0] // 2 + 1))
            ops.append((S_LP, 0, lb, int(rng.integers(lb, lens[0] + 1)) if rng.random() < 0.8 else -1, 0))
        if rng.random() < 0.6:
            ops.append((S_LOOP, 0, 1, 0, 0))
        for i in range(ns - 1):
            ops.append((S_NEXT, i, i + 1, 0, 0))
        for _ in range(24):
            r = rng.random()
            if r < 0.55:
                ops.append((S_READ, 0, int(rng.integers(1, 3 * max(lens) + 2)), 0, 0))
            elif r < 0.68:
                ops.append((S_SEEK, 0, int(rng.integers(0, max(lens) + 3)), 0, 0))
            elif r < 0.80:
                ops.append((S_FWD, 0, int(rng.integers(1, 2 * max(lens) + 2)), 0, 0))
            elif r < 0.92:
                ops.append((S_Q, 0, 0, 0, 0))
            else:
                ops.append((S_RANGE, 0, int(rng.integers(0, 5)), int(rng.integers(5, max(lens[0], 2) + 6)), 0))
        pack("wild", lens, ops)
    return out


def src_hand_scenarios(base_id):
    """Hand written scenarios: (name, lens, ops, mode). Their ids follow the random ones."""
    L = lambda b: (S_LOOP, 0, b, 0, 0)  # noqa: E731
    R = lambda n: (S_READ, 0, n, 0, 0)  # noqa: E731
    sc = []
    # the deviation: loop points, a single read spanning the loop end more than once
    sc.append(("loop points, one read over three laps", [10], [(S_LP, 0, 2, 5, 0), L(1), R(12)], 0))
    sc.append(("loop points, one read over two wraps", [10], [(S_LP, 0, 2, 5, 0), L(1), R(9)], 0))
    sc.append(("loop points, two reads of 5 each over one wrap", [10], [(S_LP, 0, 2, 5, 0), L(1), R(5), R(5), R(5)], 0))
    sc.append(("loop points, 24 frames in single frame reads", [10], [(S_LP, 0, 2, 5, 0), L(1)] + [R(1)] * 24, 0))
    sc.append(("range loop, a read of 2.5 laps", [10], [(S_RANGE, 0, 2, 6, 0), L(1), R(10)], 0))
    sc.append(("range loop, a read of exactly 2 laps", [10], [(S_RANGE, 0, 2, 6, 0), L(1), R(8)], 0))
    sc.append(("loop to end of source, read of 3 laps", [10], [L(1), R(30)], 0))
    sc.append(("loop to end of source, read of 2 laps + 1", [10], [L(1), R(21)], 0))
    # sources that report the end only as an empty read
    sc.append(("source that never reports AT_END with data, loop, read of 25", [10], [L(1), R(25)], 1))
    sc.append(("source that never reports AT_END with data, loop, 3 reads of 10", [10], [L(1), R(10), R(10), R(10)], 1))
    sc.append(("source that never reports AT_END with data, plain read to the end", [10], [R(4), R(10), R(3)], 1))
    # seeks
    sc.append(("range 2..6 then seek(5): absolute 7 is past the range end", [10], [(S_RANGE, 0, 2, 6, 0), (S_SEEK, 0, 5, 0, 0), R(10), (S_Q, 0, 0, 0, 0)], 0))
    sc.append(("range 2..6 then seek(4) (the last frame), read, seek(7)", [10], [(S_RANGE, 0, 2, 6, 0), (S_SEEK, 0, 4, 0, 0), R(10), (S_SEEK, 0, 7, 0, 0)], 0))
    sc.append(("range 2..6 loop 1..3: cursor beyond the loop end after setting loop points", [10], [(S_RANGE, 0, 2, 6, 0), L(1), R(3), (S_LP, 0, 0, 2, 0), R(6)], 0))
    sc.append(("loop points set after the cursor passed the loop end", [10], [L(1), R(7), (S_LP, 0, 2, 5, 0), R(8)], 0))
    sc.append(("forward seek across the end of a plain source", [10], [R(4), (S_FWD, 0, 15, 0, 0), (S_Q, 0, 0, 0, 0), R(3)], 0))
    sc.append(("forward seek across the end of a looping source", [10], [L(1), (S_FWD, 0, 25, 0, 0), (S_Q, 0, 0, 0, 0), R(3)], 0))
    sc.append(("forward seek to exactly the end then past it", [10], [(S_FWD, 0, 10, 0, 0), (S_FWD, 0, 1, 0, 0), (S_Q, 0, 0, 0, 0)], 0))
    sc.append(("forward seek across a range end", [10], [(S_RANGE, 0, 2, 6, 0), (S_FWD, 0, 9, 0, 0), (S_Q, 0, 0, 0, 0), R(2)], 0))
    sc.append(("forward seek inside a lap of loop points", [10], [(S_LP, 0, 2, 7, 0), L(1), (S_FWD, 0, 4, 0, 0), R(6)], 0))
    sc.append(("forward seek across the loop end", [10], [(S_LP, 0, 2, 7, 0), L(1), R(5), (S_FWD, 0, 6, 0, 0), R(4)], 0))
    # chains and loops
    sc.append(("a looping chain head never reaches the next source", [4, 3], [(S_NEXT, 0, 1, 0, 0), L(1), R(11)], 0))
    sc.append(("chain, second source looping on its own", [4, 3], [(S_NEXT, 0, 1, 0, 0), (S_LOOP, 1, 1, 0, 0), R(11)], 0))
    sc.append(("chain callback returns NULL straight away", [4, 3], [(S_CB, 0, -1, 0, 0), R(11), R(2)], 0))
    sc.append(("chain A -> B -> A through callbacks, 3 reads", [4, 3], [(S_CB, 0, 1, 0, 0), (S_CB, 1, 0, 0, 0), R(5), R(5), R(5)], 0))
    sc.append(("set_current to the second source of a pair", [4, 3], [(S_NEXT, 0, 1, 0, 0), (S_CUR, 0, 1, 0, 0), R(5)], 0))
    sc.append(("set_current NULL without a chain reads the source itself", [4, 3], [(S_CUR, 0, -1, 0, 0), R(5)], 0))
    sc.append(("set_current NULL with a next source ends the chain", [4, 3], [(S_NEXT, 0, 1, 0, 0), (S_CUR, 0, -1, 0, 0), R(5)], 0))
    # invalid arguments
    sc.append(("range with end < beg, loop point with end < beg and beyond the range", [10], [(S_RANGE, 0, 5, 3, 0), (S_LP, 0, 5, 3, 0), (S_RANGE, 0, 2, 6, 0), (S_LP, 0, 1, 8, 0), (S_LP, 0, 1, 6, 0), (S_LP, 0, 0, -1, 0), (S_Q, 0, 0, 0, 0)], 0))
    sc.append(("read of 0 frames and of 1", [10], [R(0), R(1), (S_FWD, 0, 0, 0, 0), (S_Q, 0, 0, 0, 0)], 0))
    sc.append(("seek to second and seek seconds", [1000], [(S_SEC, 0, 250, 0, 0), (S_Q, 0, 0, 0, 0), (S_SECS, 0, 100, 0, 0), (S_Q, 0, 0, 0, 0), (S_SEC, 0, 5000, 0, 0), (S_SECS, 0, 900, 0, 0), (S_SECS, 0, 900, 0, 0)], 0))
    sc.append(("seek_to_second, seek_seconds with a range and loop points", [1000], [(S_RANGE, 0, 100, 600, 0), (S_LP, 0, 50, 300, 0), (S_SEC, 0, 120, 0, 0), (S_Q, 0, 0, 0, 0), (S_SECS, 0, 30, 0, 0), (S_Q, 0, 0, 0, 0), (S_SEC, 0, 600, 0, 0), (S_SEC, 0, 601, 0, 0)], 0))
    sc.append(("set_range moves the cursor inside the range", [20], [R(3), (S_RANGE, 0, 10, 15, 0), (S_Q, 0, 0, 0, 0), R(2), (S_RANGE, 0, 0, 4, 0), (S_Q, 0, 0, 0, 0), (S_RANGE, 0, 2, -1, 0), (S_Q, 0, 0, 0, 0)], 0))
    return sc


def sect_src(exes):
    recs = src_scenarios()
    base = len(recs)
    out = [r for _, r in recs]
    hand = src_hand_scenarios(base)
    for i, (name, lens, ops, mode) in enumerate(hand):
        data = b"".join(struct.pack("<2i", n, 100 * (j + 1)) for j, n in enumerate(lens))
        data += b"".join(struct.pack("<5i", *o) for o in ops)
        out.append(rec(70, base + i, len(lens), len(ops), mode, data))
    inp = write("oracle_src_scn.bin", out)
    ref = os.path.join(HERE, "oracle_src_ref.bin")
    run(exes["ref"], "src", inp, ref)
    for tag in ("sse2", "o2"):
        tmp = ref + "." + tag
        run(exes[tag], "src", inp, tmp)
        if open(tmp, "rb").read() != open(ref, "rb").read():
            say(f"src: the {tag} build differs from the reference build")
        os.remove(tmp)
    counts = {}
    for c, _ in recs:
        counts[c] = counts.get(c, 0) + 1
    say(f"src: {len(out)} scenarios ({', '.join(f'{k} {v}' for k, v in counts.items())}, {len(hand)} hand written from id {base})")
    with open(os.path.join(HERE, "oracle_src_names.txt"), "w") as f:
        f.write(f"{base}\n")
        for i, (name, *_rest) in enumerate(hand):
            f.write(f"{base + i} {name}\n")


EXTRA["src"] = sect_src


# --------------------------------------------------------------------------- audio buffers

(B_READ, B_SEEK, B_MAP, B_UNMAP, B_Q, B_DSREAD, B_DSSEEK, B_DSLOOP, B_DSQ, B_SETDATA) = range(10)


def buf_scenarios():
    rng = np.random.default_rng(88118)
    out = []

    def make(btype, fmt, ch, frames, nops=34):
        ops = []
        for _ in range(nops):
            r = rng.random()
            span = max(frames, 1)
            can_loop = frames > 0
            if r < 0.22:
                ops.append((B_READ, int(rng.integers(0, 2 * span + 3)), int(rng.integers(0, 2)) if can_loop else 0, 0))
            elif r < 0.32:
                ops.append((B_SEEK, int(rng.integers(0, span + 3)), 0, 0))
            elif r < 0.42:
                ops.append((B_MAP, int(rng.integers(0, span + 3)), 0, 0))
                ops.append((B_UNMAP, -1 if rng.random() < 0.7 else int(rng.integers(0, span + 2)), 0, 0))
            elif r < 0.50:
                ops.append((B_Q, 0, 0, 0))
            elif r < 0.68 and can_loop:
                ops.append((B_DSREAD, int(rng.integers(0, 2 * span + 3)), 0, 0))
            elif r < 0.75 and can_loop:
                ops.append((B_DSSEEK, int(rng.integers(0, span + 3)), 0, 0))
            elif r < 0.82 and can_loop:
                ops.append((B_DSLOOP, int(rng.integers(0, 2)), 0, 0))
            elif r < 0.88 and can_loop:
                ops.append((B_DSQ, 0, 0, 0))
            elif r < 0.92 and btype == 0:
                ops.append((B_SETDATA, int(rng.integers(1, span + 1)), 0, 0))
            else:
                ops.append((B_Q, 0, 0, 0))
        data = b"".join(struct.pack("<4i", *o) for o in ops)
        out.append(rec(80, len(out), btype, len(ops), fmt | (ch << 8) | (frames << 16), data))

    for btype in (0, 1, 2, 3):
        for fmt, ch in ((1, 1), (2, 2), (3, 1), (4, 3), (5, 2)):
            for frames in (1, 5, 12):
                make(btype, fmt, ch, frames)
    make(0, 2, 2, 0)        # an empty reference buffer is allowed
    make(0, 5, 1, 0, 12)
    for btype in (1, 2, 3):
        make(btype, 2, 2, 0, 3)  # frames = 0: miniaudio refuses
    return out


def sect_buf(exes):
    inp = write("oracle_buf_scn.bin", buf_scenarios())
    out = os.path.join(HERE, "oracle_buf_ref.bin")
    run(exes["ref"], "buf", inp, out)
    for tag in ("sse2", "o2"):
        tmp = out + "." + tag
        run(exes[tag], "buf", inp, tmp)
        if open(tmp, "rb").read() != open(out, "rb").read():
            say(f"buf: the {tag} build differs from the reference build")
        os.remove(tmp)
    say(f"buf: {len(read_recs(inp))} scenarios")


EXTRA["buf"] = sect_buf


if __name__ == "__main__":
    main()
