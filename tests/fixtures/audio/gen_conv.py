"""Generate the data-converter fixtures for tests/audio_codecs.str (`decoder: conversion` tests).

Each case decodes one of the existing WAV/FLAC/MP3 fixtures with a full ma_decoder config
(format, channels, sample rate, mix mode, channel map) through refcv.exe, the real miniaudio
0.11.26 built with MSVC (see refcv.c for the build line; use the DMA_DR_MP3_NO_SIMD build so
the MP3 backend runs the scalar code the port translates). The output goes to
`cv_<src>_<tag>.raw`, plus `cv_<src>_<tag>.seek.raw` for the cases with a seek, and the
format, channels, rate, length and frame count miniaudio reported go to `conv_cases.txt`, from
which gen_codecs.py writes the test table.

Cases avoid the paths where miniaudio's channel converter is wrong and `channels.str`
deliberately differs: u8 mono-out, s24 shuffle, u8 weights start, and s16 mono-out, which in C
divides a signed sum by an unsigned channel count (so a negative sum is divided as a huge
positive number and comes out as floor(sum/2) for two channels, wrong for three or more).
Wherever channels change to mono the converter runs in f32; the s16 mono case has its own test.

Run from the repo root:  python tests/fixtures/audio/gen_conv.py [path\to\refcv.exe]
"""
import os
import subprocess
import sys

import numpy as np
import soundfile as sf

HERE = os.path.dirname(os.path.abspath(__file__))
REFCV = os.environ.get(
    "REFCV",
    r"C:\Users\Weaver\AppData\Local\Temp\claude\s\970699706117\scratchpad\ref\refcv.exe",
)
if len(sys.argv) > 1:
    REFCV = sys.argv[1]


def path(n):
    return os.path.join(HERE, n)


# A 5.1 source: libsndfile's WAVEX writes the extensible header.
rng = np.random.default_rng(31)
t = np.arange(360)
six = np.stack([0.5 * np.sin(2 * np.pi * (0.01 + 0.007 * c) * t) + 0.1 * rng.uniform(-1, 1, 360) for c in range(6)], 1)
sf.write(path("conv_src_6ch.wav"), np.clip(six, -0.9, 0.9), 48000, format="WAVEX", subtype="PCM_16")

