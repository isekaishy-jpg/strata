#!/usr/bin/env python3
"""Generates the reference data for tests/audio_dsp.str.

Every value here is computed from the miniaudio 0.11.26 formulas written out again in
numpy/scipy (not by running the Strata port):

  * filters: coefficients from the miniaudio formulas, run through scipy.signal.lfilter
    in float32 (and an integer emulation of the s16 fixed point path);
  * frequency response: scipy.signal.freqz of the same sections;
  * delay: the feedback recurrence as a sparse lfilter;
  * gainer, panner, fader: the closed-form ramp / pan formulas;
  * spatializer: the attenuation, cone, look-at and doppler formulas in float64;
  * waveform and noise: the generator formulas and the C uint32 LCG, reimplemented.

Run from the repository root:  python tests/fixtures/audio/gen_dsp.py [--miniaudio DIR]
Outputs (all little-endian, raw, no header) go next to this script.

Bit-exact C reference (gainer, panner, fader): the script dsp_c_script.f32 is always rewritten
(it is deterministic). With --miniaudio DIR (a folder holding miniaudio.h 0.11.26) refdsp.c is
built with MSVC and scalar miniaudio (/DMA_NO_SSE2) and run to produce dsp_c_out.f32, which
tests/audio_dsp.str compares bit for bit:
    cl /nologo /O1 /fp:precise /DMA_NO_SSE2 /I<dir> /Fe:refdsp.exe refdsp.c
Without --miniaudio the checked-in dsp_c_out.f32 is left alone.
"""
import argparse
import math
import os
import subprocess
import numpy as np
from scipy import signal

OUT = os.path.dirname(os.path.abspath(__file__))
F32 = np.float32
FS = 48000
PI = math.pi


def save(name, arr, dtype=F32):
    a = np.asarray(arr, dtype=dtype).ravel()
    a.astype("<" + np.dtype(dtype).str[1:]).tofile(os.path.join(OUT, name))
    return a.size


rng = np.random.RandomState(20240607)

# ---------------------------------------------------------------- inputs
FRAMES = 256
x_in = rng.uniform(-0.8, 0.8, size=(FRAMES, 2)).astype(F32)  # interleaved stereo
save("dsp_in.f32", x_in)
x_in16 = rng.randint(-20000, 20000, size=(FRAMES, 2)).astype(np.int16)
save("dsp_in16.i16", x_in16, np.int16)


# ---------------------------------------------------------------- filter sections
def lpf2(fc, q, fs=FS):
    w = 2 * PI * fc / fs
    s, c = math.sin(w), math.cos(w)
    a = s / (2 * q)
    return [(1 - c) / 2, 1 - c, (1 - c) / 2], [1 + a, -2 * c, 1 - a]


def hpf2(fc, q, fs=FS):
    w = 2 * PI * fc / fs
    s, c = math.sin(w), math.cos(w)
    a = s / (2 * q)
    return [(1 + c) / 2, -(1 + c), (1 + c) / 2], [1 + a, -2 * c, 1 - a]


def bpf2(fc, q, fs=FS):
    w = 2 * PI * fc / fs
    s, c = math.sin(w), math.cos(w)
    a = s / (2 * q)
    return [q * a, 0.0, -q * a], [1 + a, -2 * c, 1 - a]


def notch2(q, f, fs=FS):
    w = 2 * PI * f / fs
    s, c = math.sin(w), math.cos(w)
    a = s / (2 * q)
    return [1.0, -2 * c, 1.0], [1 + a, -2 * c, 1 - a]


def peak2(gain_db, q, f, fs=FS):
    w = 2 * PI * f / fs
    s, c = math.sin(w), math.cos(w)
    a = s / (2 * q)
    A = 10 ** (gain_db / 40)
    return [1 + a * A, -2 * c, 1 - a * A], [1 + a / A, -2 * c, 1 - a / A]


