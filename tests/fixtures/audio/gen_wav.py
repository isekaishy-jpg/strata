"""Generate the WAV/AIFF/W64/RF64 fixtures for tests/audio_codecs.str.

Containers and sample formats come from two sources:
  * libsndfile (via soundfile): PCM u8/16/24/32, float, double, A-law, mu-law, MS ADPCM,
    IMA ADPCM, WAVEX, RF64, W64, RIFX, AIFF and AIFC variants;
  * hand-built files (struct) for the edge cases libsndfile does not write: an odd-sized
    chunk before `data`, a streaming header (0xFFFFFFFF sizes), a data chunk longer than the
    file, a file cut mid-frame, 12-bit and 40-bit PCM.

The expected output is the real miniaudio (MSVC build of miniaudio.h 0.11.26 wrapped in
refdec.exe, `refdec in out.raw [native|f32|s16|s32]`), so it is bit-exact by definition.
Per fixture we store `<name>.raw` (miniaudio's native format) and, for a subset,
`<name>.f32.raw`, `<name>.s16.raw` and `<name>.s32.raw`. The PCM files are also cross-checked
against soundfile.

`wav_cases.txt` lists what refdec reported (format channels rate length frames) per fixture;
the Strata test table is generated from it.

Run from the repo root:  python tests/fixtures/audio/gen_wav.py [path\\to\\refdec.exe]
"""
import os
import struct
import subprocess
import sys

import numpy as np
import soundfile as sf

HERE = os.path.dirname(os.path.abspath(__file__))
REFDEC = os.environ.get(
    "REFDEC",
    r"C:\Users\Weaver\AppData\Local\Temp\claude\s\970699706117\scratchpad\ref\refdec.exe",
)
if len(sys.argv) > 1:
    REFDEC = sys.argv[1]


def path(name):
    return os.path.join(HERE, name)


def signal(frames, channels, seed):
    """A sine sweep plus noise, in [-0.8, 0.8], deterministic."""
    rng = np.random.default_rng(seed)
    t = np.arange(frames)
    out = np.zeros((frames, channels))
    for c in range(channels):
        f = 0.03 + 0.017 * c
        out[:, c] = 0.55 * np.sin(2 * np.pi * f * t * (1 + t / (4.0 * frames))) + 0.25 * rng.uniform(-1, 1, frames)
    return np.clip(out, -0.8, 0.8)


def refdec(src, dst, fmt):
    r = subprocess.run([REFDEC, src, dst, fmt], capture_output=True, text=True)
    if r.returncode != 0:
        return None
    words = dict(w.split("=") for w in r.stdout.split())
    return words


cases = []  # (name, info, refs)


def add(name, refs=()):
    """Run refdec on fixture `name` and record the result."""
    p = path(name)
    info = refdec(p, p + ".raw.tmp", "native")
    if info is None:
        cases.append((name, None, []))
        if os.path.exists(p + ".raw.tmp"):
            os.remove(p + ".raw.tmp")
        return
    os.replace(p + ".raw.tmp", p + ".raw")
    got = []
    for fmt in refs:
        i2 = refdec(p, p + "." + fmt + ".raw", fmt)
        assert i2 is not None, (name, fmt)
        got.append(fmt)
    cases.append((name, info, got))


def sfw(name, data, sr, fmt, subtype, **kw):
    sf.write(path(name), data, sr, format=fmt, subtype=subtype, **kw)


# ---------------------------------------------------------------------------------
# libsndfile fixtures

sig1 = signal(400, 1, 1)
sig2 = signal(400, 2, 2)
sigl = signal(3000, 1, 3)
sigl2 = signal(2000, 2, 4)

