#!/usr/bin/env python3
"""Generate the fixtures for tests/audio_resample.str.

Everything here is an independent re-implementation, in numpy/Python, of what
miniaudio 0.11.26 documents and does; none of it is derived from the Strata port.
It writes five files next to this script:

  resample_linear.bin   linear resampler runs (f32 and s16, mono/stereo/5.1,
                        ratio changes), with the in/out frame counts of every call
  resample_counts.bin   expected-output / required-input frame counts
  resample_chan.bin     channel converter runs (every conversion path)
  resample_maps.bin     every standard channel map, 1..40 channels
  resample_conv.bin     end-to-end data converter runs

The channel-map tables and the plane ratio table are read from the miniaudio.h
source itself (set MINIAUDIO_H, or pass the path as the first argument), because
transcribing 450 numbers by hand twice is how errors get in. All arithmetic is
written out here: float32 operations are done one at a time on numpy float32
values so every intermediate rounds as it does in C.

The binary layout is little endian. Each file is a series of cases; every case
starts with a header of 16 int32 words (documented per file below) followed by
its payload. Run:  python gen_resample.py [path/to/miniaudio.h]
"""
import math
import os
import re
import struct
import sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_H = r"C:\Users\Weaver\AppData\Local\Temp\claude\s\970699706117\scratchpad\ma_src\miniaudio.h"
HEADER = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("MINIAUDIO_H", DEFAULT_H)

f32 = np.float32

# Format codes, as the order of core.Format.
U8, S16, S24, S32, F32 = 0, 1, 2, 3, 4

# ---------------------------------------------------------------------------
# Tables read from miniaudio.h

NAMES = ["NONE", "MONO", "FRONT_LEFT", "FRONT_RIGHT", "FRONT_CENTER", "LFE", "BACK_LEFT",
         "BACK_RIGHT", "FRONT_LEFT_CENTER", "FRONT_RIGHT_CENTER", "BACK_CENTER", "SIDE_LEFT",
         "SIDE_RIGHT", "TOP_CENTER", "TOP_FRONT_LEFT", "TOP_FRONT_CENTER", "TOP_FRONT_RIGHT",
         "TOP_BACK_LEFT", "TOP_BACK_CENTER", "TOP_BACK_RIGHT"] + ["AUX_%d" % i for i in range(32)]
POS = {n: i for i, n in enumerate(NAMES)}
FL, FR, FC, LFE = POS["FRONT_LEFT"], POS["FRONT_RIGHT"], POS["FRONT_CENTER"], POS["LFE"]
BL, BR, SL, SR, BC = POS["BACK_LEFT"], POS["BACK_RIGHT"], POS["SIDE_LEFT"], POS["SIDE_RIGHT"], POS["BACK_CENTER"]
MONO, NONE = POS["MONO"], POS["NONE"]
KINDS = ["microsoft", "alsa", "rfc3551", "flac", "vorbis", "sound4", "sndio"]


def load_header():
    with open(HEADER, encoding="utf-8", errors="replace") as fh:
        return fh.read().split("\n")


def parse_standard_maps(lines):
    """{kind: {channel_count: {index: position}}} from ma_channel_map_init_standard_channel_*."""
    res = {}
    for k in KINDS:
        start = next(i for i, l in enumerate(lines)
                     if ("static ma_channel ma_channel_map_init_standard_channel_%s(" % k) in l
                     and not l.rstrip().endswith(";") and "{" not in l)
        rows, outer, depth, skip = {}, None, None, False
        i = start + 1
        while True:
            l = lines[i].strip()
            i += 1
            if l.startswith("static ma_channel "):
                break
            if l.startswith("#else"):
                skip = True
                continue
            if l.startswith("#endif"):
                skip = False
                continue
            if l.startswith("#") or skip:
                continue
            if depth is not None:
                m = re.match(r"case (\d+):\s*return MA_CHANNEL_(\w+);", l)
                if m:
                    rows.setdefault(outer, {})[int(m.group(1))] = POS[m.group(2)]
                depth += l.count("{") - l.count("}")
                if depth <= 0:
                    depth = None
                continue
            m = re.match(r"case (\d+):\s*(/\*.*\*/)?\s*$", l)
            if m:
                outer = int(m.group(1))
                continue
            if l.startswith("switch (channelIndex)"):
                depth = max(1, l.count("{") - l.count("}"))
                continue
            if l.startswith("return MA_CHANNEL_MONO;") and outer == 1:
                rows.setdefault(1, {})[0] = MONO
        res[k] = rows
    return res


