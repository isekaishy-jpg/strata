"""Makes the table of `kit.audio.space.ears` from measurements of a head.

    python -I tools/ears.py D2_HRIR_WAV/48K_24bit kit/audio/space/ears.bin [kit/tests/fixtures/audio/ears.raw]

The folder is one of York's SADIE II database (https://www.york.ac.uk/sadie-project/database.html, Apache License 2.0): a file
`azi_30,0_ele_-15,0.wav` for each direction, in degrees to the left and up, with what the left ear hears and the right. The
kit's table is of `D2`, a KEMAR head. With another folder it makes the table of another head, for `Ears.load`.

What it does:
- Only the left ear is kept; the right one is its mirror image. Heads are not quite alike on both sides, and a sound from
  straight ahead should not lean to one.
- What is alike in all directions is taken out: the loudspeaker, the microphone, and the canal of the ear, which who wears
  headphones has of his own. A sound from everywhere at once then has the colour it has without this.
- Below 100 Hz, and less and less up to 300, both ears hear all of it, whatever the direction. The room and the loudspeaker speak there, not the head.
- Each filter is brought to its shortest form, and how late it comes is kept beside it, by the phase from 300 to 1600 Hz, which
  is what one hears the side by. Only so can neighbours be mixed.
- They are laid on an octahedron that is unfolded to a square, 21 by 21 places, up in its middle and down in its corners.

The file: "EARS", then as numbers of 16 bits how many places a side has, how many points a filter has, the rate in Hz and 0;
and for each place, row by row, how late it is in 256ths of a frame and the points in 8192ths.
"""
import os
import re
import sys
import wave

import numpy as np

RATE, SIZE, SIDE, POINTS = 48000, 512, 21, 48
hz = np.fft.rfftfreq(SIZE, 1 / RATE)


def read(folder):
    at, ears = [], []
    for name in sorted(os.listdir(folder)):
        m = re.fullmatch(r"azi_([\d,]+)_ele_(-?[\d,]+)\.wav", name)
        if not m:
            continue
        with wave.open(os.path.join(folder, name)) as w:
            assert (w.getframerate(), w.getsampwidth(), w.getnchannels()) == (RATE, 3, 2), name
            b = np.frombuffer(w.readframes(w.getnframes()), np.uint8).reshape(-1, 2, 3).astype(np.int32)
        ears.append((b[:, 0, 0] | b[:, 0, 1] << 8 | b[:, 0, 2] << 16) << 8 >> 8)
        at.append([float(m[i].replace(",", ".")) for i in (1, 2)])
    return np.radians(np.array(at)), np.array(ears) / 2.0**23


def areas(up):
    """How much of the sphere each direction stands for."""
    rows, which, many = np.unique(np.round(up, 5), return_inverse=True, return_counts=True)
    edge = np.concatenate([[-np.pi / 2], (rows[1:] + rows[:-1]) / 2, [np.pi / 2]])
    much = ((np.sin(edge[1:]) - np.sin(edge[:-1])) / many)[which]
    return much / much.sum()


def smooth(power):
    """By a third of what the ear hears as one tone."""
    out = np.empty_like(power)
    for i, x in enumerate(hz):
        wide = max(24.7 * (4.37 * x / 1000 + 1) * 0.35, RATE / SIZE * 0.6)
        w = np.exp(-0.5 * ((hz - x) / wide) ** 2)
        out[:, i] = power @ w / w.sum()
    return out


def shortest(loud):
    """From the logarithm of the power to the spectrum that has the least phase."""
    c = np.fft.irfft(loud / 2, SIZE)
    w = np.zeros(SIZE)
    w[0], w[1:SIZE // 2], w[SIZE // 2] = 1, 2, 1
    return np.exp(np.fft.rfft(c * w, SIZE))


def lateness(spectrum, least):
    x = spectrum * np.conj(least)
    t = np.arange(40, 200, 0.05)
    b = (hz > 300) & (hz < 1600)
    return t[np.argmax(np.real(x[:, b] / np.abs(x[:, b]) @ np.exp(2j * np.pi * np.outer(hz[b], t / RATE))), 1)]


def places():
    """Where each place of the square is: right, up, ahead."""
    i = np.arange(SIDE) / (SIDE // 2) - 1
    u, v = np.meshgrid(i, i)
    y = 1 - abs(u) - abs(v)
    x = np.where(y < 0, (1 - abs(v)) * np.where(u >= 0, 1, -1), u)
    z = np.where(y < 0, (1 - abs(u)) * np.where(v >= 0, 1, -1), v)
    d = np.stack([x, y, z], -1).reshape(-1, 3)
    return d / np.linalg.norm(d, axis=1, keepdims=True)


def main():
    at, ear = read(sys.argv[1])
    way = np.stack([-np.sin(at[:, 0]) * np.cos(at[:, 1]), np.sin(at[:, 1]), np.cos(at[:, 0]) * np.cos(at[:, 1])], 1)
    area = areas(at[:, 1])
    spectrum = np.fft.rfft(ear, SIZE, axis=1)
    power = smooth(np.abs(spectrum) ** 2)
    power /= area @ power
    low = np.clip((np.log2(np.maximum(hz, 1)) - np.log2(100)) / (np.log2(300) - np.log2(100)), 0, 1)
    loud = np.log(power) * low
    late = lateness(spectrum, shortest(loud))

    d = places()
    off = np.degrees(np.arccos(np.clip(d @ way.T, -1, 1)))
    w = np.exp(-0.5 * (off / np.maximum(2.5, 0.7 * off.min(1, keepdims=True))) ** 2) * area
    w /= w.sum(1, keepdims=True)
    points = np.fft.irfft(shortest(w @ loud), SIZE)[:, :POINTS]
    n = POINTS // 4
    points[:, -n:] *= 0.5 + 0.5 * np.cos(np.pi * (np.arange(n) + 0.5) / n)
    # The first of all to hear anything is where time begins.
    first = (w @ late).min()
    rows = np.concatenate([np.round((w @ late - first) * 256)[:, None], np.round(points * 8192)], 1)
    assert abs(rows).max() < 32768
    with open(sys.argv[2], "wb") as f:
        f.write(b"EARS" + np.array([SIDE, POINTS, RATE, 0], "<u2").tobytes() + rows.astype("<i2").tobytes())
    print(f"{len(at)} directions to {len(d)}, {os.path.getsize(sys.argv[2])} bytes, the latest {rows[:, 0].max() / 256:.1f} frames, "
          f"the greatest point {abs(points).max():.2f}")

    if len(sys.argv) > 3:
        # For the test: 64 of the directions as they were measured. Which way; how late a tone of 750 Hz is, in frames, but for
        # what is alike in all; and how loud, in decibels, in the middle of 24 bands from 300 Hz to 15 kHz, each a third of an
        # octave wide or so.
        pick = np.random.RandomState(7).choice(len(at), 64, replace=False, p=area)
        turn = 2 * np.pi * hz[8] / RATE
        tone = late - np.angle(spectrum[:, 8] * np.exp(1j * turn * late)) / turn
        mid = 300 * 50 ** (np.arange(24) / 23)
        bands = np.exp(-0.5 * (np.log2(np.maximum(hz, 1)[None] / mid[:, None]) / 0.1) ** 2)
        bands /= bands.sum(1, keepdims=True)
        out = np.concatenate([way[pick], (tone - area @ tone)[pick, None], 10 * np.log10(np.exp(loud[pick]) @ bands.T)], 1)
        out.astype("<f4").tofile(sys.argv[3])


if __name__ == "__main__":
    main()