sfw("wav_u8_mono.wav", sig1, 11025, "WAV", "PCM_U8")
sfw("wav_s16_stereo.wav", sig2, 44100, "WAV", "PCM_16")
sfw("wav_s24_stereo.wav", sig2, 48000, "WAV", "PCM_24")
sfw("wav_s32_mono.wav", sig1, 22050, "WAV", "PCM_32")
sfw("wav_f32_stereo.wav", sig2, 44100, "WAV", "FLOAT")
sfw("wav_f64_mono.wav", sig1, 32000, "WAV", "DOUBLE")
sfw("wav_alaw_mono.wav", sig1, 8000, "WAV", "ALAW")
sfw("wav_ulaw_stereo.wav", sig2, 8000, "WAV", "ULAW")
sfw("wav_msadpcm_mono.wav", sigl, 8000, "WAV", "MS_ADPCM")
sfw("wav_msadpcm_stereo.wav", sigl2, 22050, "WAV", "MS_ADPCM")
sfw("wav_ima_mono.wav", sigl, 8000, "WAV", "IMA_ADPCM")
sfw("wav_ima_stereo.wav", sigl2, 22050, "WAV", "IMA_ADPCM")
sfw("wav_ext_s24_3ch.wav", signal(300, 3, 5), 48000, "WAVEX", "PCM_24")
sfw("wav_rf64_s16.wav", sig2, 44100, "RF64", "PCM_16")
sfw("wav_w64_s16.w64", sig2, 44100, "W64", "PCM_16")
sfw("wav_w64_f32.w64", sig1, 48000, "W64", "FLOAT")
sfw("wav_rifx_s16.wav", sig2, 44100, "WAV", "PCM_16", endian="BIG")
sfw("wav_rifx_s24.wav", sig1, 44100, "WAV", "PCM_24", endian="BIG")
sfw("wav_aiff_s16.aiff", sig2, 44100, "AIFF", "PCM_16")
sfw("wav_aiff_s8.aiff", sig1, 22050, "AIFF", "PCM_S8")
sfw("wav_aiff_s24.aiff", sig2, 48000, "AIFF", "PCM_24")
sfw("wav_aiff_s32.aiff", sig1, 44100, "AIFF", "PCM_32")
sfw("wav_aifc_f32.aifc", sig2, 44100, "AIFF", "FLOAT")
sfw("wav_aifc_f64.aifc", sig1, 44100, "AIFF", "DOUBLE")
sfw("wav_aifc_alaw.aifc", sig1, 8000, "AIFF", "ALAW")
sfw("wav_aifc_ulaw.aifc", sig1, 8000, "AIFF", "ULAW")
sfw("wav_aifc_sowt.aifc", sig2, 44100, "AIFF", "PCM_16", endian="LITTLE")
sfw("wav_aifc_ima4.aifc", sigl, 8000, "AIFF", "IMA_ADPCM")  # dr_wav rejects ima4

# ---------------------------------------------------------------------------------
# Hand-built files


