#!/usr/bin/env python
"""Generate the MP3 fixtures for tests/audio_codecs.str (`mp3:` tests).

usage: python gen_mp3.py --refdec <refdec_scalar.exe> [--refdec-simd <refdec.exe>]

Inputs are made with soundfile (libsndfile 1.2.2 + LAME) for real Layer 3 files, and with a
small bit writer for synthetic Layer 1, 2 and 3 streams (valid headers and side info, random
payload) that reach code paths LAME never produces (Layer 1/2, intensity stereo, mixed blocks...).

The reference output is the real miniaudio 0.11.26 (see `refdec.c` in this folder), built with
`-DMA_DR_MP3_NO_SIMD` so that it runs the scalar code that the Strata port translates:

    cl /O1 /fp:precise /DMA_DR_MP3_NO_SIMD /Fe:refdec_scalar.exe refdec.c   (with miniaudio.h next to it)

`--refdec-simd` is the default (SSE2) build; if given, the script reports how far the two
builds differ (they can differ by one least significant bit, see the module doc of mp3.str).

Outputs, all in this folder: mp3_<name>.mp3, mp3_<name>.s16.raw (decoded by miniaudio as S16
interleaved) and mp3_expected.txt (channels, rate, length per fixture, as miniaudio reports them).
libsndfile (mpg123) decodes the real files too; the script checks that miniaudio agrees with it.
"""
import argparse
import os
import subprocess
import sys

import numpy as np
import soundfile as sf

HERE = os.path.dirname(os.path.abspath(__file__))


def out(name):
    return os.path.join(HERE, name)


# ---------------------------------------------------------------------------------------------
# Real encodes (libsndfile + LAME).

