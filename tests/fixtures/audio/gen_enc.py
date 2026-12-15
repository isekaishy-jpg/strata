"""Generate the WAV encoder fixtures for tests/audio_codecs.str.

For each case: `enc_<name>.in` (raw interleaved PCM in the format under test) and
`enc_<name>.wav` (what the real miniaudio 0.11.26 `ma_encoder` writes for it, through
refenc.exe; see refenc.c for the build line). The file must not depend on how many frames
are passed per write call, so it is produced with two chunk sizes and the results compared.
The result is also read back with soundfile as a sanity check of the input data.

Run from the repo root:  python tests/fixtures/audio/gen_enc.py [path\to\refenc.exe]
"""
import os
import subprocess
import sys

import numpy as np
import soundfile as sf

HERE = os.path.dirname(os.path.abspath(__file__))
REFENC = os.environ.get(
    "REFENC",
    r"C:\Users\Weaver\AppData\Local\Temp\claude\s\970699706117\scratchpad\ref\refenc.exe",
)
if len(sys.argv) > 1:
    REFENC = sys.argv[1]


def path(n):
    return os.path.join(HERE, n)


rng = np.random.default_rng(77)


def make(fmt, ch, frames):
    t = np.arange(frames)
    x = np.zeros((frames, ch))
    for c in range(ch):
        x[:, c] = 0.6 * np.sin(2 * np.pi * (0.021 + 0.013 * c) * t) + 0.2 * rng.uniform(-1, 1, frames)
    x = np.clip(x, -0.95, 0.95)
    if fmt == "u8":
        return (x * 127 + 128).round().astype(np.uint8).tobytes()
    if fmt == "s16":
        return (x * 32767).round().astype("<i2").tobytes()
    if fmt == "s24":
        v = (x * 8388607).round().astype("<i4")
        return b"".join(int(a).to_bytes(4, "little", signed=True)[:3] for a in v.flatten())
    if fmt == "s32":
        return (x * 2147483647).round().astype("<i4").tobytes()
    return x.astype("<f4").tobytes()


CASES = [
    # name, format, channels, rate, frames
    ("u8_odd", "u8", 1, 8000, 301),
    ("s16_stereo", "s16", 2, 44100, 250),
    ("s24_odd", "s24", 1, 48000, 101),
    ("s32_stereo", "s32", 2, 96000, 77),
    ("f32_mono", "f32", 1, 44100, 123),
    ("s16_one", "s16", 1, 22050, 1),
    ("s16_empty", "s16", 1, 22050, 0),
]
SF_SUB = {"u8": "PCM_U8", "s16": "PCM_16", "s24": "PCM_24", "s32": "PCM_32", "f32": "FLOAT"}

for name, fmt, ch, rate, frames in CASES:
    raw = make(fmt, ch, frames)
    open(path(f"enc_{name}.in"), "wb").write(raw)
    outs = []
    for chunk in (7, 100000):
        out = path(f"enc_{name}.tmp")
        r = subprocess.run([REFENC, path(f"enc_{name}.in"), out, fmt, str(ch), str(rate), str(chunk)], capture_output=True, text=True)
        assert r.returncode == 0, (name, r.stdout, r.stderr)
        outs.append(open(out, "rb").read())
        os.remove(out)
    assert outs[0] == outs[1], name
    open(path(f"enc_{name}.wav"), "wb").write(outs[0])
    if frames:
        data, sr = sf.read(path(f"enc_{name}.wav"), dtype="float64", always_2d=True)
        assert sr == rate and data.shape == (frames, ch), name
    print(name, len(raw), len(outs[0]))