def parse_plane_ratios(lines):
    start = next(i for i, l in enumerate(lines) if "static float g_maChannelPlaneRatios" in l)
    rows = []
    for l in lines[start + 1:start + 60]:
        m = re.match(r"\s*\{\s*([\d.f, ]+)\},", l)
        if m:
            rows.append([f32(v.strip().rstrip("f")) for v in m.group(1).split(",")])
    assert len(rows) == 52
    return rows


_lines = load_header()
STD = parse_standard_maps(_lines)
PLANES = parse_plane_ratios(_lines)


def standard_channel(kind, count, index):
    """The position of channel `index` of a standard map. Rows are defined for up to
    8 channels (6 for rfc3551 and sndio); channels beyond the row continue as AUX."""
    if count == 0 or index >= count:
        return NONE
    rows = STD[kind]
    if kind in ("rfc3551", "sndio"):
        top, base = 6, 6
    else:
        top, base = 8, 8
    row = rows[min(count, top)]
    if index in row and index < min(count, top):
        return row[index]
    if count > base and index < 32:
        return POS["AUX_0"] + (index - base)
    return NONE


def default_map(count):
    return [standard_channel("microsoft", count, i) for i in range(count)]


# ---------------------------------------------------------------------------
# Low-pass filter and linear resampler (miniaudio's lpf and linear_resampler)

class Lpf:
    """Cascaded Butterworth: one first-order stage if the order is odd, then biquads."""

    def __init__(self, fmt, ch, order, sample_rate, cutoff):
        self.fmt, self.ch, self.order = fmt, ch, order
        self.n1, self.n2 = order % 2, order // 2
        z = f32(0) if fmt == F32 else 0
        self.h1 = [z] * ch
        self.h2 = [[[z] * ch, [z] * ch] for _ in range(self.n2)]
        self.set(sample_rate, cutoff)

    def conv(self, x):
        return f32(x) if self.fmt == F32 else int(x * (1 << 14))

    def set(self, sr, fc):
        if self.n1:
            self.a1 = self.conv(math.exp(-2 * math.pi * fc / sr))
        self.bq = []
        for j in range(self.n2):
            if self.n1:
                ang = (1 + j * 1) * (math.pi / (self.order * 1))
            else:
                ang = (1 + j * 2) * (math.pi / (self.order * 2))
            q = 1 / (2 * math.cos(ang))
            w = 2 * math.pi * fc / sr
            al = math.sin(w) / (2 * q)
            c = math.cos(w)
            a0 = 1 + al
            b = [(1 - c) / 2, 1 - c, (1 - c) / 2, -2 * c, 1 - al]
            self.bq.append([self.conv(v / a0) for v in b])

    def clear(self):
        z = f32(0) if self.fmt == F32 else 0
        self.h1 = [z] * self.ch
        self.h2 = [[[z] * self.ch, [z] * self.ch] for _ in range(self.n2)]

    def frame(self, x):
        x = list(x)
        if self.fmt == F32:
            if self.n1:
                for c in range(self.ch):
                    y = f32(x[c] + f32(self.a1 * f32(self.h1[c] - x[c])))
                    x[c] = y
                    self.h1[c] = y
            for j, (b0, b1, b2, a1, a2) in enumerate(self.bq):
                for c in range(self.ch):
                    r1, r2 = self.h2[j][0][c], self.h2[j][1][c]
                    xv = x[c]
                    y = f32(f32(b0 * xv) + r1)
                    self.h2[j][0][c] = f32(f32(f32(b1 * xv) - f32(a1 * y)) + r2)
                    self.h2[j][1][c] = f32(f32(b2 * xv) - f32(a2 * y))
                    x[c] = y
        else:
            if self.n1:
                a = self.a1
                b = (1 << 14) - a
                for c in range(self.ch):
                    y = (b * x[c] + a * self.h1[c]) >> 14
                    x[c] = y
                    self.h1[c] = y
            for j, (b0, b1, b2, a1, a2) in enumerate(self.bq):
                for c in range(self.ch):
                    r1, r2 = self.h2[j][0][c], self.h2[j][1][c]
                    xv = x[c]
                    y = (b0 * xv + r1) >> 14
                    self.h2[j][0][c] = b1 * xv - a1 * y + r2
                    self.h2[j][1][c] = b2 * xv - a2 * y
                    x[c] = max(-32768, min(32767, y))
        return x

    def latency(self):
        return self.n2 * 2 + self.n1


