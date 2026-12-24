"""Makes opus_*.opus with libsndfile (pip install soundfile), and beside each what libsndfile reads of it: floats, woven.

With the path of a library of libopus as argument also opus_packets.bit: packets of every kind one after another, each as its
length, the state that the coder ends in, and its bytes; and what libopus makes of them as one channel, where each eleventh is
missing: 16 bits.
"""
import ctypes as C
import os
import sys
import numpy as np
import soundfile as sf
from scipy.signal import lfilter

here = os.path.dirname(os.path.abspath(__file__))
rng = np.random.default_rng(5)


def write(name, y, rate, quality):
    path = os.path.join(here, name + ".opus")
    with sf.SoundFile(path, "w", rate, y.shape[1], "OPUS", format="OGG", compression_level=quality) as f:
        f.title = "Glühwürmchen"
        for i in range(0, len(y), 960):
            f.write(y[i : i + 960])
    x, r = sf.read(path, dtype="float32", always_2d=True)
    x.tofile(path + ".f32.raw")
    print(name, len(y), x.shape, r, os.path.getsize(path))


def tones(n, rate, channels):
    t = np.arange(n) / rate
    y = np.stack([0.3 * np.sin(2 * np.pi * (220 + 90 * c) * t) + 0.02 * rng.normal(size=n) for c in range(channels)], 1)
    for at in range(700, n, 2300):  # strokes, so that short blocks come too
        m = min(300, n - at)
        y[at : at + m] += (rng.normal(size=(m, channels)) * 0.5) * np.exp(-np.arange(m) / 40)[:, None]
    return y.clip(-1, 1)


def voice(n):
    t = np.arange(n) / 48000
    x = np.diff(np.floor(np.cumsum(130 + 30 * np.sin(4.4 * t) + 15 * np.sin(14 * t)) / 48000), prepend=0) * 8 + rng.normal(0, 0.03, n)
    x = np.where(np.sin(12 * t) > 0.8, rng.normal(0, 0.6, n), x)
    for f, w in ((600, 90), (1400, 120), (2600, 160), (5200, 400), (9000, 900)):
        r = np.exp(-np.pi * w / 48000)
        x = lfilter([1 - r], [1, -2 * r * np.cos(2 * np.pi * f / 48000), r * r], x) * 6 + 0.2 * x
    x = x * np.clip(np.sin(2.8 * t) * 4 + 2.2, 0, 1)
    return (0.35 * x / abs(x).max()).astype(np.float32)


def packets(lib):
    L = C.CDLL(lib)
    L.opus_encoder_create.restype = L.opus_decoder_create.restype = C.c_void_p
    floats = C.POINTER(C.c_float)
    rate, vbr, band, fec, loss, signal = 4002, 4006, 4008, 4012, 4014, 4024
    nb, mb, wb, swb, fb = 1101, 1102, 1103, 1104, 1105
    talk = [(fec, 1), (loss, 25), (signal, 3001)]
    # channels, what for, ms, how many, settings
    kinds = [
        (1, 2048, 20, 12, talk + [(rate, 16000), (band, wb)]),
        (1, 2048, 10, 14, talk + [(rate, 14000), (band, nb)]),
        (1, 2048, 60, 5, talk + [(rate, 16000), (band, mb)]),
        (2, 2048, 20, 12, talk + [(rate, 36000), (band, wb)]),
        (1, 2048, 20, 12, talk + [(rate, 34000), (band, fb)]),
        (2, 2048, 10, 14, talk + [(rate, 60000), (band, swb)]),
        (2, 2049, 20, 14, [(rate, 96000)]),
        (1, 2051, 5, 20, [(rate, 64000)]),
        (2, 2051, 2.5, 30, [(rate, 128000)]),
        (1, 2048, 40, 6, talk + [(rate, 20000), (band, wb)]),
        (2, 2049, 10, 14, [(rate, 40000), (vbr, 0)]),
    ]
    s = voice(48000 * 4)
    s[100000:150000] += tones(50000, 48000, 1)[:, 0].astype(np.float32) * 0.5
    at, out, all_ = 0, b"", []
    room = C.create_string_buffer(4000)
    for ch, what, ms, many, sets in kinds:
        e = C.c_void_p(L.opus_encoder_create(48000, ch, what, C.byref(C.c_int())))
        for k, x in sets:
            assert L.opus_encoder_ctl(e, C.c_int(k), C.c_int(x)) == 0
        n = int(48 * ms)
        for _ in range(many):
            x = np.stack([s[at : at + n], s[at + 200 : at + 200 + n] * 0.6], 1).ravel() if ch == 2 else s[at : at + n].copy()
            r = L.opus_encode_float(e, x.ctypes.data_as(floats), n, room, 4000)
            end = C.c_uint32()
            L.opus_encoder_ctl(e, C.c_int(4031), C.byref(end))
            out += r.to_bytes(4, "big") + end.value.to_bytes(4, "big") + room.raw[:r]
            all_.append((room.raw[:r], n))
            at += n
    open(os.path.join(here, "opus_packets.bit"), "wb").write(out)
    d = C.c_void_p(L.opus_decoder_create(48000, 1, C.byref(C.c_int())))
    pcm, buf = [], np.zeros(5760, np.float32)
    for k, (p, n) in enumerate(all_):
        if k % 11 == 5:
            p = all_[k + 1][0]
        r = L.opus_decode_float(d, p, len(p), buf.ctypes.data_as(floats), n, int(k % 11 == 5))
        assert r == n
        pcm.append(buf[:n].copy())
    np.clip(np.round(np.concatenate(pcm) * 32768), -32768, 32767).astype("<i2").tofile(os.path.join(here, "opus_packets.bit.s16.raw"))
    print("packets", len(all_), len(out), at, sorted({p[0] >> 3 for p, _ in all_}))


write("opus_stereo", tones(20000, 48000, 2), 48000, 0.4)
write("opus_mono", voice(24000)[:, None], 48000, 0.9)
write("opus_6ch", tones(5000, 48000, 6), 48000, 0.6)
if len(sys.argv) > 1:
    packets(sys.argv[1])