def loshelf2(gain_db, slope, f, fs=FS):
    w = 2 * PI * f / fs
    s, c = math.sin(w), math.cos(w)
    A = 10 ** (gain_db / 40)
    a = s / 2 * math.sqrt((A + 1 / A) * (1 / slope - 1) + 2)
    sq = 2 * math.sqrt(A) * a
    return ([A * ((A + 1) - (A - 1) * c + sq), 2 * A * ((A - 1) - (A + 1) * c), A * ((A + 1) - (A - 1) * c - sq)],
            [(A + 1) + (A - 1) * c + sq, -2 * ((A - 1) + (A + 1) * c), (A + 1) + (A - 1) * c - sq])


def hishelf2(gain_db, slope, f, fs=FS):
    w = 2 * PI * f / fs
    s, c = math.sin(w), math.cos(w)
    A = 10 ** (gain_db / 40)
    a = s / 2 * math.sqrt((A + 1 / A) * (1 / slope - 1) + 2)
    sq = 2 * math.sqrt(A) * a
    return ([A * ((A + 1) + (A - 1) * c + sq), -2 * A * ((A - 1) + (A + 1) * c), A * ((A + 1) + (A - 1) * c - sq)],
            [(A + 1) - (A - 1) * c + sq, 2 * ((A - 1) - (A + 1) * c), (A + 1) - (A - 1) * c - sq])


def lpf1(fc, fs=FS):
    a = math.exp(-2 * PI * fc / fs)
    return [1 - a], [1.0, -a]


def hpf1(fc, fs=FS):
    # y = b*(x + y1) - y1  with b = exp(...)
    b = math.exp(-2 * PI * fc / fs)
    return [b], [1.0, 1 - b]


def butter_q(order, odd, i):
    a = (1 + i) * (PI / order) if odd else (1 + 2 * i) * (PI / (order * 2))
    return 1 / (2 * math.cos(a))