class LinearResampler:
    def __init__(self, fmt, ch, rate_in, rate_out, order):
        self.fmt, self.ch, self.order = fmt, ch, order
        self.rin, self.rout = rate_in, rate_out
        self.int_ = 0
        self.frac = 0
        self.lpf = None
        self._set(rate_in, rate_out)
        self.int_ = 1
        self.frac = 0
        z = f32(0) if fmt == F32 else 0
        self.x0 = [z] * ch
        self.x1 = [z] * ch

    def _set(self, rin, rout):
        old_out = self.rout
        g = math.gcd(rin, rout)
        self.rin, self.rout = rin // g, rout // g
        sr = max(self.rin, self.rout)
        fc = min(self.rin, self.rout) * 0.5
        if self.lpf is None:
            self.lpf = Lpf(self.fmt, self.ch, self.order, sr, fc)
        else:
            self.lpf.set(sr, fc)
        self.adv_int = self.rin // self.rout
        self.adv_frac = self.rin % self.rout
        whole, fract = divmod(self.frac, old_out)
        self.frac = whole * self.rout + (fract * self.rout) // old_out
        self.int_ += self.frac // self.rout
        self.frac %= self.rout

    def set_rate(self, rin, rout):
        self._set(rin, rout)

    def set_rate_ratio(self, ratio, d=1000000):
        n = int(f32(ratio) * f32(d))
        self._set(n, d)

    def reset(self):
        self.int_, self.frac = 1, 0
        z = f32(0) if self.fmt == F32 else 0
        self.x0 = [z] * self.ch
        self.x1 = [z] * self.ch
        self.lpf.clear()

    def input_latency(self):
        return 1 + self.lpf.latency()

    def required_input(self, n_out):
        if n_out == 0:
            return 0
        n = self.int_
        m = n_out - 1
        return n + m * self.adv_int + (self.frac + m * self.adv_frac) // self.rout

    def expected_output(self, n_in):
        out = (n_in * self.rout) // self.rin
        prelim = self.int_ + out * self.adv_int + (self.frac + out * self.adv_frac) // self.rout
        if prelim <= n_in:
            out += 1
        return out

    def process(self, frames, n_in, n_out, want_output=True):
        """frames: list of per-frame lists, or None for silence. Returns (consumed, out frames)."""
        z = f32(0) if self.fmt == F32 else 0
        down = self.rin > self.rout
        filt = self.rin != self.rout
        used, out = 0, []
        while len(out) < n_out:
            while self.int_ > 0 and n_in > used:
                self.x0 = self.x1
                self.x1 = list(frames[used]) if frames is not None else [z] * self.ch
                if down and filt:
                    self.x1 = self.lpf.frame(self.x1)
                used += 1
                self.int_ -= 1
            if self.int_ > 0:
                break
            if want_output:
                if self.fmt == F32:
                    a = f32(f32(self.frac) / f32(self.rout))
                    y = [f32(x + f32(f32(b - x) * a)) for x, b in zip(self.x0, self.x1)]
                else:
                    a = (self.frac << 12) // self.rout
                    y = [(x * (4096 - a) + b * a) >> 12 for x, b in zip(self.x0, self.x1)]
                if not down and filt:
                    y = self.lpf.frame(y)
                out.append(y)
            else:
                out.append(None)
            self.int_ += self.adv_int
            self.frac += self.adv_frac
            if self.frac >= self.rout:
                self.frac -= self.rout
                self.int_ += 1
        return used, out


def make_signal(fmt, ch, n, seed):
    rng = np.random.RandomState(seed)
    t = np.arange(n)
    cols = []
    for c in range(ch):
        s = 0.55 * np.sin(2 * np.pi * (0.021 + 0.013 * c) * t) + 0.25 * np.sin(2 * np.pi * (0.173 + 0.01 * c) * t)
        s += 0.05 * rng.uniform(-1, 1, n)
        cols.append(s)
    a = np.stack(cols, axis=1)
    if fmt == F32:
        return a.astype(np.float32)
    return np.clip(np.round(a * 30000), -32768, 32767).astype(np.int16)


