"""Makes vorbis_*.ogg with libsndfile (pip install soundfile), and beside each what libsndfile reads of it: floats, woven."""
import os
import numpy as np
import soundfile as sf

here = os.path.dirname(os.path.abspath(__file__))
rng = np.random.default_rng(5)


def write(name, y, rate, quality):
    path = os.path.join(here, name + ".ogg")
    with sf.SoundFile(path, "w", rate, y.shape[1], "VORBIS", format="OGG", compression_level=quality) as f:
        f.title = "Glühwürmchen"
        for i in range(0, len(y), 2000):  # it fails on long pieces
            f.write(y[i : i + 2000])
    x, _ = sf.read(path, dtype="float32", always_2d=True)
    x.tofile(path + ".f32.raw")


def tones(n, rate, channels):
    t = np.arange(n) / rate
    y = np.stack([0.3 * np.sin(2 * np.pi * (220 + 90 * c) * t) + 0.02 * rng.normal(size=n) for c in range(channels)], 1)
    for at in range(700, n, 2300):  # strokes, so that short blocks come too
        m = min(300, n - at)
        y[at : at + m] += (rng.normal(size=(m, channels)) * 0.5) * np.exp(-np.arange(m) / 40)[:, None]
    return y.clip(-1, 1)


write("vorbis_stereo", tones(20000, 48000, 2), 48000, 0.4)
write("vorbis_mono", tones(6000, 8000, 1), 8000, 0.5)
write("vorbis_6ch", tones(5000, 48000, 6), 48000, 0.8)