def chain(kind, fc, order, fs=FS):
    n1, n2 = (order % 2, order // 2) if kind != "bpf" else (0, order // 2)
    secs = []
    if n1:
        secs.append((lpf1 if kind == "lpf" else hpf1)(fc, fs))
    for i in range(n2):
        if kind == "bpf":
            secs.append(bpf2(fc, 0.707107, fs))
        else:
            q = butter_q(order, n1 == 1, i)
            secs.append((lpf2 if kind == "lpf" else hpf2)(fc, q, fs))
    return secs


# name -> list of (b, a) sections, float64. Order is the order the Strata test uses.
FILTERS = [
    ("biquad", [([0.2, 0.4, 0.2], [1.1, -0.3, 0.15])]),
    ("lpf1", [lpf1(1000)]),
    ("hpf1", [hpf1(1000)]),
    ("lpf2", [lpf2(2000, 0.707107)]),
    ("hpf2", [hpf2(2000, 1.2)]),
    ("bpf2", [bpf2(3000, 2.0)]),
    ("notch2", [notch2(3.0, 4000)]),
    ("peak2", [peak2(6.0, 1.5, 1500)]),
    ("loshelf2", [loshelf2(-5.0, 0.8, 800)]),
    ("hishelf2", [hishelf2(7.0, 1.0, 6000)]),
    ("lpf4", chain("lpf", 2000, 4)),
    ("lpf5", chain("lpf", 1500, 5)),
    ("hpf3", chain("hpf", 1200, 3)),
    ("hpf6", chain("hpf", 1000, 6)),
    ("bpf4", chain("bpf", 3000, 4)),
    ("lpf8", chain("lpf", 4000, 8)),
]


def norm32(b, a):
    b = np.asarray(b, np.float64)
    a = np.asarray(a, np.float64)
    return (b / a[0]).astype(F32), (a / a[0]).astype(F32)


def run_sections(secs, x, zis=None):
    """Filter one channel (float32) through the sections; returns (y, final states)."""
    y = x.astype(F32)
    zfs = []
    for k, (b, a) in enumerate(secs):
        b32, a32 = norm32(b, a)
        zi = zis[k] if zis is not None else np.zeros(max(len(a32), len(b32)) - 1, F32)
        y, zf = signal.lfilter(b32, a32, y, zi=zi)
        y = y.astype(F32)
        zfs.append(zf.astype(F32))
    return y, zfs


def filt_stereo(secs, x):
    out = np.zeros_like(x)
    for c in range(x.shape[1]):
        out[:, c], _ = run_sections(secs, x[:, c])
    return out


filters_out = [filt_stereo(secs, x_in) for _, secs in FILTERS]
save("dsp_filters.f32", np.stack(filters_out))

# Frequency response: gain at a few frequencies (|H|), from freqz of the float64 sections.
GAIN_FREQS = [250, 1000, 4000, 12000]
gains = []
for _, secs in FILTERS:
    for f in GAIN_FREQS:
        w = 2 * PI * f / FS
        h = 1.0 + 0j
        for b, a in secs:
            _, hh = signal.freqz(b, a, worN=[w])
            h *= hh[0]
        gains.append(abs(h))
save("dsp_gains.f32", gains)


# ---------------------------------------------------------------- s16 fixed point (integer emulation)
def fp(x):
    return int(x * 16384)  # truncation toward zero, as (ma_int32)(x * (1 << 14))


def biquad_s16(x, b, a, state):
    b0, b1, b2 = [fp(v / a[0]) for v in b]
    a1, a2 = [fp(v / a[0]) for v in a[1:]]
    y = np.zeros_like(x, dtype=np.int16)
    for c in range(x.shape[1]):
        r1, r2 = state.get((id(b), c), (0, 0))
        for n in range(x.shape[0]):
            xv = int(x[n, c])
            yv = (b0 * xv + r1) >> 14
            r1 = b1 * xv - a1 * yv + r2
            r2 = b2 * xv - a2 * yv
            y[n, c] = max(-32768, min(32767, yv))
        state[(id(b), c)] = (r1, r2)
    return y


def onepole_s16(x, a_f, high):
    stored = fp(a_f)
    y = np.zeros_like(x, dtype=np.int16)
    for c in range(x.shape[1]):
        r1 = 0
        for n in range(x.shape[0]):
            xv = int(x[n, c])
            if high:
                a = 16384 - stored
                b = 16384 - a
                yv = (b * xv - a * r1) >> 14
            else:
                a = stored
                b = 16384 - a
                yv = (b * xv + a * r1) >> 14
            y[n, c] = np.int16(((yv + 32768) & 0xFFFF) - 32768)
            r1 = yv
    return y


s16_out = []
b, a = lpf2(2000, 0.707107)
s16_out.append(biquad_s16(x_in16, b, a, {}))
b, a = peak2(6.0, 1.5, 1500)
s16_out.append(biquad_s16(x_in16, b, a, {}))
s16_out.append(onepole_s16(x_in16, math.exp(-2 * PI * 1000 / FS), False))
s16_out.append(onepole_s16(x_in16, math.exp(-2 * PI * 1000 / FS), True))
# lpf order 3: one pole then one biquad with Butterworth q
y = onepole_s16(x_in16, math.exp(-2 * PI * 1500 / FS), False)
b, a = lpf2(1500, butter_q(3, True, 0))
s16_out.append(biquad_s16(y, b, a, {}))
save("dsp_s16.i16", np.stack(s16_out), np.int16)

# ---------------------------------------------------------------- reinit while running
half = FRAMES // 2
reinit_out = np.zeros_like(x_in)
secsA = [lpf2(1000, 0.707107)]
secsB = [lpf2(6000, 0.707107)]
for c in range(2):
    y1, zf = run_sections(secsA, x_in[:half, c])
    y2, _ = run_sections(secsB, x_in[half:, c], zf)
    reinit_out[:, c] = np.concatenate([y1, y2])
save("dsp_reinit_lpf2.f32", reinit_out)

reinit4 = np.zeros_like(x_in)
secsA = chain("lpf", 1000, 4)
secsB = chain("lpf", 5000, 4)
for c in range(2):
    y1, zf = run_sections(secsA, x_in[:half, c])
    y2, _ = run_sections(secsB, x_in[half:, c], zf)
    reinit4[:, c] = np.concatenate([y1, y2])
save("dsp_reinit_lpf4.f32", reinit4)

# ---------------------------------------------------------------- delay
N_D = 64
xd = x_in[:N_D, :]


def delay_ref(x, n, decay, wet, dry, delay_start):
    # w[k] = dry*x[k] + decay*w[k-n];  immediate: y = wet*w[k];  delayed start: y = wet*w[k-n]
    a = np.zeros(n + 1)
    a[0] = 1.0
    a[n] = -decay
    out = np.zeros_like(x)
    for c in range(x.shape[1]):
        if delay_start:
            b = np.zeros(n + 1)
            b[n] = dry * wet
            # y[k] = wet * w[k-n]: shift of w by n
            w = signal.lfilter([dry], a, x[:, c].astype(np.float64))
            yv = np.concatenate([np.zeros(n), w[:-n]]) * wet
        else:
            w = signal.lfilter([dry], a, x[:, c].astype(np.float64))
            yv = w * wet
        out[:, c] = yv.astype(F32)
    return out


delay_cases = [
    delay_ref(xd, 7, 0.5, 0.8, 0.6, False),
    delay_ref(xd, 7, 0.5, 0.8, 0.6, True),
    delay_ref(xd, 5, 0.0, 1.0, 1.0, True),
]


def delay_reinit_ref(x, n):
    # decay 0.5 for the first 32 frames, then reinit to decay 0.25, wet 0.5, dry 1.0 (immediate)
    buf = np.zeros((n, x.shape[1]))
    cur = 0
    out = np.zeros_like(x)
    for f in range(x.shape[0]):
        decay, wet, dry = (0.5, 0.8, 0.6) if f < 32 else (0.25, 0.5, 1.0)
        for c in range(x.shape[1]):
            buf[cur, c] = buf[cur, c] * decay + float(x[f, c]) * dry
            out[f, c] = F32(buf[cur, c] * wet)
        cur = (cur + 1) % n
    return out


delay_cases.append(delay_reinit_ref(xd, 7))
save("dsp_delay.f32", np.stack(delay_cases))


# ---------------------------------------------------------------- gainer
def gainer_ref(T):
    """Event simulation with the ramp written as lerp(old, new, min(k, T) / T)."""
    out = []
    old = np.array([1.0, 1.0])
    new = np.array([1.0, 1.0])
    k = T
    master = 1.0

    def cur():
        return old + (new - old) * (min(k, T) / T)

    def frames(n):
        nonlocal k
        for _ in range(n):
            out.append(cur() * master)
            k = min(k + 1, T)

    frames(5)
    # set_gain(0.5)
    old = cur()
    new = np.array([0.5, 0.5])
    k = 0
    frames(4)
    # set_gains([0.0, 2.0]) in the middle of the ramp
    old = cur()
    new = np.array([0.0, 2.0])
    k = 0
    frames(20)
    master = 0.5
    frames(5)
    return np.array(out, dtype=F32)


save("dsp_gainer.f32", gainer_ref(10))

# ---------------------------------------------------------------- panner
PAN_CASES = [(0, -1.0), (0, -0.6), (0, 0.3), (0, 1.0), (1, -1.0), (1, -0.6), (1, 0.3), (1, 1.0)]
xp = x_in[:64, :]
pan_out = []
for mode, pan in PAN_CASES:
    p = F32(pan)
    y = xp.copy()
    if mode == 0:  # balance
        if p > 0:
            y[:, 0] = xp[:, 0] * (F32(1) - p)
        else:
            y[:, 1] = xp[:, 1] * (F32(1) + p)
    else:  # pan
        if p > 0:
            y[:, 0] = xp[:, 0] * (F32(1) - p)
            y[:, 1] = xp[:, 0] * (F32(0) + p) + xp[:, 1]
        else:
            y[:, 0] = xp[:, 0] + xp[:, 1] * (F32(0) - p)
            y[:, 1] = xp[:, 1] * (F32(1) + p)
    pan_out.append(y)
save("dsp_pan.f32", np.stack(pan_out))

# ---------------------------------------------------------------- fader
fader_x = np.linspace(-0.9, 0.9, 40, dtype=F32)  # mono input
fader_out = []


def fade_ref(x, vb, ve, length, offset):
    """One process() call over x. As in miniaudio the path (copy, constant volume with clip,
    clipped end volume, interpolated) is chosen once, at the cursor where the fade starts
    inside the call; frames before that pass through."""
    y = np.zeros(len(x), F32)
    start = max(offset, 0)
    for i in range(min(start, len(x))):
        y[i] = x[i]
    cursor0 = max(0, -offset)  # cursor when the fade starts
    for i in range(start, len(x)):
        cursor = cursor0 + (i - start)
        if vb == ve:
            y[i] = x[i] if vb == 1 else F32(max(-1, min(1, float(x[i]) * vb)))
        elif cursor0 >= length:
            y[i] = F32(max(-1, min(1, float(x[i]) * ve)))
        else:
            a = F32(min(cursor, length)) / F32(length)
            v = F32(vb) + (F32(ve) - F32(vb)) * a
            y[i] = x[i] * v
    return y


fader_out.append(fade_ref(fader_x, 1.0, 0.0, 16, 0))
fader_out.append(fade_ref(fader_x, 0.0, 1.0, 10, 6))
fader_out.append(fade_ref(fader_x, 2.0, 2.0, 1, 0))  # equal volumes: clipped
fader_out.append(fade_ref(fader_x, 0.25, 1.5, 12, 0))
save("dsp_fader.f32", np.stack(fader_out))

# ---------------------------------------------------------------- spatializer
DIRS = {
    "SL": np.array([-1.0, 0, 0]),
    "SR": np.array([1.0, 0, 0]),
}


def lookat(lpos, ldir, up, left_handed, spos, sdir):
    z = ldir / np.linalg.norm(ldir)
    x = np.cross(z, up)
    nx = np.linalg.norm(x)
    x = x / nx if nx > 0 else np.array([1.0, 0, 0])
    y = np.cross(x, z)
    if left_handed:
        x = -x
    rel = np.array([x @ (spos - lpos), y @ (spos - lpos), -(z @ (spos - lpos))])
    reldir = np.array([x @ sdir, y @ sdir, -(z @ sdir)])
    return rel, reldir


def atten(model, d, mn, mx, ro):
    if model == "none":
        return 1.0
    if mn >= mx:
        return 1.0
    dc = min(max(d, mn), mx)
    if model == "inverse":
        return mn / (mn + ro * (dc - mn))
    if model == "linear":
        return 1 - ro * (dc - mn) / (mx - mn)
    return (dc / mn) ** (-ro)


def cone_gain(da, db, inner, outer, og):
    if inner >= 6.283185:
        return 1.0
    ci, co = math.cos(inner * 0.5), math.cos(outer * 0.5)
    d = float(np.dot(da, db))
    if d > ci:
        return 1.0
    if d > co:
        return og * (1 - (d - co) / (ci - co)) + 1.0 * ((d - co) / (ci - co))
    return og


def spat(spos, sdir=(0, 0, -1), model="inverse", mn=1.0, mx=3.402823466e38, ro=1.0, lpos=(0, 0, 0), ldir=(0, 0, -1),
         up=(0, 1, 0), left=False, relative=False, min_gain=0.0, max_gain=1.0, cone=(6.283185, 6.283185, 0.0),
         lcone=(6.283185, 6.283185, 0.0), daf=1.0, svel=(0, 0, 0), lvel=(0, 0, 0), dop=1.0, sos=343.3):
    spos, sdir, lpos, ldir, up = [np.array(v, float) for v in (spos, sdir, lpos, ldir, up)]
    if relative:
        rel, reldir = spos, sdir
    else:
        rel, reldir = lookat(lpos, ldir, up, left, spos, sdir)
    dist = float(np.linalg.norm(rel))
    g = atten(model, dist, mn, mx, ro)
    n = rel / dist if dist > 0.001 else np.zeros(3)
    if dist <= 0.001:
        dist = 0.0
    if dist > 0:
        g *= cone_gain(reldir, -n, *cone)
        if lcone[0] < 6.283185:
            ld = np.array([0, 0, 1.0]) if left else np.array([0, 0, -1.0])
            g *= cone_gain(ld, n, *lcone)
    g = min(max(g, min_gain), max_gain)
    gl = gr = g
    if dist > 0:
        u = rel / dist
        res = []
        for key in ("SL", "SR"):
            d = 1 + (float(np.dot(u, DIRS[key])) - 1) * daf
            d = (d + 1) * 0.5
            d = max(d, 0.2)
            res.append(d)
        gl *= res[0]
        gr *= res[1]
    # doppler (OpenAL style)
    pitch = 1.0
    if dop > 0:
        r = lpos - spos
        ln = float(np.linalg.norm(r))
        if ln > 0:
            vls = float(r @ np.array(lvel, float)) / ln
            vss = float(r @ np.array(svel, float)) / ln
            vls = min(vls, sos / dop)
            vss = min(vss, sos / dop)
            pitch = (sos - dop * vls) / (sos - dop * vss)
    return [gl, gr, pitch]


s = math.sin(0.78)
SPAT = [
    spat((3, 0, 0)),                                                           # 0 inverse
    spat((0, 0, -6), model="linear", mn=1.0, mx=11.0),                         # 1 linear
    spat((4, 0, 3), model="exponential", ro=2.0),                              # 2 exponential
    spat((0, 0, -4), sdir=(1, 0, 0), cone=(1.0, 2.0, 0.3)),                    # 3 outside the cone
    spat((0, 0, -4), sdir=(math.sqrt(1 - 0.49), 0, 0.7), cone=(1.0, 2.0, 0.3)),  # 4 between cones
    spat((4, 0, -0.5), lcone=(1.0, 2.0, 0.4)),                                 # 5 listener cone
    spat((1, 0, -5), lpos=(1, 0, 0), ldir=(1, 0, 0)),                          # 6 rotated listener
    spat((1, 0, -5), lpos=(1, 0, 0), ldir=(1, 0, 0), left=True),               # 7 left handed
    spat((2, 0, 0), relative=True, lpos=(10, 10, 10)),                         # 8 relative positioning
    spat((50, 0, 0), min_gain=0.1),                                            # 9 min gain
    spat((30, 0, 0), mn=5.0, mx=5.0),                                          # 10 min >= max distance
    spat((3, 0, 0), daf=0.5),                                                  # 11 directional attenuation
    spat((0, 0, -10), svel=(0, 0, 20)),                                        # 12 doppler, source approaching
    spat((0, 0, -10), svel=(0, 0, 20), lvel=(0, 0, -15), dop=2.0),             # 13 doppler, both moving, factor 2
    spat((0, 0, -10), svel=(0, 0, 20), dop=0.0),                               # 14 doppler off
]
save("dsp_spatial.f32", SPAT)

# ---------------------------------------------------------------- waveforms
WN = 200
RATE_W = 44100
FREQ_W = 441.0 * 1.37  # not an integer divisor of the rate


def wave_ref(kind, n, amp, rate, freq):
    adv = 1.0 / (rate / freq)
    t = 0.0
    out = np.zeros(n, F32)
    for i in range(n):
        f = t - int(t)
        if kind == 0:
            r = math.sin(2 * PI * t) * amp
        elif kind == 1:
            r = amp if f < 0.5 else -amp
        elif kind == 2:
            r = (2 * abs(2 * (f - 0.5)) - 1) * amp
        else:
            r = 2 * (f - 0.5) * amp
        out[i] = F32(r)
        t += adv
    return out


waves = [wave_ref(k, WN, 0.6, RATE_W, FREQ_W) for k in range(4)]
save("dsp_wave.f32", np.stack(waves))
# a pulse wave with a 0.25 duty cycle
adv = 1.0 / (RATE_W / FREQ_W)
t = 0.0
pulse = np.zeros(WN, F32)
for i in range(WN):
    f = t - int(t)
    pulse[i] = F32(0.6 if f < 0.25 else -0.6)
    t += adv
save("dsp_pulse.f32", pulse)


# ---------------------------------------------------------------- noise (the C uint32 LCG)
class Lcg:
    """ma_lcg: the state is an ma_uint32; 48271 * state wraps modulo 2^32."""

    def __init__(self, seed):
        self.state = seed & 0xFFFFFFFF

    def s32(self):
        self.state = ((48271 * self.state) & 0xFFFFFFFF) % 2147483647
        return self.state

    def f64(self):
        return self.s32() / 2147483647.0


def tz(x):
    if x & 1:
        return 0
    if x == 0:
        return 32
    n = 0
    while not (x >> n) & 1:
        n += 1
    return n


def noise_ref(kind, n, channels, seed, amp, dup=False):
    lcg = Lcg(seed)
    bins = [[0.0] * 16 for _ in range(channels)]
    acc = [0.0] * channels
    counter = [1] * channels
    out = np.zeros((n, channels), F32)

    def one(c):
        if kind == 0:
            return F32(lcg.f64() * amp)
        if kind == 1:
            i = tz(counter[c]) & 15
            prev = bins[c][i]
            nxt = lcg.f64()
            bins[c][i] = nxt
            acc[c] += nxt - prev
            counter[c] += 1
            r = (lcg.f64() + acc[c]) / 10
            return F32(r * amp)
        r = (lcg.f64() + acc[c]) / 1.005
        acc[c] = r
        return F32(r / 20 * amp)

    for i in range(n):
        if dup:
            s = one(0)
            out[i, :] = s
        else:
            for c in range(channels):
                out[i, c] = one(c)
    return out


noises = [noise_ref(0, 100, 1, 4321, 0.8),
          noise_ref(1, 100, 1, 4321, 0.8),
          noise_ref(2, 100, 1, 4321, 0.8),
          noise_ref(0, 100, 2, 99, 0.5),
          noise_ref(1, 100, 2, 99, 0.5),
          noise_ref(1, 100, 2, 99, 0.5, dup=True),
          noise_ref(0, 100, 1, 1234567, 1.0)]
save("dsp_noise.f32", np.concatenate([n.ravel() for n in noises]))

# ---------------------------------------------------------------- C reference script (refdsp.c)
rs = np.random.RandomState(777)


def gainer_scenario(ch, smooth, nops, maxn):
    ops = []
    for k in range(nops):
        r = rs.uniform()
        if k == 0 and rs.uniform() < 0.5:
            r = 0.4  # sometimes set gains before anything was processed (no ramp)
        if r < 0.35:
            ops += [0, int(rs.randint(1, maxn + 1))]
        elif r < 0.55:
            ops += [1, round(float(rs.uniform(0, 2)), 3)]
        elif r < 0.70:
            ops += [2] + [round(float(rs.uniform(0, 2)), 3) for _ in range(ch)]
        elif r < 0.80:
            ops += [3, round(float(rs.uniform(0.2, 1.5)), 3)]
        elif r < 0.88:
            ops += [4, int(rs.randint(1, maxn + 1))]
        else:
            ops += [0, int(rs.randint(1, maxn + 1))]
    ops += [0, int(rs.randint(1, maxn + 1))]
    return [0, ch, smooth, nops + 1] + ops


def panner_scenario(ch, nops):
    pans = [-1.7, -1.0, -0.6, -0.25, 0.0, 0.3, 0.8, 1.0, 2.5]
    ops = []
    for k in range(nops):
        r = rs.uniform()
        if r < 0.4:
            ops += [0, int(rs.randint(1, 20))]
        elif r < 0.8:
            ops += [1, pans[rs.randint(len(pans))]]
        else:
            ops += [2, int(rs.randint(2))]
    ops += [0, 9]
    return [1, ch, 0, nops + 1] + ops


def fader_scenario(ch, nops):
    begs = [-1.0, 0.0, 0.25, 1.0, 2.0]
    ends = [0.0, 0.5, 1.0, 1.5, 2.0]
    lens = [0, 1, 5, 12, 20, 33]
    offs = [0, 0, 3, 7]
    ops = []
    for k in range(nops):
        if rs.uniform() < 0.55:
            ops += [0, int(rs.randint(1, 21))]
        else:
            ops += [1, begs[rs.randint(len(begs))], ends[rs.randint(len(ends))], lens[rs.randint(len(lens))], offs[rs.randint(len(offs))]]
    ops += [0, 25]
    return [2, ch, 0, nops + 1] + ops


scen = []
for ch, sm in [(1, 10), (2, 16), (2, 7), (2, 1), (2, 0), (3, 9), (6, 13), (5, 11), (8, 6)]:
    scen.append(gainer_scenario(ch, sm, 20, 30))
scen.append(gainer_scenario(33, 5, 9, 6))
scen.append(panner_scenario(2, 22))
scen.append(panner_scenario(1, 6))
scen.append(panner_scenario(3, 6))
scen.append(fader_scenario(1, 16))
scen.append(fader_scenario(2, 16))
script = [len(scen)]
for sc in scen:
    script += sc
save("dsp_c_script.f32", script)

ap = argparse.ArgumentParser()
ap.add_argument("--miniaudio", help="folder with miniaudio.h; builds refdsp.c and regenerates dsp_c_out.f32")
ap.add_argument("--vcvars", default="C:/Program Files/Microsoft Visual Studio/18/Community/VC/Auxiliary/Build/vcvars64.bat")
ap.add_argument("--work", default=os.path.join(OUT, "_refdsp_build"))
args = ap.parse_args()
if args.miniaudio:
    os.makedirs(args.work, exist_ok=True)
    bat = os.path.join(args.work, "_build.bat")
    cmd = ('cl /nologo /O1 /fp:precise /DMA_NO_SSE2 /I"%s" /Fe:refdsp.exe "%s" && "%s" "%s" "%s"'
           % (args.miniaudio, os.path.join(OUT, "refdsp.c"), os.path.join(args.work, "refdsp.exe"), os.path.join(OUT, "dsp_c_script.f32"),
              os.path.join(OUT, "dsp_c_out.f32")))
    crlf = chr(13) + chr(10)
    with open(bat, "w", newline="") as f:
        f.write("@echo off" + crlf + 'call "' + os.path.normpath(args.vcvars) + '" >nul' + crlf + cmd + crlf)
    r = subprocess.run(["cmd", "/c", bat], cwd=args.work, capture_output=True, text=True)
    print(r.stdout[-2000:], r.stderr[-2000:])
    if r.returncode != 0:
        raise SystemExit("refdsp build/run failed")

print("wrote fixtures to", OUT)