def to_frames(a):
    """Rows as lists of float32 scalars, or of plain Python ints (no int16 overflow)."""
    if a.dtype == np.float32:
        return [list(row) for row in a]
    return [[int(v) for v in row] for row in a]


def i32(v):
    return struct.pack("<i", v)


def header(words):
    words = list(words) + [0] * (16 - len(words))
    assert len(words) == 16
    return b"".join(i32(w) for w in words)


def f32_bits(x):
    return struct.unpack("<i", struct.pack("<f", x))[0]


# --- resample_linear.bin ---------------------------------------------------
# header: fmt, ch, rate_in, rate_out, lpf_order, chunk_in, chunk_out, n_in, n_calls,
#         n_out_total, change_at (-1 none), new_in, new_out, ratio bits (0 = use rates),
#         reset_at (-1 none), 0
# payload: input samples, n_calls * (consumed, produced) int32, output samples


def run_plan(fmt, ch, rin, rout, order, chunk_in, chunk_out, n_in, change_at=-1, new_in=0,
             new_out=0, ratio=0.0, reset_at=-1, seed=1):
    sig = make_signal(fmt, ch, n_in, seed)
    frames = to_frames(sig)
    r = LinearResampler(fmt, ch, rin, rout, order)
    pos, calls, out_all = 0, [], []
    k = 0
    while k < 100000:
        if k == change_at:
            if ratio != 0.0:
                r.set_rate_ratio(ratio)
            else:
                r.set_rate(new_in, new_out)
        if k == reset_at:
            r.reset()
        n = min(chunk_in, n_in - pos)
        used, out = r.process(frames[pos:pos + n] if n > 0 else [], n, chunk_out)
        pos += used
        calls.append((used, len(out)))
        out_all.extend(out)
        k += 1
        if used == 0 and len(out) == 0:
            break
    dt = np.float32 if fmt == F32 else np.int16
    out_arr = np.array(out_all, dtype=dt).reshape(-1, ch) if out_all else np.zeros((0, ch), dt)
    hdr = header([fmt, ch, rin, rout, order, chunk_in, chunk_out, n_in, len(calls), len(out_all),
                  change_at, new_in, new_out, f32_bits(ratio) if ratio != 0.0 else 0, reset_at])
    body = sig.tobytes() + b"".join(i32(a) + i32(b) for a, b in calls) + out_arr.tobytes()
    return hdr + body


def gen_linear():
    cases = [
        # fmt, ch, rin, rout, order, chunk_in, chunk_out, n_in
        (F32, 1, 44100, 48000, 4, 64, 64, 200),
        (F32, 2, 48000, 44100, 4, 100, 80, 250),
        (F32, 2, 44100, 48000, 1, 1000, 1000, 150),
        (F32, 2, 22050, 44100, 0, 50, 37, 120),
        (F32, 6, 48000, 24000, 4, 128, 64, 150),
        (F32, 1, 8000, 48000, 3, 40, 500, 60),
        (F32, 2, 48000, 48000, 4, 64, 64, 80),
        (F32, 2, 48000, 8000, 2, 77, 13, 200),
        (S16, 1, 44100, 48000, 4, 64, 64, 200),
        (S16, 2, 48000, 44100, 1, 100, 80, 250),
        (S16, 2, 22050, 44100, 0, 50, 37, 120),
        (S16, 6, 48000, 24000, 4, 128, 64, 150),
    ]
    out = b""
    for c in cases:
        out += run_plan(*c)
    # Rate changes mid-stream, by rate pair and by ratio, and a reset.
    out += run_plan(F32, 2, 44100, 48000, 4, 64, 64, 300, change_at=3, new_in=48000, new_out=44100)
    out += run_plan(F32, 1, 44100, 44100, 1, 50, 50, 200, change_at=2, ratio=0.75)
    out += run_plan(F32, 2, 48000, 32000, 4, 64, 64, 250, change_at=4, ratio=1.5)
    out += run_plan(S16, 2, 44100, 48000, 4, 64, 64, 300, change_at=3, new_in=48000, new_out=22050)
    out += run_plan(F32, 2, 44100, 48000, 4, 64, 64, 250, reset_at=3)
    out += run_plan(S16, 2, 48000, 44100, 4, 64, 64, 250, reset_at=3)
    with open(os.path.join(HERE, "resample_linear.bin"), "wb") as fh:
        fh.write(out)