def fmt_chunk(tag, ch, rate, bits, block=None, extra=b""):
    if block is None:
        block = ch * ((bits + 7) // 8)
    body = struct.pack("<HHIIHH", tag, ch, rate, rate * block, block, bits) + extra
    return b"fmt " + struct.pack("<I", len(body)) + body


def chunk(cid, body):
    pad = b"\0" if len(body) & 1 else b""
    return cid + struct.pack("<I", len(body)) + body + pad


def riff(chunks, riff_size=None):
    body = b"WAVE" + b"".join(chunks)
    if riff_size is None:
        riff_size = len(body)
    return b"RIFF" + struct.pack("<I", riff_size) + body


pcm16 = (sig1[:, 0] * 32767).astype("<i2").tobytes()

# An odd-sized chunk (needs a pad byte) and a `fact` chunk before the data.
open(path("wav_oddchunk.wav"), "wb").write(
    riff([fmt_chunk(1, 1, 16000, 16), chunk(b"junk", b"abc"), chunk(b"fact", struct.pack("<I", 7)), chunk(b"data", pcm16)])
)
# A streaming header: every size is 0xFFFFFFFF, the data runs to the end of the file.
open(path("wav_streaming.wav"), "wb").write(
    b"RIFF" + struct.pack("<I", 0xFFFFFFFF) + b"WAVE" + fmt_chunk(1, 1, 16000, 16) + b"data" + struct.pack("<I", 0xFFFFFFFF) + pcm16
)
# The data chunk claims more than the file holds (a truncated download).
open(path("wav_oversize.wav"), "wb").write(
    riff([fmt_chunk(1, 1, 16000, 16), b"data" + struct.pack("<I", 100000) + pcm16[:500]])
)
# Cut in the middle of a stereo frame: the partial frame is dropped.
st16 = (sig2 * 32767).astype("<i2").tobytes()
open(path("wav_midframe.wav"), "wb").write(
    riff([fmt_chunk(1, 2, 16000, 16), b"data" + struct.pack("<I", len(st16)) + st16[: 4 * 100 + 3]])
)
# 12-bit PCM in 16-bit containers (bitsPerSample 12, blockAlign 2): no native format, so f32.
open(path("wav_pcm12.wav"), "wb").write(
    riff([fmt_chunk(1, 1, 16000, 12, block=2), chunk(b"data", pcm16)])
)
# 40-bit (5-byte) PCM: dr_wav's wide-sample path.
rng = np.random.default_rng(9)
wide = b"".join(struct.pack("<q", int(v))[:5] for v in rng.integers(-(2**39), 2**39, 120))
open(path("wav_pcm40.wav"), "wb").write(riff([fmt_chunk(1, 1, 16000, 40, block=5), chunk(b"data", wide)]))
# An unknown format tag (MP3-in-WAV, 0x55): opens, reads nothing.
open(path("wav_unknown_tag.wav"), "wb").write(riff([fmt_chunk(0x55, 2, 44100, 0 + 16), chunk(b"data", b"\0" * 64)]))
# Not a WAV at all.
open(path("wav_garbage.bin"), "wb").write(b"RIFF" + struct.pack("<I", 100) + b"AVI " + b"\0" * 100)
# No data chunk.
open(path("wav_nodata.wav"), "wb").write(riff([fmt_chunk(1, 1, 16000, 16)]))
# Zero channels.
open(path("wav_zero_channels.wav"), "wb").write(riff([fmt_chunk(1, 0, 16000, 16), chunk(b"data", pcm16)]))

# ---------------------------------------------------------------------------------
# Expected output from the real miniaudio

CONVERT_ALL = ("f32", "s16", "s32")
add("wav_u8_mono.wav", CONVERT_ALL)
add("wav_s16_stereo.wav", CONVERT_ALL)
add("wav_s24_stereo.wav", CONVERT_ALL)
add("wav_s32_mono.wav", CONVERT_ALL)
add("wav_f32_stereo.wav", CONVERT_ALL)
add("wav_f64_mono.wav", CONVERT_ALL)
add("wav_alaw_mono.wav", CONVERT_ALL)
add("wav_ulaw_stereo.wav", CONVERT_ALL)
add("wav_msadpcm_mono.wav", CONVERT_ALL)
add("wav_msadpcm_stereo.wav", ("s16",))
add("wav_ima_mono.wav", CONVERT_ALL)
add("wav_ima_stereo.wav", ("s16",))
add("wav_ext_s24_3ch.wav", ("f32",))
add("wav_rf64_s16.wav")
add("wav_w64_s16.w64")
add("wav_w64_f32.w64", ("s16",))
add("wav_rifx_s16.wav", ("f32",))
add("wav_rifx_s24.wav")
add("wav_aiff_s16.aiff", ("f32",))
add("wav_aiff_s8.aiff", ("s16",))
add("wav_aiff_s24.aiff")
add("wav_aiff_s32.aiff")
add("wav_aifc_f32.aifc")
add("wav_aifc_f64.aifc", ("s16",))
add("wav_aifc_alaw.aifc", ("s16",))
add("wav_aifc_ulaw.aifc")
add("wav_aifc_sowt.aifc", ("s16",))
add("wav_aifc_ima4.aifc")
add("wav_oddchunk.wav")
add("wav_streaming.wav")
add("wav_oversize.wav")
add("wav_midframe.wav")
add("wav_pcm12.wav", ("s16",))
add("wav_pcm40.wav", ("s16", "s32"))
add("wav_unknown_tag.wav")
add("wav_garbage.bin")
add("wav_nodata.wav")
add("wav_zero_channels.wav")

# ---------------------------------------------------------------------------------
# Cross-check the plain PCM files against soundfile

CHECKS = {
    "wav_s16_stereo.wav": ("int16", "<i2"),
    "wav_s24_stereo.wav": ("int32", None),
    "wav_s32_mono.wav": ("int32", "<i4"),
    "wav_f32_stereo.wav": ("float32", "<f4"),
    "wav_rf64_s16.wav": ("int16", "<i2"),
    "wav_w64_s16.w64": ("int16", "<i2"),
    "wav_rifx_s16.wav": ("int16", "<i2"),
    "wav_aiff_s16.aiff": ("int16", "<i2"),
    "wav_aifc_f32.aifc": ("float32", "<f4"),
}
for name, (dtype, le) in CHECKS.items():
    data, _ = sf.read(path(name), dtype=dtype, always_2d=True)
    raw = open(path(name + ".raw"), "rb").read()
    if le is None:  # 24-bit: miniaudio's native s24 is 3 bytes, libsndfile gives s32 << 8
        mine = np.frombuffer(raw, dtype=np.uint8).reshape(-1, 3)
        v = (mine[:, 0].astype(np.int32) << 8) | (mine[:, 1].astype(np.int32) << 16) | (mine[:, 2].astype(np.int32) << 24)
        assert np.array_equal(v.reshape(data.shape), data), name
    else:
        mine = np.frombuffer(raw, dtype=le).reshape(data.shape)
        assert np.array_equal(mine, data), name

with open(path("wav_cases.txt"), "w") as f:
    for name, info, got in cases:
        if info is None:
            f.write(f"{name} FAIL\n")
        else:
            f.write(
                f"{name} format={info['format']} channels={info['channels']} rate={info['rate']} "
                f"length={info['length']} frames={info['frames']} conv={','.join(got) or '-'}\n"
            )
print(open(path("wav_cases.txt")).read())