def signal(n, sr, ch, seed):
    rng = np.random.default_rng(seed)
    t = np.arange(n) / sr
    x = 0.3 * np.sin(2 * np.pi * 440 * t) + 0.2 * np.sin(2 * np.pi * 1234.5 * t)
    x[n // 2 : n // 2 + 8] += 0.8  # a click makes LAME switch to short blocks
    x += 0.02 * rng.standard_normal(n)
    if ch == 2:
        y = 0.3 * np.sin(2 * np.pi * 660 * t) + 0.1 * rng.standard_normal(n)
        return np.stack([x, y], 1).astype(np.float32)
    return x.astype(np.float32)


def encode(name, sr, ch, seconds, seed, **kw):
    x = signal(int(sr * seconds), sr, ch, seed)
    sf.write(out("mp3_%s.mp3" % name), x, sr, format="MP3", subtype="MPEG_LAYER_III", **kw)


def encode_bytes(sr, ch, seconds, seed, **kw):
    import io
    buf = io.BytesIO()
    sf.write(buf, signal(int(sr * seconds), sr, ch, seed), sr, format="MP3", subtype="MPEG_LAYER_III", **kw)
    return buf.getvalue()


def first_frame_size(d, start=0):
    """Size of the frame whose header is at `start` (Layer 3 only)."""
    h = d[start : start + 4]
    ver = (h[1] >> 3) & 3
    layer = (h[1] >> 1) & 3
    assert layer == 1
    br_idx = h[2] >> 4
    sr_idx = (h[2] >> 2) & 3
    pad = (h[2] >> 1) & 1
    mpeg1 = ver == 3
    br = ([0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320] if mpeg1
          else [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160])[br_idx]
    sr = [44100, 48000, 32000][sr_idx] >> (0 if mpeg1 else 1) >> (1 if ver == 0 else 0)
    return (144 if mpeg1 else 72) * br * 1000 // sr + pad


def id3v2(payload_len=40):
    # A minimal ID3v2.3 tag with one text frame and padding.
    body = b"TIT2" + (6).to_bytes(4, "big") + b"\x00\x00" + b"\x00Hello" + b"\x00" * payload_len
    size = len(body)
    syncsafe = bytes([(size >> 21) & 0x7F, (size >> 14) & 0x7F, (size >> 7) & 0x7F, size & 0x7F])
    return b"ID3\x03\x00\x00" + syncsafe + body


def id3v1():
    return b"TAG" + b"Strata test".ljust(30, b"\x00") + b"\x00" * 95


# ---------------------------------------------------------------------------------------------
# Synthetic streams.

class Bits:
    def __init__(self):
        self.bits = []

    def put(self, v, n):
        for i in range(n - 1, -1, -1):
            self.bits.append((v >> i) & 1)

    def tobytes(self, size=None):
        b = self.bits + [0] * (-len(self.bits) % 8)
        out_ = bytearray()
        for i in range(0, len(b), 8):
            v = 0
            for k in range(8):
                v = (v << 1) | b[i + k]
            out_.append(v)
        if size is not None:
            assert len(out_) <= size, (len(out_), size)
            out_ += bytes(size - len(out_))
        return bytes(out_)


BR = {
    (1, 3): [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
    (0, 3): [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    (1, 2): [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
    (0, 2): [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    (1, 1): [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    (0, 1): [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
}


def header(mpeg1, layer, br_kbps, sr_idx, mode, mode_ext, padding, mpeg25=False):
    """`br_kbps` 0 is free format."""
    ver = 3 if mpeg1 else (0 if mpeg25 else 2)
    lbits = {1: 3, 2: 2, 3: 1}[layer]
    idx = 0 if br_kbps == 0 else BR[(1 if mpeg1 else 0, layer)].index(br_kbps)
    return bytes([0xFF, 0xE0 | (ver << 3) | (lbits << 1) | 1, (idx << 4) | (sr_idx << 2) | (padding << 1), (mode << 6) | (mode_ext << 4)])


def frame_bytes(mpeg1, layer, br_kbps, sr_hz, padding):
    if layer == 1:
        return (12 * br_kbps * 1000 // sr_hz + padding) * 4
    if layer == 2 or mpeg1:
        return 144 * br_kbps * 1000 // sr_hz + padding
    return 72 * br_kbps * 1000 // sr_hz + padding


BITALLOC_CODE = [
    0, 17, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    0, 17, 18, 3, 19, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16,
    0, 17, 18, 3, 19, 4, 5, 16,
    0, 17, 18, 16,
    0, 17, 18, 19, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    0, 17, 18, 3, 19, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14,
    0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
]


def l12_alloc(layer, mpeg1, mode, mode_ext, br, sr_idx):
    """The subband allocation tables of dr_mp3 (`L12_subband_alloc_table`)."""
    stereo_bands = 0 if mode == 3 else ((mode_ext << 2) + 4 if mode == 1 else 32)
    if layer == 1:
        ent, nb = [(76, 4, 32)], 32
    elif not mpeg1:
        ent, nb = [(60, 4, 4), (44, 3, 7), (44, 2, 19)], 30
    else:
        ent, nb = [(0, 4, 3), (16, 4, 8), (32, 3, 12), (40, 2, 7)], 27
        kbps = br >> (1 if mode != 3 else 0)
        if kbps == 0:
            kbps = 192
        if kbps < 56:
            ent = [(44, 4, 2), (44, 3, 10)]
            nb = 12 if sr_idx == 2 else 8
        elif kbps >= 96 and sr_idx != 1:
            nb = 30
    return ent, nb, min(stereo_bands, nb)


def synth_l12(layer, mpeg1, mode, mode_ext, br, sr_idx, nframes, seed, density=0.5):
    """Layer 1/2 frames with a valid structure (allocation, scfsi, scale factors, samples)
    and random contents, sized to fit the frame."""
    rng = np.random.default_rng(seed)
    sr = ([44100, 48000, 32000][sr_idx]) >> (0 if mpeg1 else 1)
    ent, nbands, sbands = l12_alloc(layer, mpeg1, mode, mode_ext, br, sr_idx)
    out_ = bytearray()
    for _ in range(nframes):
        fb = frame_bytes(mpeg1, layer, br, sr, 0)
        avail = (fb - 4) * 8
        dens = density
        while True:
            b = Bits()
            ba = [0] * (2 * nbands)
            k = 0
            e = 0
            tab = width = 0
            for i in range(nbands):
                if i == k:
                    tab, width, cnt = ent[e]
                    k += cnt
                    e += 1
                code = 0 if rng.random() > dens else int(rng.integers(1, 1 << width))
                code = min(code, (1 << width) - 1)
                b.put(code, width)
                v = BITALLOC_CODE[tab + code]
                ba[2 * i] = v
                ba[2 * i + 1] = v
                if i < sbands:
                    code = 0 if rng.random() > dens else int(rng.integers(1, 1 << width))
                    b.put(code, width)
                    ba[2 * i + 1] = BITALLOC_CODE[tab + code]
                if sbands == 0:
                    ba[2 * i + 1] = 0
            scf_codes = [0] * (2 * nbands)
            for i in range(2 * nbands):
                if ba[i]:
                    if layer == 2:
                        scf_codes[i] = int(rng.integers(0, 4))
                        b.put(scf_codes[i], 2)
                    else:
                        scf_codes[i] = 2
            for i in range(2 * nbands):
                if ba[i]:
                    mask = 4 + ((19 >> scf_codes[i]) & 3)
                    m = 4
                    while m:
                        if mask & m:
                            b.put(int(rng.integers(24, 56)), 6)
                        m >>= 1
            # Bands above the intensity bound have a single allocation for both channels.
            for i in range(sbands, nbands):
                ba[2 * i + 1] = 0
            gs = 1 if layer == 1 else 3
            for _igr in range(3):
                for _j in range(4):
                    for i in range(2 * nbands):
                        v = ba[i]
                        if v == 0:
                            continue
                        if v < 17:
                            for _k in range(gs):
                                b.put(int(rng.integers(0, 1 << v)), v)
                        else:
                            mod = (2 << (v - 17)) + 1
                            b.put(int(rng.integers(0, 1 << (mod + 2 - (mod >> 3)))), mod + 2 - (mod >> 3))
            if len(b.bits) <= avail:
                break
            dens *= 0.7
        payload = b.tobytes(fb - 4)
        out_ += header(mpeg1, layer, br, sr_idx, mode, mode_ext, 0) + payload
    return bytes(out_)


def synth_l3(mpeg1, mode, mode_ext, br, sr_idx, nframes, seed, mpeg25=False, bt_choices=(0, 0, 0, 1, 2, 3), gain=(90, 150), main_begin=0, free_size=None):
    """Layer 3 frames with valid side info and random main data (part2_3_length fits the payload)."""
    rng = np.random.default_rng(seed)
    mono = mode == 3
    nch = 1 if mono else 2
    ngr = 2 if mpeg1 else 1
    sr = ([44100, 48000, 32000][sr_idx]) >> (0 if mpeg1 else 1) >> (1 if mpeg25 else 0)
    out_ = bytearray()
    side_bytes = (17 if mono else 32) if mpeg1 else (9 if mono else 17)
    for _ in range(nframes):
        fb = free_size if free_size else frame_bytes(mpeg1, 3, br, sr, 0)
        payload_bits = (fb - 4 - side_bytes) * 8
        per = max(8, payload_bits // (ngr * nch))
        b = Bits()
        if mpeg1:
            b.put(main_begin, 9)
            b.put(0, 5 if mono else 3)
            for _c in range(nch):
                b.put(int(rng.integers(0, 16)), 4)  # scfsi
        else:
            b.put(main_begin, 8)
            b.put(0, 1 if mono else 2)
        for _g in range(ngr):
            for _c in range(nch):
                b.put(int(rng.integers(per // 2, per)), 12)  # part2_3_length
                b.put(int(rng.integers(0, 289)), 9)  # big_values
                b.put(int(rng.integers(gain[0], gain[1])), 8)  # global_gain
                b.put(int(rng.integers(0, 16 if mpeg1 else 512)), 4 if mpeg1 else 9)  # scalefac_compress
                bt = int(rng.choice(bt_choices))
                if bt != 0:
                    b.put(1, 1)
                    b.put(bt, 2)
                    b.put(int(rng.integers(0, 2)) if bt == 2 else 0, 1)  # mixed_block_flag
                    b.put(int(rng.integers(0, 32)), 5)
                    b.put(int(rng.integers(0, 32)), 5)
                    for _s in range(3):
                        b.put(int(rng.integers(0, 8)), 3)
                else:
                    b.put(0, 1)
                    for _s in range(3):
                        b.put(int(rng.integers(0, 32)), 5)
                    b.put(int(rng.integers(0, 16)), 4)
                    b.put(int(rng.integers(0, 8)), 3)
                if mpeg1:
                    b.put(int(rng.integers(0, 2)), 1)  # preflag
                b.put(int(rng.integers(0, 2)), 1)  # scalefac_scale
                b.put(int(rng.integers(0, 2)), 1)  # count1table_select
        side = b.tobytes(side_bytes)
        h = header(mpeg1, 3, br, sr_idx, mode, mode_ext, 0, mpeg25)
        main = rng.integers(0, 256, fb - 4 - side_bytes, dtype=np.uint8).tobytes()
        out_ += h + side + main
    return bytes(out_)


# ---------------------------------------------------------------------------------------------

def run_ref(exe, path, outpath, fmt="s16", seek=0, count=None):
    args = [exe, path, outpath, fmt, str(seek)]
    if count is not None:
        args.append(str(count))
    r = subprocess.run(args, capture_output=True, text=True)
    return r.stdout.strip()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--refdec", required=True)
    ap.add_argument("--refdec-simd")
    a = ap.parse_args()

    names = []

    def write(name, data):
        with open(out("mp3_%s.mp3" % name), "wb") as f:
            f.write(data)
        names.append(name)

    # Real encodes. libsndfile always writes a Xing/Info frame with a LAME tag.
    encode("m22", 22050, 1, 0.30, 1)  # MPEG-2 mono
    encode("s44", 44100, 2, 0.12, 2)  # MPEG-1 stereo (joint)
    encode("s44v", 44100, 2, 0.12, 3, bitrate_mode="VARIABLE", compression_level=0.5)
    encode("m8", 8000, 1, 0.60, 4)  # MPEG-2.5
    encode("m11", 11025, 1, 0.40, 5)  # MPEG-2.5
    encode("s32", 32000, 2, 0.12, 6)
    encode("s48", 48000, 2, 0.10, 7)
    for n in ("m22", "s44", "s44v", "m8", "m11", "s32", "s48"):
        names.append(n)
    d = open(out("mp3_s44.mp3"), "rb").read()
    n0 = first_frame_size(d)
    write("s44_noxing", d[n0:])  # same audio without the Xing frame: length needs a full scan
    d = open(out("mp3_m22.mp3"), "rb").read()
    write("m22_noxing", d[first_frame_size(d):])
    d = encode_bytes(8000, 1, 1.6, 8)
    write("m8long_noxing", d[first_frame_size(d):])  # 22 frames: long enough for a seek table
    tag = id3v2()
    d = open(out("mp3_s44.mp3"), "rb").read()
    write("s44_id3", tag + d + id3v1())  # ID3v2 in front, ID3v1 behind
    d = open(out("mp3_m22.mp3"), "rb").read()
    write("m22_id3v2", tag + d)

    # Synthetic streams.
    write("syn_l2_stereo", synth_l12(2, True, 0, 0, 128, 0, 6, 11))
    write("syn_l2_joint", synth_l12(2, True, 1, 2, 96, 1, 6, 12))
    write("syn_l2_mono_lowrate", synth_l12(2, True, 3, 0, 48, 2, 8, 13))
    write("syn_l2_mpeg2", synth_l12(2, False, 0, 0, 64, 0, 8, 14))
    write("syn_l1_stereo", synth_l12(1, True, 0, 0, 192, 0, 8, 15))
    write("syn_l1_joint", synth_l12(1, True, 1, 1, 256, 1, 8, 16))
    write("syn_l1_mono", synth_l12(1, True, 3, 0, 128, 2, 8, 17))
    write("syn_l3_mono1", synth_l3(True, 3, 0, 64, 0, 6, 21))
    write("syn_l3_stereo1", synth_l3(True, 0, 0, 64, 1, 4, 22, gain=(130, 185)))
    write("syn_l3_ms1", synth_l3(True, 1, 2, 64, 0, 4, 23, gain=(110, 165)))
    write("syn_l3_is1", synth_l3(True, 1, 1, 64, 0, 4, 24, gain=(110, 165)))
    write("syn_l3_isms1", synth_l3(True, 1, 3, 64, 2, 4, 25, gain=(110, 165)))
    write("syn_l3_mono2", synth_l3(False, 3, 0, 24, 0, 8, 26))
    write("syn_l3_is2", synth_l3(False, 1, 1, 32, 1, 8, 27, gain=(110, 170)))
    write("syn_l3_ms2", synth_l3(False, 1, 2, 32, 2, 8, 28, gain=(110, 170)))
    write("syn_l3_mpeg25", synth_l3(False, 3, 0, 16, 0, 10, 29, mpeg25=True, gain=(120, 170)))
    write("syn_l3_freefmt", synth_l3(True, 3, 0, 0, 0, 8, 30, free_size=300))  # free format: size found by scanning

    # Damaged streams: dr_mp3 resynchronises on the next frame.
    rng = np.random.default_rng(99)
    d = open(out("mp3_s44_noxing.mp3"), "rb").read()
    bad = bytearray(d)
    bad[1100:1300] = rng.integers(0, 256, 200, dtype=np.uint8).tobytes()
    write("s44_noxing_corrupt", bytes(bad))
    d = open(out("mp3_m22.mp3"), "rb").read()
    write("m22_junkprefix", rng.integers(0, 256, 300, dtype=np.uint8).tobytes().replace(bytes([255]), bytes([127])) + d)

    if os.path.exists(a.refdec):
        lines = []
        worst = 0
        for n in names:
            mp3 = out("mp3_%s.mp3" % n)
            raw = out("mp3_%s.s16.raw" % n)
            info = run_ref(a.refdec, mp3, raw)
            kv = dict(p.split("=") for p in info.split())
            lines.append("%s %s %s %s %s" % (n, kv["channels"], kv["rate"], kv["length"], kv["frames"]))
            # f32 output of miniaudio must be exactly s16 / 32768.
            tmp = out("tmp_f32.raw")
            run_ref(a.refdec, mp3, tmp, "f32")
            f = np.fromfile(tmp, dtype=np.float32)
            s = np.fromfile(raw, dtype=np.int16)
            assert np.array_equal(f, s.astype(np.float32) * np.float32(0.000030517578125)), n
            os.remove(tmp)
            if a.refdec_simd and os.path.exists(a.refdec_simd):
                tmp = out("tmp_simd.raw")
                run_ref(a.refdec_simd, mp3, tmp)
                s2 = np.fromfile(tmp, dtype=np.int16)
                os.remove(tmp)
                worst = max(worst, int(np.abs(s.astype(np.int32) - s2.astype(np.int32)).max()) if len(s) == len(s2) and len(s) else 99)
            # Cross-check the real encodes against libsndfile (mpg123).
            if not n.startswith("syn_"):
                try:
                    y, _ = sf.read(mp3, dtype="int16", always_2d=False)
                    k = min(len(y), len(s) // int(kv["channels"]))
                    ref = s.reshape(-1, int(kv["channels"])).squeeze()
                    diff = np.abs(y[:k].astype(np.int32) - ref[:k].astype(np.int32))
                    print("%-14s miniaudio vs libsndfile: frames %d/%d max diff %d (len %s)" % (n, len(y), len(s) // int(kv["channels"]), diff.max(), kv["length"]))
                except Exception as e:  # pragma: no cover
                    print(n, "libsndfile could not read:", e)
        # Seek references: miniaudio's seek output equals the tail of the linear decode.
        for n in ("s44", "m22_noxing", "syn_l3_ms1"):
            mp3 = out("mp3_%s.mp3" % n)
            full = np.fromfile(out("mp3_%s.s16.raw" % n), dtype=np.int16)
            ch = int([l.split()[1] for l in lines if l.split()[0] == n][0])
            for k in (1, 700, 1500):
                tmp = out("tmp_seek.raw")
                run_ref(a.refdec, mp3, tmp, "s16", k)
                t = np.fromfile(tmp, dtype=np.int16)
                os.remove(tmp)
                assert np.array_equal(t, full[k * ch :]), (n, k)
        with open(out("mp3_expected.txt"), "w") as f:
            f.write("\n".join(lines) + "\n")
        print("\n".join(lines))
        if a.refdec_simd:
            print("largest sample difference scalar vs SIMD miniaudio build: %d" % worst)
    else:
        print("refdec not found; wrote the mp3 files only")


if __name__ == "__main__":
    main()