# --- resample_counts.bin ----------------------------------------------------
# header: rate_in, rate_out, order, n_probe, 0...; payload: for each probe p in 1..n_probe
# (expected_output(p), required_input(p)) from a fresh resampler, as int32 pairs; then the
# same after one frame of warm-up: (expected_output(p), required_input(p)) again.

def gen_counts():
    out = b""
    probes = 40
    for rin, rout in [(44100, 48000), (48000, 44100), (8000, 48000), (48000, 8000), (22050, 44100),
                      (44100, 22050), (48000, 48000), (11025, 44100), (96000, 44100), (44100, 96000)]:
        out += header([rin, rout, 0, probes])
        for warm in (0, 1):
            for p in range(1, probes + 1):
                r = LinearResampler(F32, 1, rin, rout, 0)
                if warm:
                    r.process([[f32(0)]] * 3, 3, 2)
                # From a fresh state the closed forms must agree with a simulation: feed p
                # frames with room for plenty of output and count what comes out; ask for
                # p outputs with plenty of input and count what is consumed. After the
                # warm-up the state can have a whole frame of time pending (int_ == 0),
                # where miniaudio's closed forms are only estimates, so there the fixture
                # holds the formulas' own values.
                exp_out, req_in = r.expected_output(p), r.required_input(p)
                if not warm:
                    r1 = LinearResampler(F32, 1, rin, rout, 0)
                    r2 = LinearResampler(F32, 1, rin, rout, 0)
                    _, o = r1.process([[f32(0)]] * p, p, 100000)
                    used, _ = r2.process([[f32(0)]] * 10000, 10000, p)
                    assert exp_out == len(o), (rin, rout, p, exp_out, len(o))
                    assert req_in == used, (rin, rout, p, req_in, used)
                out += i32(exp_out) + i32(req_in)
    with open(os.path.join(HERE, "resample_counts.bin"), "wb") as fh:
        fh.write(out)


# ---------------------------------------------------------------------------
# Channel converter reference

def is_spatial(p):
    if p in (NONE, MONO, LFE) or p >= POS["AUX_0"]:
        return False
    return any(v != 0 for v in PLANES[p])


def rect_weight(a, b):
    acc = f32(0)
    for k in range(6):
        acc = f32(acc + f32(PLANES[a][k] * PLANES[b][k]))
    return acc


def chan_path(mi, mo, mode):
    ci, co = len(mi), len(mo)
    if ci == co and mi == mo:
        return "passthrough"
    if co == 1 and mo[0] == MONO:
        return "mono_out"
    if ci == 1 and mi[0] == MONO:
        return "mono_in"
    if mode == "custom":
        return "weights"
    if ci == co and all(p in mo for p in mi):
        return "shuffle"
    return "weights"


def shuffle_table(mi, mo):
    t = []
    for po in mo:
        sel = 255
        for i, pi in enumerate(mi):
            if po == pi:
                sel = i
                break
            if po in (FL, SL) and pi in (FL, SL):
                sel = i
            if po in (FR, SR) and pi in (FR, SR):
                sel = i
        t.append(sel)
    return t


def fixed(w):
    return int(f32(w) * f32(4096))


def build_weights(mi, mo, mode, lfe_calc, custom, fmt):
    ci, co = len(mi), len(mo)
    conv = (lambda w: f32(w)) if fmt == F32 else fixed
    w = [[0 if fmt != F32 else f32(0) for _ in range(co)] for _ in range(ci)]
    for i in range(ci):
        for o in range(co):
            if mi[i] == mo[o]:
                w[i][o] = conv(1.0)
    if mode == "custom":
        for i in range(ci):
            for o in range(co):
                w[i][o] = conv(custom[i][o])
    elif mode == "rectangular":
        def put(i, o, val):
            if w[i][o] == 0:
                w[i][o] = conv(val)
        for i in range(ci):
            if is_spatial(mi[i]) and mi[i] not in mo:
                for o in range(co):
                    if is_spatial(mo[o]):
                        put(i, o, rect_weight(mi[i], mo[o]))
        for o in range(co):
            if is_spatial(mo[o]) and mo[o] not in mi:
                for i in range(ci):
                    if is_spatial(mi[i]):
                        put(i, o, rect_weight(mi[i], mo[o]))
        if lfe_calc and LFE not in mi:
            n = sum(1 for p in mi if is_spatial(p))
            if n > 0 and LFE in mo:
                o = mo.index(LFE)
                for i in range(ci):
                    if is_spatial(mi[i]):
                        put(i, o, f32(f32(1) / f32(n)))
    return w