# source, tag, fmt, channels, rate, mix, map, seek
W, F, M = "wav_", "flac_", "mp3_"
CASES = [
    ("wav_s16_stereo.wav", "f32", "f32", None, None, None, None, None),
    ("wav_s16_stereo.wav", "s32", "s32", None, None, None, None, None),
    ("wav_s16_stereo.wav", "u8", "u8", None, None, None, None, None),
    ("wav_s16_stereo.wav", "s24", "s24", None, None, None, None, None),
    ("wav_f32_stereo.wav", "s16", "s16", None, None, None, None, None),
    ("wav_f32_stereo.wav", "u8", "u8", None, None, None, None, None),
    ("wav_f32_stereo.wav", "s24", "s24", None, None, None, None, None),
    ("wav_u8_mono.wav", "s16", "s16", None, None, None, None, None),
    ("wav_u8_mono.wav", "ch2", "s16", 2, None, None, None, None),
    ("wav_u8_mono.wav", "ch2f", "f32", 2, None, None, None, None),
    ("wav_u8_mono.wav", "r22", "s16", None, 22050, None, None, None),
    ("wav_s24_stereo.wav", "ch1f", "f32", 1, None, None, None, None),
    ("wav_s24_stereo.wav", "r44", "s16", None, 44100, None, None, None),
    ("wav_s16_stereo.wav", "ch1f", "f32", 1, None, None, None, None),
    ("wav_s16_stereo.wav", "ch1sf", "f32", 1, None, 1, None, None),
    ("wav_s16_stereo.wav", "r48", None, None, 48000, None, None, 130),
    ("wav_s16_stereo.wav", "r22ch1f", "f32", 1, 22050, None, None, 100),
    ("wav_s16_stereo.wav", "swap", None, None, None, None, "3,2", None),
    ("wav_s16_stereo.wav", "ch3", "s16", 3, None, None, None, None),
    ("wav_alaw_mono.wav", "ch2r44", None, 2, 44100, None, None, None),
    ("conv_src_6ch.wav", "ch2", None, 2, None, None, None, None),
    ("conv_src_6ch.wav", "ch2s", None, 2, None, 1, None, None),
    ("conv_src_6ch.wav", "ch2r44f", "f32", 2, 44100, None, None, 90),
    ("conv_src_6ch.wav", "ch1", "f32", 1, None, None, None, None),
    ("flac_sf_s16_stereo.flac", "s16", "s16", None, None, None, None, None),
    ("flac_sf_s16_stereo.flac", "s32", "s32", None, None, None, None, None),
    ("flac_sf_s16_stereo.flac", "u8", "u8", None, None, None, None, None),
    ("flac_sf_s16_stereo.flac", "s24", "s24", None, None, None, None, None),
    ("flac_sf_s16_stereo.flac", "ch1", None, 1, None, None, None, None),
    ("flac_sf_s16_stereo.flac", "r48", None, None, 48000, None, None, 200),
    ("flac_sf_s16_stereo.flac", "r48ch1f", "f32", 1, 48000, None, None, None),
    ("flac_my_6ch_s20.flac", "ch2", None, 2, None, None, None, None),
    ("flac_my_6ch_s20.flac", "ch2r22s", "s16", 2, 22050, None, None, 111),
    ("flac_sf_s24_mono.flac", "r22", None, None, 22050, None, None, 77),
    ("flac_sf_s24_mono.flac", "ch2s", "s16", 2, None, None, None, None),
    ("mp3_s44.mp3", "s16", "s16", None, None, None, None, None),
    ("mp3_s44.mp3", "s32", "s32", None, None, None, None, None),
    ("mp3_s44.mp3", "ch1", None, 1, None, None, None, None),
    ("mp3_s44.mp3", "r48", None, None, 48000, None, None, 500),
    ("mp3_s44.mp3", "r22", None, None, 22050, None, None, None),
    ("mp3_s44.mp3", "ch1r48f", "f32", 1, 48000, None, None, 321),
    ("mp3_s48.mp3", "r22", None, None, 22050, None, None, 400),
    ("mp3_m22.mp3", "ch2", None, 2, None, None, None, None),
    ("mp3_m22.mp3", "ch2r48", None, 2, 48000, None, None, 1000),
]
# Cases that also skip frames with a NULL-output read (a forward seek by reading) before reading
# 90 frames. With a resampler the skip still runs the resampler, but its result is not the
# same as reading and discarding, so it has its own reference.
SKIPS = {
    ("wav_s16_stereo.wav", "r48"): 120,
    ("wav_s24_stereo.wav", "r44"): 200,
    ("conv_src_6ch.wav", "ch2r44f"): 100,
    ("flac_sf_s16_stereo.flac", "r48"): 333,
    ("mp3_s44.mp3", "r22"): 700,
    ("wav_s16_stereo.wav", "f32"): 150,
    ("mp3_s44.mp3", "s16"): 400,
    ("flac_sf_s16_stereo.flac", "ch1"): 250,
}
FMT = {"u8": 1, "s16": 2, "s24": 3, "s32": 4, "f32": 5}


def arg(v):
    return "-" if v is None else str(v)


lines = []
for src, tag, fmt, ch, rate, mix, cmap, seek in CASES:
    stem = src.split(".")[0]
    out = path(f"cv_{stem}_{tag}.raw")
    base = [REFCV, path(src), out, arg(fmt), arg(ch), arg(rate), arg(mix), arg(cmap)]
    r = subprocess.run(base + ["-", "-"], capture_output=True, text=True)
    assert r.returncode == 0, (src, tag, r.stdout, r.stderr)
    info = dict(w.split("=") for w in r.stdout.split())
    if seek:
        out2 = path(f"cv_{stem}_{tag}.seek.raw")
        r2 = subprocess.run([REFCV, path(src), out2, arg(fmt), arg(ch), arg(rate), arg(mix), arg(cmap), str(seek), "90"], capture_output=True, text=True)
        assert r2.returncode == 0, (src, tag, r2.stdout)
    skip = SKIPS.get((src, tag), 0)
    if skip:
        out3 = path(f"cv_{stem}_{tag}.skip.raw")
        r3 = subprocess.run([REFCV, path(src), out3, arg(fmt), arg(ch), arg(rate), arg(mix), arg(cmap), "-", "90", str(skip)], capture_output=True, text=True)
        assert r3.returncode == 0, (src, tag, r3.stdout)
    lines.append(
        f"{src} {tag} {FMT.get(fmt, 0)} {ch or 0} {rate or 0} {mix or 0} {1 if cmap else 0} {seek or 0} "
        f"{info['format']} {info['channels']} {info['rate']} {info['length']} {info['frames']} {skip}"
    )
open(path("conv_cases.txt"), "w").write("\n".join(lines) + "\n")
print("\n".join(lines))