def clamp(x, lo, hi):
    return max(lo, min(hi, x))


def chan_apply(fmt, mi, mo, mode, lfe_calc, custom, data):
    """data: array [frames, ci]. Returns array [frames, co] of the same dtype."""
    ci, co = len(mi), len(mo)
    path = chan_path(mi, mo, mode)
    n = data.shape[0]
    dt = data.dtype
    if path == "passthrough":
        return data.copy()
    out = np.zeros((n, co), dtype=dt)
    if path == "mono_in":
        for f in range(n):
            out[f, :] = data[f, 0]
        return out
    if path == "mono_out":
        for f in range(n):
            if fmt == F32:
                t = f32(0)
                for c in range(ci):
                    t = f32(t + data[f, c])
                out[f, 0] = f32(t / f32(ci))
            else:
                t = sum(int(data[f, c]) for c in range(ci))
                out[f, 0] = int(t / ci)  # truncates toward zero
        return out
    if path == "shuffle":
        t = shuffle_table(mi, mo)
        for f in range(n):
            for o in range(co):
                out[f, o] = data[f, t[o]] if t[o] < ci else 0
        return out
    w = build_weights(mi, mo, mode, lfe_calc, custom, fmt)
    for f in range(n):
        if fmt == F32:
            acc = [f32(0)] * co
            for i in range(ci):
                for o in range(co):
                    acc[o] = f32(acc[o] + f32(data[f, i] * w[i][o]))
            out[f, :] = acc
        else:
            acc = [0] * co
            for i in range(ci):
                for o in range(co):
                    acc[o] = clamp(acc[o] + ((int(data[f, i]) * w[i][o]) >> 12), -32768, 32767)
            out[f, :] = acc
    return out


PATH_ID = {"passthrough": 0, "mono_out": 1, "mono_in": 2, "shuffle": 3, "weights": 4}
MODE_ID = {"rectangular": 0, "simple": 1, "custom": 2}


def gen_chan():
    FRAMES = 24
    ms = default_map
    cases = [
        # name, fmt, map_in, map_out, mode, lfe_calc, custom
        ("mono->stereo", F32, [MONO], ms(2), "rectangular", False, None),
        ("stereo->mono", F32, ms(2), [MONO], "rectangular", False, None),
        ("stereo->5.1", F32, ms(2), ms(6), "rectangular", False, None),
        ("5.1->stereo", F32, ms(6), ms(2), "rectangular", False, None),
        ("stereo->5.1 lfe", F32, ms(2), ms(6), "rectangular", True, None),
        ("stereo->quad", F32, ms(2), [FL, FR, BL, BR], "rectangular", False, None),
        ("7.1->5.1", F32, ms(8), ms(6), "rectangular", False, None),
        ("5.1->7.1", F32, ms(6), ms(8), "rectangular", False, None),
        ("stereo->5.1 simple", F32, ms(2), ms(6), "simple", False, None),
        ("5.1->stereo simple", F32, ms(6), ms(2), "simple", False, None),
        ("fc,fl,fr -> fl,fr,fc shuffle", F32, [FC, FL, FR], [FL, FR, FC], "rectangular", False, None),
        ("front<->side shuffle", F32, [FL, FR], [SL, SR], "rectangular", False, None),
        ("passthrough", F32, ms(6), ms(6), "rectangular", False, None),
        ("custom 3->2", F32, [FL, FR, FC], [FL, BR], "custom", False,
         [[0.5, 0.25], [0.125, 0.75], [0.0625, -0.5]]),
        ("none channels", F32, [FL, NONE, FR], [FL, FR, NONE], "rectangular", False, None),
        ("mono->5.1", F32, [MONO], ms(6), "rectangular", False, None),
        ("5.1->mono", F32, ms(6), [MONO], "rectangular", False, None),
        ("surround 4->stereo", F32, ms(4), ms(2), "rectangular", False, None),
        ("s16 stereo->5.1", S16, ms(2), ms(6), "rectangular", False, None),
        ("s16 5.1->stereo", S16, ms(6), ms(2), "rectangular", False, None),
        ("s16 stereo->mono", S16, ms(2), [MONO], "rectangular", False, None),
        ("s16 mono->stereo", S16, [MONO], ms(2), "rectangular", False, None),
        ("s16 custom 3->2", S16, [FL, FR, FC], [FL, BR], "custom", False,
         [[0.5, 0.25], [0.125, 0.75], [0.0625, -0.5]]),
        ("s16 shuffle", S16, [FC, FL, FR], [FL, FR, FC], "rectangular", False, None),
    ]
    out = b""
    for ci_, (name, fmt, mi, mo, mode, lfe, custom) in enumerate(cases):
        ci, co = len(mi), len(mo)
        sig = make_signal(fmt, ci, FRAMES, 100 + ci_)
        exp = chan_apply(fmt, mi, mo, mode, lfe, custom, sig)
        path = chan_path(mi, mo, mode)
        maps_in = (mi + [0] * 8)[:8]
        maps_out = (mo + [0] * 8)[:8]
        # header: fmt, ci, co, mode, lfe, frames, has_weights, path, map_in[8], map_out[8] is too
        # long for 16 words, so the maps go in the payload as 16 int32.
        hdr = header([fmt, ci, co, MODE_ID[mode], 1 if lfe else 0, FRAMES, 1 if custom else 0, PATH_ID[path]])
        body = b"".join(i32(v) for v in maps_in + maps_out)
        if custom:
            body += np.array(custom, dtype=np.float32).tobytes()
        body += sig.tobytes() + exp.tobytes()
        out += hdr + body
    with open(os.path.join(HERE, "resample_chan.bin"), "wb") as fh:
        fh.write(out)


# --- resample_maps.bin ------------------------------------------------------
# A flat table: for kind in 7 kinds, count in 1..40: 40 bytes (positions, zero padded).

def gen_maps():
    out = bytearray()
    for k in KINDS:
        for count in range(1, 41):
            row = [standard_channel(k, count, i) for i in range(count)] + [0] * (40 - count)
            out += bytes(row)
    with open(os.path.join(HERE, "resample_maps.bin"), "wb") as fh:
        fh.write(bytes(out))


# ---------------------------------------------------------------------------
# End-to-end data converter reference

def conv_u8_to_s16(x):
    return (int(x) - 128) << 8


def conv_s16_to_f32(x):
    return f32(f32(int(x)) * f32(0.000030517578125))


def conv_f32_to_s16(x):
    v = f32(x)
    v = f32(max(-1.0, min(1.0, v)))
    return int(f32(v * f32(32767.0)))


def conv_s16_to_u8(x):
    return (int(x) >> 8) + 128


def conv_u8_to_f32(x):
    return f32(f32(f32(int(x)) * f32(0.00784313725490196078)) - f32(1.0))


def conv_s32_to_s24_bytes(x):
    u = int(x) & 0xFFFFFFFF
    return bytes([(u >> 8) & 0xFF, (u >> 16) & 0xFF, (u >> 24) & 0xFF])


def to_fmt(a, src, dst):
    """Convert an array between the formats used here (scalar loops, on purpose)."""
    flat = a.reshape(-1)
    if src == dst:
        return a.copy()
    table = {
        (U8, S16): (conv_u8_to_s16, np.int16),
        (S16, F32): (conv_s16_to_f32, np.float32),
        (F32, S16): (conv_f32_to_s16, np.int16),
        (S16, U8): (conv_s16_to_u8, np.uint8),
        (U8, F32): (conv_u8_to_f32, np.float32),
    }
    fn, dt = table[(src, dst)]
    return np.array([fn(v) for v in flat], dtype=dt).reshape(a.shape)


def make_signal_fmt(fmt, ch, n, seed):
    if fmt == F32 or fmt == S16:
        return make_signal(fmt, ch, n, seed)
    if fmt == U8:
        s = make_signal(S16, ch, n, seed)
        return np.clip((s.astype(np.int32) >> 8) + 128, 0, 255).astype(np.uint8)
    if fmt == S32:
        s = make_signal(S16, ch, n, seed).astype(np.int64)
        return (s * 65536 + 1234).astype(np.int32)
    raise ValueError(fmt)


# header: fmt_in, fmt_out, ch_in, ch_out, rate_in, rate_out, n_in, n_out, chunk_in, chunk_out,
#         lpf_order, expected_exec_path (0 pass,1 format,2 channels,3 resample only,
#         4 resample first,5 channels first), has_resampler flag
# payload: input bytes, expected output bytes

def convert_reference(fmt_in, fmt_out, ch_in, ch_out, rin, rout, data, lpf_order):
    """Run the pipeline in miniaudio's stage order. Returns (output array, exec path id)."""
    mi, mo = default_map(ch_in), default_map(ch_out)
    if fmt_out in (S16, F32):
        mid = fmt_out
    elif fmt_in in (S16, F32):
        mid = fmt_in
    else:
        mid = F32
    resampling = rin != rout
    path = chan_path(mi, mo, "rectangular")
    has_cc = path != "passthrough"
    if not has_cc and not resampling:
        if fmt_in == fmt_out:
            return data.copy(), 0
        if (fmt_in, fmt_out) == (S32, S24):
            out = b"".join(conv_s32_to_s24_bytes(v) for v in data.reshape(-1))
            return np.frombuffer(out, dtype=np.uint8).reshape(data.shape[0], ch_out * 3), 1
        return to_fmt(data, fmt_in, fmt_out), 1

    x = to_fmt(data, fmt_in, mid)
    rch = min(ch_in, ch_out)
    if ch_in < ch_out:
        exec_path = 4 if resampling else 2
        if resampling:
            r = LinearResampler(mid, rch, rin, rout, lpf_order)
            _, o = r.process(to_frames(x), x.shape[0], 10 ** 7)
            x = np.array(o, dtype=x.dtype).reshape(-1, rch)
        x = chan_apply(mid, mi, mo, "rectangular", False, None, x)
    else:
        if has_cc:
            exec_path = 5 if resampling else 2
            x = chan_apply(mid, mi, mo, "rectangular", False, None, x)
        else:
            exec_path = 3 if resampling else 1
        if resampling:
            r = LinearResampler(mid, rch, rin, rout, lpf_order)
            _, o = r.process(to_frames(x), x.shape[0], 10 ** 7)
            x = np.array(o, dtype=x.dtype).reshape(-1, ch_out)
    return to_fmt(x, mid, fmt_out), exec_path


def gen_conv():
    cases = [
        # fmt_in, fmt_out, ch_in, ch_out, rin, rout, n_in, chunk_in, chunk_out, lpf_order
        (S16, F32, 2, 1, 44100, 48000, 250, 128, 100, 1),
        (F32, S16, 1, 2, 48000, 44100, 250, 100, 128, 1),
        (U8, S16, 1, 2, 22050, 22050, 100, 32, 32, 1),
        (S16, F32, 6, 2, 48000, 24000, 200, 100, 64, 1),
        (S32, S24, 2, 2, 44100, 44100, 64, 20, 20, 1),
        (F32, F32, 2, 2, 44100, 44100, 64, 20, 20, 1),
        (S16, U8, 1, 2, 44100, 48000, 150, 50, 70, 1),
        (S16, S16, 2, 2, 44100, 48000, 150, 64, 64, 4),
        (F32, F32, 2, 2, 48000, 44100, 150, 64, 64, 4),
        (S16, F32, 2, 2, 44100, 44100, 50, 16, 16, 1),
        (F32, F32, 2, 1, 44100, 44100, 50, 16, 16, 1),
    ]
    out = b""
    for i, (fi, fo, ci, co, rin, rout, n_in, chunk_in, chunk_out, order) in enumerate(cases):
        sig = make_signal_fmt(fi, ci, n_in, 200 + i)
        exp, exec_path = convert_reference(fi, fo, ci, co, rin, rout, sig, order)
        hdr = header([fi, fo, ci, co, rin, rout, n_in, exp.shape[0], chunk_in, chunk_out, order,
                      exec_path, 1 if rin != rout else 0])
        out += hdr + sig.tobytes() + exp.tobytes()
    with open(os.path.join(HERE, "resample_conv.bin"), "wb") as fh:
        fh.write(out)


if __name__ == "__main__":
    gen_linear()
    gen_counts()
    gen_chan()
    gen_maps()
    gen_conv()
    for n in sorted(os.listdir(HERE)):
        if n.endswith(".bin"):
            print(n, os.path.getsize(os.path.join(HERE, n)))
