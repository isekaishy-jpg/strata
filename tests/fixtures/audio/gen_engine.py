#!/usr/bin/env python3
"""Regenerates the reference data for tests/audio_engine.str.

Every expected value comes from the real miniaudio 0.11.26 engine, built from miniaudio.h with MSVC
(run from a "x64 Native Tools" prompt, with miniaudio.h in the include path):

    cl /nologo /O1 /fp:precise /DMA_NO_SSE2 /I<dir of miniaudio.h> /Fe:refengine.exe refengine.c

/DMA_NO_SSE2 makes miniaudio's vector normalisation use 1/sqrt (as the Strata port does) instead of the
rsqrtss estimate of the default x64 build.

This script writes the WAV files and the scenario scripts (eng_<name>.txt, the language is described in
refengine.c), runs refengine.exe over each one from the repository root (the scripts name files relative
to it) and keeps what it produced:

    eng_<name>.f32   every sample the engine rendered, little-endian float32
    eng_<name>.i64   the integers the script recorded (frames read per block, engine time, query results;
                     floats as their 32-bit pattern)

tests/audio_engine.str runs the same scripts with the Strata port and compares both files bit for bit.
Nothing here depends on the port.

usage (from the repository root):
    python tests/fixtures/audio/gen_engine.py --refengine path/to/refengine.exe [--only name,name]
"""
import argparse
import math
import os
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
FX = "tests/fixtures/audio/"

# --------------------------------------------------------------------------- sound flags
STREAM, DECODE, ASYNC, WAIT_INIT = 1, 2, 4, 8
NO_DEFAULT_ATTACHMENT, NO_PITCH, NO_SPAT = 0x1000, 0x2000, 0x4000


def F(x):
    """The 32-bit pattern of a float, as the script language writes it."""
    return "0x%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def lcg(n, ch):
    return ((n * 7919 + ch * 104729 + 12345) * 2654435761 >> 7) % 2001 - 1000


def write_wav(path, fmt_tag, bits, channels, rate, data):
    block = channels * bits // 8
    fmt = struct.pack("<HHIIHH", fmt_tag, channels, rate, rate * block, block, bits)
    body = b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(data)) + data
    open(path, "wb").write(b"RIFF" + struct.pack("<I", 4 + len(body)) + b"WAVE" + body)


def make_s16(path, channels, rate, frames, base_hz):
    out = bytearray()
    for n in range(frames):
        for ch in range(channels):
            v = int(9000 * math.sin(2 * math.pi * (base_hz + 130 * ch) * n / rate)) + lcg(n, ch)
            out += struct.pack("<h", max(-32768, min(32767, v)))
    write_wav(path, 1, 16, channels, rate, bytes(out))


def make_files():
    # Stereo 44.1 kHz: resampled to the engine's 48 kHz by the resource manager.
    make_s16(os.path.join(HERE, "eng_st44.wav"), 2, 44100, 15435, 330)
    # Mono 22.05 kHz.
    make_s16(os.path.join(HERE, "eng_m22.wav"), 1, 22050, 6615, 440)
    # Stereo already at 48 kHz.
    make_s16(os.path.join(HERE, "eng_s48.wav"), 2, 48000, 14400, 250)
    # Six channels at 48 kHz.
    make_s16(os.path.join(HERE, "eng_6ch.wav"), 6, 48000, 9600, 200)


ST = FX + "eng_st44.wav"
M22 = FX + "eng_m22.wav"
S48 = FX + "eng_s48.wav"
C6 = FX + "eng_6ch.wav"

SCENARIOS = {}


def scenario(name):
    def deco(fn):
        SCENARIOS[name] = fn
        return fn
    return deco


def blocks(total, size):
    """`render` line pieces covering `total` frames in blocks of `size`."""
    out = []
    left = total
    while left > 0:
        n = min(size, left)
        out.append(str(n))
        left -= n
    return out


def render(total, size):
    lines = []
    b = blocks(total, size)
    # Sixteen words at most per line.
    for i in range(0, len(b), 12):
        lines.append("render " + " ".join(b[i:i + 12]))
    return lines


ENG = "engine ch=2 rate=48000"


# --------------------------------------------------------------------------- playing files
def file_scenario(name, path, flags, extra="", restart=True):
    """Play a file to its end. With `restart`, start it again afterwards. A sound that is decoded on
    the fly through a decoder that resamples (an encoded load of a file whose rate differs from the
    engine's) is not restarted: miniaudio's ma_biquad_clear_cache clears only channel 0, so after a
    seek the other channels keep the low-pass filter state of the end of the file, which the port does
    not reproduce (see kit/audio/filter.str)."""
    @scenario(name)
    def _():
        out = [
            ENG + extra,
            "sound 0 file=%s flags=%d" % (path, flags),
            "q format 0", "q length 0", "q playing 0", "q cursor 0",
            "start 0",
            "q playing 0",
            "render 1000 700 2399 333",
            "q cursor 0", "q stime 0", "q etime",
        ] + render(24000, 2000) + [
            "q atend 0", "q endcount 0", "q playing 0", "q cursor 0",
            "render 500",
            "q endcount 0", "q playing 0", "q stime 0",
        ]
        if restart:
            # Starting an ended sound plays it again from the start.
            out += ["start 0", "q atend 0", "q playing 0", "q cursor 0"] + render(3000, 1000) + ["q cursor 0", "q endcount 0"]
        return out


for tag, flags in (("dec", DECODE), ("enc", 0), ("str", STREAM)):
    file_scenario("file_st44_" + tag, ST, flags, restart=(tag == "dec"))
    file_scenario("file_m22_" + tag, M22, flags)
    file_scenario("file_s48_" + tag, S48, flags)
file_scenario("file_st44_dec_nospat", ST, DECODE | NO_SPAT)
file_scenario("file_m22_dec_nospat", M22, DECODE | NO_SPAT)
file_scenario("file_6ch_dec", C6, DECODE)
file_scenario("file_6ch_dec_nospat", C6, DECODE | NO_SPAT)
file_scenario("file_st44_nopitch", ST, DECODE | NO_PITCH)
file_scenario("file_s48_nopitch", S48, DECODE | NO_PITCH)
file_scenario("file_period256", ST, DECODE, " period=256")
file_scenario("file_period1000", M22, STREAM, " period=1000")


@scenario("engine_44k")
def _():
    return [
        "engine ch=2 rate=44100",
        "sound 0 file=%s flags=%d" % (ST, DECODE), "sound 1 file=%s flags=%d" % (M22, STREAM),
        "sound 2 file=%s flags=%d" % (S48, 0),
        "start 0", "start 1", "start 2",
    ] + render(18000, 1500) + ["q etime", "q erate"]


@scenario("engine_6ch")
def _():
    return [
        "engine ch=6 rate=48000",
        "sound 0 file=%s flags=%d" % (ST, DECODE), "sound 1 file=%s flags=%d" % (M22, DECODE | NO_SPAT),
        "sound 2 file=%s flags=%d" % (ST, DECODE | NO_SPAT), "sound 3 file=%s flags=%d" % (C6, DECODE),
        "pos 0 %s %s %s" % (F(2.0), F(0.0), F(-3.0)),
        "start 0", "start 1", "start 2", "start 3",
        "q echannels",
    ] + render(12000, 1500)


@scenario("engine_1ch")
def _():
    return [
        "engine ch=1 rate=48000",
        "sound 0 file=%s flags=%d" % (ST, DECODE), "sound 1 file=%s flags=%d" % (M22, DECODE | NO_SPAT),
        "start 0", "start 1",
    ] + render(9000, 1500)


# --------------------------------------------------------------------------- data sources
@scenario("buf_basic")
def _():
    return [
        ENG,
        "buf 0 ch=2 frames=5000 salt=1 rate=48000",
        "buf 1 ch=1 frames=3000 salt=2 rate=48000 flags=%d" % NO_SPAT,
        "buf 2 ch=2 frames=4000 salt=3 rate=24000",
        "buf 3 ch=6 frames=2500 salt=4 rate=48000",
        "buf 4 ch=1 frames=2500 salt=5 rate=96000",
        "q format 0", "q format 2", "q format 4", "q length 2", "q cursor 2",
        "start 0", "start 1", "start 2", "start 3", "start 4",
    ] + render(6000, 777) + ["q atend 0", "q atend 1", "q atend 2", "q atend 3", "q endcount 0", "q endcount 3",
                           "q cursor 0", "q cursor 2", "q length 4"]


@scenario("buf_mono_modes")
def _():
    # Mono expansion "average" (non-spatialized mono and stereo sounds on a six channel engine).
    return [
        "engine ch=6 rate=48000 mono=1",
        "buf 0 ch=1 frames=2000 salt=1 rate=48000 flags=%d" % NO_SPAT,
        "buf 1 ch=2 frames=2000 salt=2 rate=48000 flags=%d" % NO_SPAT,
        "start 0", "start 1",
    ] + render(2500, 500)


@scenario("buf_mono_stereoonly")
def _():
    return [
        "engine ch=6 rate=48000 mono=2",
        "buf 0 ch=1 frames=2000 salt=1 rate=48000 flags=%d" % NO_SPAT,
        "start 0",
    ] + render(2500, 500)


@scenario("buf_mono_avg2")
def _():
    return [
        "engine ch=2 rate=48000 mono=1",
        "buf 0 ch=1 frames=2000 salt=1 rate=48000 flags=%d" % NO_SPAT,
        "start 0",
    ] + render(2500, 500)


@scenario("wave_types")
def _():
    out = [ENG]
    for i, t in enumerate((0, 1, 2, 3)):
        out.append("wave %d type=%d ch=%d rate=44100 amp_m=%d freq_m=%d" % (i, t, 1 + (i % 2), 300 + 100 * i, 220000 + 110000 * i))
    out += ["start 0", "start 1", "start 2", "start 3"]
    return out + render(9000, 1000)


# --------------------------------------------------------------------------- volume, pan, pitch
@scenario("volume")
def _():
    return [
        ENG, "buf 0 ch=2 frames=30000 salt=1", "buf 1 ch=2 frames=30000 salt=2 flags=%d" % NO_SPAT,
        "q vol 0", "start 0", "start 1",
        "render 700", "vol 0 %s" % F(0.5), "vol 1 %s" % F(0.25), "q vol 0",
        "render 2000 333", "vol 0 %s" % F(2.0), "vol 1 %s" % F(0.0), "render 1500",
        "vol 0 %s" % F(0.125), "vol 1 %s" % F(1.0), "render 1500", "q vol 1",
        "evol %s" % F(0.5), "q evol", "render 1500", "egain %s" % F(-6.0), "q egain", "q evol", "render 1500",
        "evol %s" % F(-3.0), "q evol", "render 800",
    ]


@scenario("volume_smooth")
def _():
    return [
        "engine ch=2 rate=48000 gainfr=0",
        "buf 0 ch=2 frames=30000 salt=1 smooth=800",
        "buf 1 ch=1 frames=30000 salt=2 smooth=500 flags=%d" % NO_SPAT,
        "buf 2 ch=2 frames=30000 salt=3 smooth=300 flags=%d" % NO_SPAT,
        "start 0", "start 1", "start 2",
        "render 700", "vol 0 %s" % F(0.5), "vol 1 %s" % F(0.25), "vol 2 %s" % F(0.75),
        "render 2000 333", "vol 0 %s" % F(1.0), "vol 1 %s" % F(0.0), "render 1500",
        "vol 0 %s" % F(0.2), "vol 2 %s" % F(1.5), "render 1500",
    ]


@scenario("volume_smooth_default")
def _():
    return [
        "engine ch=2 rate=48000 vsmooth=600",
        "buf 0 ch=2 frames=20000 salt=1",
        "buf 1 ch=2 frames=20000 salt=2 flags=%d" % NO_SPAT,
        "start 0", "start 1", "render 500", "vol 0 %s" % F(0.5), "vol 1 %s" % F(0.5), "render 3000",
    ]


@scenario("pan")
def _():
    out = [ENG, "buf 0 ch=2 frames=40000 salt=1", "buf 1 ch=2 frames=40000 salt=2 flags=%d" % NO_SPAT,
           "buf 2 ch=1 frames=40000 salt=3", "buf 3 ch=1 frames=40000 salt=4 flags=%d" % NO_SPAT,
           "start 0", "start 1", "start 2", "start 3", "q pan 0", "q panmode 0"]
    for mode in (0, 1):
        for p in (-1.0, -0.5, 0.0, 0.3, 1.0, 2.0):
            out += ["panmode 0 %d" % mode, "panmode 1 %d" % mode, "panmode 2 %d" % mode, "panmode 3 %d" % mode,
                    "pan 0 %s" % F(p), "pan 1 %s" % F(p), "pan 2 %s" % F(p), "pan 3 %s" % F(p),
                    "q pan 0", "q panmode 2", "render 1300"]
    return out


@scenario("pan_6ch")
def _():
    return [
        "engine ch=6 rate=48000", "buf 0 ch=2 frames=5000 salt=1 flags=%d" % NO_SPAT, "start 0",
        "pan 0 %s" % F(0.5), "render 2000", "panmode 0 1", "render 2000",
    ]


@scenario("pitch")
def _():
    out = [ENG, "buf 0 ch=2 frames=60000 salt=1 rate=48000", "buf 1 ch=1 frames=60000 salt=2 rate=44100",
           "buf 2 ch=2 frames=60000 salt=3 flags=%d" % NO_SPAT, "q pitch 0", "start 0", "start 1", "start 2"]
    for p in (1.0, 0.5, 2.0, 1.37, 0.77, 3.5, 1.0, 0.25):
        out += ["pitch 0 %s" % F(p), "pitch 1 %s" % F(p * 0.9), "pitch 2 %s" % F(p), "q pitch 0", "render 1500 777"]
    out += ["pitch 0 %s" % F(0.0), "q pitch 0", "pitch 0 %s" % F(-1.0), "q pitch 0", "render 500"]
    return out


@scenario("pitch_file")
def _():
    out = [ENG, "sound 0 file=%s flags=%d" % (ST, DECODE), "sound 1 file=%s flags=%d" % (M22, STREAM), "start 0", "start 1"]
    for p in (1.5, 0.6, 1.0, 2.2):
        out += ["pitch 0 %s" % F(p), "pitch 1 %s" % F(p), "render 2000"]
    return out


@scenario("pitch_period")
def _():
    out = ["engine ch=2 rate=48000 period=300", "buf 0 ch=2 frames=60000 salt=1 rate=44100", "start 0"]
    for p in (1.0, 0.5, 2.0, 1.37):
        out += ["pitch 0 %s" % F(p), "render 1500 777 100"]
    return out


# --------------------------------------------------------------------------- looping, ranges, seeking
@scenario("looping")
def _():
    return [
        ENG, "buf 0 ch=2 frames=1500 salt=1 loop=1", "buf 1 ch=2 frames=1500 salt=2", "buf 2 ch=1 frames=900 salt=3 flags=%d loop=1" % NO_SPAT,
        "q loop 0", "q loop 1", "start 0", "start 1", "start 2",
        "render 2000 1000", "q loop 0", "q atend 0", "q atend 1", "loop 1 1", "q loop 1",
        "render 1500", "q cursor 0", "q cursor 1", "loop 0 0", "q loop 0", "render 2000 1000",
        "q atend 0", "q atend 2", "q endcount 0", "q endcount 2",
    ]


@scenario("loop_points")
def _():
    return [
        ENG,
        "buf 0 ch=2 frames=3000 salt=1 loop=1 lb=500 le=1500",
        "buf 1 ch=2 frames=3000 salt=2 loop=1 rb=400 re=2400 lb=100 le=900",
        "buf 2 ch=1 frames=3000 salt=3 rb=1000 re=2000",
        "q length 0", "q length 1", "q length 2", "q cursor 1",
        "start 0", "start 1", "start 2",
    ] + render(9000, 1100) + ["q cursor 0", "q cursor 1", "q atend 2", "q endcount 2"]


@scenario("loop_file")
def _():
    return [
        ENG, "sound 0 file=%s flags=%d loop=1" % (S48, DECODE), "sound 1 file=%s flags=%d loop=1" % (M22, STREAM),
        "sound 2 file=%s flags=%d rb=2000 re=9000 lb=1000 le=5000 loop=1" % (ST, DECODE),
        "q loop 0", "q loop 1", "start 0", "start 1", "start 2",
    ] + render(36000, 1500) + ["q loop 0", "q cursor 0", "q cursor 2", "q length 2", "q atend 0"]


@scenario("seek")
def _():
    return [
        ENG, "buf 0 ch=2 frames=8000 salt=1", "buf 1 ch=1 frames=8000 salt=2 rate=24000", "start 0", "start 1",
        "render 1000", "q cursor 0", "seek 0 3000", "q cursor 0", "q cursor_s 0", "q length_s 0", "render 500", "q cursor 0", "q stime 0",
        "seek 0 100", "seek 0 5000", "q cursor 0", "render 777", "q cursor 0",
        "seeksec 1 %s" % F(0.1), "q cursor 1", "render 600", "q cursor 1", "q cursor_s 1",
        "seek 0 0", "render 100",
        "seek 0 7900", "render 400", "q atend 0", "render 400", "q atend 0", "q playing 0",
        "seek 0 10", "start 0", "render 300", "q cursor 0", "q atend 0", "q stime 0",
    ]


@scenario("seek_file")
def _():
    return [
        # A stream is not seeked while the audio thread runs: the seek is a job on another thread and
        # the audio thread would race it (miniaudio and the port both answer "busy" until it is done).
        ENG, "sound 0 file=%s flags=%d" % (ST, DECODE), "sound 1 file=%s flags=%d" % (M22, DECODE), "sound 2 file=%s flags=0" % S48,
        "start 0", "start 1", "start 2", "render 1000", "seek 0 9000", "seek 1 2000", "seek 2 7000",
        "render 1000", "q cursor 0", "q cursor 1", "q cursor 2", "render 2000 500", "seeksec 0 %s" % F(0.05),
        "render 800", "q cursor 0", "seeksec 2 %s" % F(0.1), "render 800", "q cursor 2",
    ]


@scenario("at_end")
def _():
    return [
        ENG, "buf 0 ch=2 frames=700 salt=1", "buf 1 ch=2 frames=1400 salt=2", "start 0", "start 1",
        "q playing 0", "render 500", "q atend 0", "render 500", "q atend 0", "q playing 0", "q endcount 0",
        "render 100", "q atend 0", "q playing 0", "q endcount 0", "q stime 0", "render 600", "q endcount 0", "q endcount 1", "q playing 1",
        "start 0", "q atend 0", "render 800", "q endcount 0", "render 100", "q endcount 0", "q playing 0",
        "stop 1", "q playing 1", "start 1", "render 300", "q cursor 1",
    ]


# --------------------------------------------------------------------------- start, stop, fades
@scenario("start_stop")
def _():
    return [
        ENG, "buf 0 ch=2 frames=50000 salt=1", "buf 1 ch=2 frames=50000 salt=2 flags=%d" % NO_SPAT, "buf 2 ch=1 frames=50000 salt=3",
        "q playing 0", "starttime 0 3000", "starttime_ms 1 100", "start 0", "start 1", "q playing 0", "start 2",
        "render 1000", "q playing 0", "q playing 1", "render 2500", "q playing 0", "q playing 1", "render 2000 2000", "q playing 1",
        "stoptime 0 14000", "stoptime_ms 1 400", "stoptime 2 12345", "render 2000 2000 2000", "q playing 0", "q etime",
        "render 2000 2000", "q playing 0", "q playing 1", "q playing 2", "q stime 0", "q stime 1", "q stime_ms 0",
        "reset_stop 0", "reset_start 0", "start 0", "q playing 0", "render 1500", "q playing 0", "q stime 0",
        "stop 0", "q playing 0", "render 800", "start 0", "render 800",
    ]


@scenario("stop_fade")
def _():
    return [
        ENG, "buf 0 ch=2 frames=50000 salt=1", "buf 1 ch=2 frames=50000 salt=2 flags=%d" % NO_SPAT, "buf 2 ch=1 frames=50000 salt=3",
        "start 0", "start 1", "start 2", "render 2000",
        "stopfade 0 3000", "stopfade_ms 1 40", "stopfadetime 2 9000 1500", "q playing 0",
        "render 1000 1000 1000", "q fadevol 0", "q playing 0", "render 1000 1000 1000", "q playing 0", "q playing 1", "q playing 2", "q fadevol 0",
        "q fadevol 2", "render 2000",
        # Restart after a fade stop: reset the stop time and the fade first.
        "reset_stopfade 0", "q fadevol 0", "start 0", "render 1000", "q playing 0", "q fadevol 0", "render 1000",
        "stopfadetime_ms 0 600 20", "render 3000", "q playing 0",
    ]


@scenario("fades")
def _():
    return [
        ENG, "buf 0 ch=2 frames=60000 salt=1", "buf 1 ch=2 frames=60000 salt=2 flags=%d" % NO_SPAT, "buf 2 ch=1 frames=60000 salt=3",
        "start 0", "start 1", "start 2", "q fadevol 0",
        "fade 0 %s %s 2000" % (F(0.0), F(1.0)), "fade_ms 1 %s %s 50" % (F(1.0), F(0.2)), "fade 2 %s %s 1000" % (F(0.5), F(0.0)),
        "render 500", "q fadevol 0", "q fadevol 1", "render 1000", "q fadevol 0", "q fadevol 1", "q fadevol 2", "render 2000", "q fadevol 0", "q fadevol 1", "q fadevol 2",
        # From the current volume.
        "fade 0 %s %s 1500" % (F(-1.0), F(0.3)), "render 700", "q fadevol 0", "fade 0 %s %s 1000" % (F(-1.0), F(1.0)), "render 400", "q fadevol 0", "render 2000", "q fadevol 0",
        # Scheduled in the future (absolute engine time).
        "fadestart 0 %s %s 1000 12000" % (F(1.0), F(0.0)), "fadestart_ms 1 %s %s 20 300" % (F(1.0), F(0.0)), "q etime", "render 1000 1000", "q fadevol 0",
        "render 2000 2000", "q fadevol 0", "q fadevol 1", "render 1000 1000 1000",
        "reset_fade 0", "render 500", "q fadevol 0",
        # Zero length: immediate.
        "fade 2 %s %s 0" % (F(0.1), F(0.9)), "render 300", "q fadevol 2",
    ]


@scenario("start_time_engine")
def _():
    # The engine's clock is set: start and stop times follow it.
    return [
        ENG, "buf 0 ch=2 frames=20000 salt=1", "buf 1 ch=2 frames=20000 salt=2", "starttime 0 100000", "stoptime 1 150000", "start 0", "start 1",
        "render 1000", "q playing 0", "q playing 1", "etime 99000", "q etime", "render 2000", "q playing 0", "q stime 0",
        "etime 149000", "render 2000", "q playing 1", "q playing 0", "etime_ms 3000", "q etime", "q etime_ms", "render 100",
    ]


# --------------------------------------------------------------------------- groups
@scenario("groups")
def _():
    return [
        ENG, "group 10 parent=-1", "group 11 parent=10", "group 12 parent=-1",
        "buf 0 ch=2 frames=40000 salt=1 group=10", "buf 1 ch=1 frames=40000 salt=2 group=11", "buf 2 ch=2 frames=40000 salt=3 group=12 flags=%d" % NO_SPAT,
        "buf 3 ch=2 frames=40000 salt=4",
        "start 0", "start 1", "start 2", "start 3", "q playing 10", "q vol 10", "q spat 10", "q spat 0", "q format 10",
        "render 1500",
        "vol 10 %s" % F(0.5), "render 1500", "vol 11 %s" % F(0.25), "vol 12 %s" % F(2.0), "render 1500",
        "pan 11 %s" % F(0.5), "render 1500", "panmode 12 1", "pan 12 %s" % F(-0.7), "render 1500",
        "pitch 10 %s" % F(1.5), "render 1500", "pitch 11 %s" % F(0.7), "render 1500",
        "stop 10", "q playing 10", "render 1000", "start 10", "render 1000",
        "fade 11 %s %s 1000" % (F(1.0), F(0.0)), "render 1500", "q fadevol 11",
        "stop 12", "render 500", "start 12", "stoptime 11 99999", "render 500",
        "uninit 1", "render 500", "uninit 11", "render 500", "uninit 10", "render 500",
    ]


@scenario("groups_timed")
def _():
    return [
        ENG, "group 10 parent=-1", "group 11 parent=10",
        "buf 0 ch=2 frames=40000 salt=1 group=10", "buf 1 ch=2 frames=40000 salt=2 group=11",
        "start 0", "start 1", "starttime 10 3000", "render 1000", "q playing 10", "render 3000", "q playing 10",
        "stoptime 11 8000", "render 2000", "render 2000", "q playing 11", "q playing 1", "q playing 10",
        "reset_stop 11", "render 1000", "stopfadetime 10 12000 1000", "render 4000", "q playing 10",
    ]


@scenario("groups_smooth")
def _():
    return [
        ENG, "group 10 parent=-1 smooth=500", "group 11 parent=10",
        "buf 0 ch=2 frames=40000 salt=1 group=10", "buf 1 ch=1 frames=40000 salt=2 group=11 smooth=400",
        "start 0", "start 1", "render 1000", "vol 10 %s" % F(0.5), "vol 11 %s" % F(0.3), "render 2000", "vol 10 %s" % F(1.0), "render 2000",
    ]


@scenario("groups_period")
def _():
    return [
        "engine ch=2 rate=48000 period=480", "group 10 parent=-1", "group 11 parent=10",
        "buf 0 ch=2 frames=40000 salt=1 group=10 rate=44100", "buf 1 ch=1 frames=40000 salt=2 group=11 rate=22050",
        "start 0", "start 1", "render 1000", "vol 10 %s" % F(0.5), "pitch 10 %s" % F(1.25), "render 2000 479 481", "pitch 11 %s" % F(0.8), "render 1500 77",
    ]


@scenario("groups_6ch")
def _():
    return [
        "engine ch=6 rate=48000", "group 10 parent=-1", "buf 0 ch=2 frames=9000 salt=1 group=10", "buf 1 ch=6 frames=9000 salt=2 group=10",
        "start 0", "start 1", "render 1500", "vol 10 %s" % F(0.5), "pan 10 %s" % F(0.5), "render 1500",
    ]


@scenario("group_sound_attach")
def _():
    # No default attachment: the sound plays only once attached by the engine's group; here
    # it never is, so the group stays silent and the sound reads nothing.
    return [
        ENG, "group 10 parent=-1 flags=%d" % NO_DEFAULT_ATTACHMENT, "buf 0 ch=2 frames=4000 salt=1 group=10", "start 0",
        "start 10", "render 1000", "q playing 0", "q cursor 0",
    ]


# --------------------------------------------------------------------------- 3D
def spatial_setup(extra_engine="", ch=1):
    return ["engine ch=2 rate=48000" + extra_engine,
            "buf 0 ch=%d frames=60000 salt=1" % ch]


@scenario("spatial_models")
def _():
    out = spatial_setup() + ["start 0", "q atten 0", "q positioning 0", "q rolloff 0", "q mingain 0", "q maxgain 0", "q mindist 0", "q maxdist 0",
                             "q pos 0", "q dir 0", "q vel 0", "q cone 0", "q doppler 0", "q dirfac 0", "q spat 0"]
    for model in (0, 1, 2, 3):
        out += ["atten 0 %d" % model, "q atten 0"]
        for (x, z) in ((0.0, -1.0), (3.0, -4.0), (-10.0, 5.0), (50.0, 0.0)):
            out += ["pos 0 %s %s %s" % (F(x), F(0.0), F(z)), "render 700"]
        out += ["rolloff 0 %s" % F(2.0), "mindist 0 %s" % F(2.0), "maxdist 0 %s" % F(30.0), "q rolloff 0", "q mindist 0", "q maxdist 0",
                "pos 0 %s %s %s" % (F(5.0), F(1.0), F(-2.0)), "render 700",
                "pos 0 %s %s %s" % (F(40.0), F(1.0), F(-2.0)), "render 700",
                "mingain 0 %s" % F(0.1), "maxgain 0 %s" % F(0.8), "q mingain 0", "q maxgain 0", "render 700",
                "pos 0 %s %s %s" % (F(0.3), F(0.0), F(-0.2)), "render 700",
                "rolloff 0 %s" % F(1.0), "mindist 0 %s" % F(1.0), "maxdist 0 %s" % F(1e30), "mingain 0 %s" % F(0.0), "maxgain 0 %s" % F(1.0)]
    return out


@scenario("spatial_stereo")
def _():
    out = ["engine ch=2 rate=48000", "buf 0 ch=2 frames=40000 salt=1", "buf 1 ch=2 frames=40000 salt=2 rate=44100", "start 0", "start 1"]
    for (x, y, z) in ((2.0, 0.0, -2.0), (-3.0, 1.0, 1.0), (0.0, 0.0, 6.0), (8.0, 8.0, 0.0), (0.0, 0.0, 0.0)):
        out += ["pos 0 %s %s %s" % (F(x), F(y), F(z)), "pos 1 %s %s %s" % (F(-x), F(y), F(-z)), "render 1200 300"]
    return out


@scenario("volume_smooth_mono")
def _():
    # One channel gainers step frame by frame in miniaudio too, so these ramps are exact.
    return [
        ENG, "buf 0 ch=1 frames=30000 salt=1 smooth=800", "buf 1 ch=1 frames=30000 salt=2 smooth=500 flags=%d" % NO_SPAT,
        "start 0", "start 1", "render 700", "vol 0 %s" % F(0.5), "vol 1 %s" % F(0.25), "render 2000 333",
        "vol 0 %s" % F(1.0), "vol 1 %s" % F(1.5), "render 1500", "vol 0 %s" % F(0.2), "render 1500",
    ]


def static_listener_setup(listeners=1):
    return ["engine ch=2 rate=48000 listeners=%d" % listeners]


@scenario("spatial_static_models")
def _():
    # Every sound has its own fixed 3D settings from before its first block, so its gains apply at
    # once with no ramp, and the mix of all of them is exact.
    out = static_listener_setup()
    n = 0
    models = (0, 1, 2, 3)
    configs = [
        (0.0, 0.0, -1.0, 1.0, 1.0, 1e30, 0.0, 1.0),
        (3.0, 0.0, -4.0, 1.0, 1.0, 1e30, 0.0, 1.0),
        (-10.0, 2.0, 5.0, 1.5, 2.0, 30.0, 0.05, 0.9),
        (50.0, 0.0, 0.0, 1.0, 0.5, 40.0, 0.0, 1.0),
        (0.3, 0.1, -0.2, 2.0, 1.0, 100.0, 0.1, 0.5),
        (7.0, -3.0, 12.0, 4.0, 3.0, 20.0, 0.0, 1.0),
    ]
    for m in models:
        for (x, y, z, mind, roll, maxd, ming, maxg) in configs:
            ch = 1 if n % 3 else 2
            out.append("buf %d ch=%d frames=3000 salt=%d rate=%d" % (n, ch, n, (48000, 44100, 48000, 24000)[n % 4]))
            out.append("atten %d %d" % (n, m))
            out.append("pos %d %s %s %s" % (n, F(x), F(y), F(z)))
            out.append("mindist %d %s" % (n, F(mind)))
            out.append("maxdist %d %s" % (n, F(maxd)))
            out.append("rolloff %d %s" % (n, F(roll)))
            out.append("mingain %d %s" % (n, F(ming)))
            out.append("maxgain %d %s" % (n, F(maxg)))
            out.append("start %d" % n)
            n += 1
    return out + render(3000, 1000)


@scenario("spatial_static_cones")
def _():
    out = static_listener_setup()
    n = 0
    cones = [(0.5, 1.5, 0.2), (0.3, 3.0, 0.0), (1.0, 1.2, 0.5), (6.283185, 6.283185, 0.0), (0.1, 0.2, 0.9)]
    dirs = [(0.0, 0.0, 1.0), (1.0, 0.0, 1.0), (1.0, 0.0, 0.0), (0.0, 0.0, -1.0), (-1.0, 0.0, 0.3), (0.0, 1.0, 0.0)]
    for (ci, (inner, outer, gain)) in enumerate(cones):
        for (di, (dx, dy, dz)) in enumerate(dirs):
            out += ["buf %d ch=1 frames=2000 salt=%d" % (n, n), "pos %d %s %s %s" % (n, F(0.0 + di * 0.5), F(0.0), F(-5.0 + ci)),
                    "cone %d %s %s %s" % (n, F(inner), F(outer), F(gain)), "dir %d %s %s %s" % (n, F(dx), F(dy), F(dz)),
                    "dirfac %d %s" % (n, F(0.5 if n % 4 == 0 else 1.0)), "start %d" % n]
            n += 1
    out += ["lcone 0 %s %s %s" % (F(0.4), F(1.4), F(0.3))]
    return out + render(2000, 700)


@scenario("spatial_static_listener")
def _():
    out = static_listener_setup()
    poses = [
        ((1.0, 0.0, 0.0), (0.0, 0.0, -1.0), (0.0, 1.0, 0.0)),
        ((0.0, 0.0, -4.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)),
        ((-2.0, 3.0, 1.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)),
        ((0.0, 0.0, 0.0), (-1.0, 0.0, -1.0), (0.0, 1.0, 0.0)),
        ((5.0, 0.0, 5.0), (0.3, -0.2, 0.9), (0.0, 1.0, 0.0)),
    ]
    # One engine can only have one listener pose: render the sounds once per pose by moving the
    # listener before the sounds are first processed, with a different set of sounds each time.
    n = 0
    block = 0
    for (lp, ld, lu) in poses:
        out += ["lpos 0 %s %s %s" % (F(lp[0]), F(lp[1]), F(lp[2])), "ldir 0 %s %s %s" % (F(ld[0]), F(ld[1]), F(ld[2])),
                "lup 0 %s %s %s" % (F(lu[0]), F(lu[1]), F(lu[2]))]
        for k in range(5):
            out += ["buf %d ch=%d frames=900 salt=%d" % (n, 1 + (k % 2), n), "pos %d %s %s %s" % (n, F(3.0 - k * 2.0), F(k * 0.5), F(-4.0 + k * 3.0)),
                    "positioning %d %d" % (n, 1 if k == 3 else 0), "dir %d %s %s %s" % (n, F(1.0), F(0.0), F(0.0)), "start %d" % n]
            n += 1
        out += ["render 900"]
    out += ["lenable 0 0", "buf %d ch=1 frames=900 salt=%d" % (n, n), "pos %d %s %s %s" % (n, F(2.0), F(0.0), F(-2.0)), "start %d" % n, "render 900"]
    return out


@scenario("spatial_gain_smooth")
def _():
    # Gain changes are smoothed over the engine's gain smoothing time.
    out = ["engine ch=2 rate=48000 gainms=20", "buf 0 ch=1 frames=40000 salt=1", "start 0"]
    for (x, z) in ((1.0, -1.0), (10.0, -1.0), (-4.0, 4.0), (0.5, 0.5)):
        out += ["pos 0 %s %s %s" % (F(x), F(0.0), F(z)), "render 700 300 100"]
    return out


@scenario("spatial_gain_smooth_frames")
def _():
    out = ["engine ch=2 rate=48000 gainfr=64", "buf 0 ch=1 frames=40000 salt=1", "start 0"]
    for (x, z) in ((1.0, -1.0), (10.0, -1.0), (-4.0, 4.0)):
        out += ["pos 0 %s %s %s" % (F(x), F(0.0), F(z)), "render 700 300 100"]
    return out


@scenario("spatial_cones")
def _():
    out = spatial_setup() + ["start 0", "pos 0 %s %s %s" % (F(0.0), F(0.0), F(-5.0))]
    for (inner, outer, gain) in ((0.5, 1.5, 0.2), (0.3, 3.0, 0.0), (1.0, 1.2, 0.5)):
        out += ["cone 0 %s %s %s" % (F(inner), F(outer), F(gain)), "q cone 0"]
        for (dx, dz) in ((0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.3)):
            out += ["dir 0 %s %s %s" % (F(dx), F(0.0), F(dz)), "q dir 0", "render 500"]
        out += ["dirfac 0 %s" % F(0.5), "q dirfac 0", "render 500", "dirfac 0 %s" % F(1.0)]
    out += ["lcone 0 %s %s %s" % (F(0.4), F(1.4), F(0.3)), "q lcone 0"]
    for (px, pz) in ((0.0, -5.0), (3.0, -3.0), (5.0, 0.0), (0.0, 5.0)):
        out += ["pos 0 %s %s %s" % (F(px), F(0.0), F(pz)), "render 500"]
    return out


@scenario("spatial_listener")
def _():
    out = spatial_setup(ch=2)[:1] + ["buf 0 ch=1 frames=60000 salt=1", "start 0", "pos 0 %s %s %s" % (F(3.0), F(1.0), F(-4.0)), "q lcount", "q lpos 0", "q ldir 0", "q lup 0", "q lvel 0", "q lcone 0", "q lenabled 0"]
    out += ["render 500"]
    for (lx, ly, lz, dx, dy, dz) in ((1.0, 0.0, 0.0, 0.0, 0.0, -1.0), (0.0, 0.0, -4.0, 1.0, 0.0, 0.0), (-2.0, 3.0, 1.0, 0.0, 1.0, 0.0), (0.0, 0.0, 0.0, -1.0, 0.0, -1.0), (5.0, 0.0, 5.0, 0.3, -0.2, 0.9)):
        out += ["lpos 0 %s %s %s" % (F(lx), F(ly), F(lz)), "ldir 0 %s %s %s" % (F(dx), F(dy), F(dz)), "q lpos 0", "q ldir 0", "render 700"]
    out += ["lup 0 %s %s %s" % (F(0.0), F(0.0), F(1.0)), "q lup 0", "render 700", "lup 0 %s %s %s" % (F(0.0), F(1.0), F(0.0)),
            "lenable 0 0", "q lenabled 0", "render 700", "lenable 0 1", "q lenabled 0", "render 700",
            "positioning 0 1", "q positioning 0", "pos 0 %s %s %s" % (F(-2.0), F(0.0), F(-3.0)), "render 700", "dir 0 %s %s %s" % (F(1.0), F(0.0), F(0.0)), "render 700",
            "q dirlis 0"]
    return out


@scenario("spatial_doppler")
def _():
    out = ["engine ch=2 rate=48000", "buf 0 ch=1 frames=80000 salt=1", "buf 1 ch=2 frames=80000 salt=2 rate=44100", "start 0", "start 1",
           "pos 0 %s %s %s" % (F(0.0), F(0.0), F(-20.0)), "pos 1 %s %s %s" % (F(10.0), F(0.0), F(-5.0)), "q doppler 0"]
    for (vz, lvz) in ((0.0, 0.0), (30.0, 0.0), (-40.0, 10.0), (0.0, -25.0), (100.0, 100.0)):
        out += ["vel 0 %s %s %s" % (F(0.0), F(0.0), F(vz)), "vel 1 %s %s %s" % (F(-vz / 2), F(0.0), F(0.0)),
                "lvel 0 %s %s %s" % (F(0.0), F(0.0), F(lvz)), "q vel 0", "q lvel 0", "render 1500 500"]
    out += ["doppler 0 %s" % F(2.0), "doppler 1 %s" % F(0.0), "q doppler 0", "vel 0 %s %s %s" % (F(0.0), F(0.0), F(30.0)), "render 1500", "pitch 0 %s" % F(1.3), "render 1500"]
    return out


@scenario("spatial_listeners2")
def _():
    out = ["engine ch=2 rate=48000 listeners=2", "buf 0 ch=1 frames=60000 salt=1", "buf 1 ch=1 frames=60000 salt=2", "start 0", "start 1",
           "q lcount", "q pinned 0", "q listener 0",
           "lpos 0 %s %s %s" % (F(-10.0), F(0.0), F(0.0)), "lpos 1 %s %s %s" % (F(10.0), F(0.0), F(0.0)),
           "pos 0 %s %s %s" % (F(8.0), F(0.0), F(0.0)), "pos 1 %s %s %s" % (F(-8.0), F(0.0), F(0.0)),
           "q closest %s %s %s" % (F(8.0), F(0.0), F(0.0)), "q closest %s %s %s" % (F(-8.0), F(0.0), F(0.0)), "q closest %s %s %s" % (F(0.0), F(0.0), F(0.0)),
           "render 1000", "pin 0 1", "q pinned 0", "q listener 0", "pin 1 0", "q pinned 1", "render 1000", "pin 0 5", "q pinned 0",
           "lenable 1 0", "q lenabled 1", "q closest %s %s %s" % (F(8.0), F(0.0), F(0.0)), "render 1000", "lenable 1 1", "ldir 1 %s %s %s" % (F(1.0), F(0.0), F(0.0)), "render 1000",
           "q lpos 1", "q lpos 5", "q ldir 7", "q lup 9", "q lvel 4", "q lenabled 8", "lpos 4 %s %s %s" % (F(1.0), F(1.0), F(1.0)), "q lcount"]
    return out


@scenario("spatial_listeners4")
def _():
    out = ["engine ch=2 rate=48000 listeners=4", "buf 0 ch=1 frames=30000 salt=1", "start 0", "q lcount"]
    for i in range(4):
        out += ["lpos %d %s %s %s" % (i, F(i * 3.0), F(0.0), F(-1.0 * i)), "pin 0 %d" % i, "q pinned 0", "render 600"]
    return out


@scenario("spatial_toggle")
def _():
    return [
        ENG, "buf 0 ch=1 frames=40000 salt=1", "buf 1 ch=2 frames=40000 salt=2 flags=%d" % NO_SPAT, "start 0", "start 1",
        "pos 0 %s %s %s" % (F(4.0), F(0.0), F(-1.0)), "pos 1 %s %s %s" % (F(4.0), F(0.0), F(-1.0)), "render 800",
        "spat 0 0", "q spat 0", "spat 1 1", "q spat 1", "render 800", "spat 0 1", "spat 1 0", "q spat 0", "render 800",
    ]


@scenario("spatial_6ch")
def _():
    out = ["engine ch=6 rate=48000", "buf 0 ch=1 frames=30000 salt=1", "buf 1 ch=2 frames=30000 salt=2", "buf 2 ch=6 frames=30000 salt=3", "start 0", "start 1", "start 2"]
    for (x, z) in ((3.0, -2.0), (-3.0, 4.0), (0.0, 7.0), (1.0, 0.0)):
        out += ["pos 0 %s %s %s" % (F(x), F(0.0), F(z)), "pos 1 %s %s %s" % (F(z), F(0.5), F(x)), "pos 2 %s %s %s" % (F(-x), F(0.0), F(-z)), "render 900"]
    return out


@scenario("spatial_group")
def _():
    # A group spatialized by request (they are not by default), with sounds in it.
    return [
        ENG, "group 10 parent=-1", "buf 0 ch=2 frames=30000 salt=1 group=10 flags=%d" % NO_SPAT, "start 0", "spat 10 1", "q spat 10",
        "pos 10 %s %s %s" % (F(6.0), F(0.0), F(-3.0)), "render 1500", "atten 10 2", "maxdist 10 %s" % F(20.0), "pos 10 %s %s %s" % (F(12.0), F(0.0), F(-3.0)), "render 1500",
        "spat 10 0", "render 800",
    ]


# --------------------------------------------------------------------------- engine
@scenario("engine_queries")
def _():
    return [
        "engine ch=2 rate=48000 listeners=3", "q echannels", "q erate", "q evol", "q egain", "q etime", "q etime_ms", "q lcount",
        "evol %s" % F(0.5), "q evol", "q egain", "egain %s" % F(-20.0), "q evol", "q egain", "evol %s" % F(0.0), "q egain",
        "etime 48000", "q etime", "q etime_ms", "etime_ms 2500", "q etime", "q etime_ms",
        "q lpos 0", "q lpos 2", "q lpos 3", "q ldir 0", "q ldir 3", "q lvel 1", "q lup 2", "q lup 3", "q lcone 0", "q lcone 4", "q lenabled 2", "q lenabled 3",
        "lpos 2 %s %s %s" % (F(1.0), F(2.0), F(3.0)), "q lpos 2", "ldir 2 %s %s %s" % (F(0.0), F(0.0), F(1.0)), "q ldir 2",
        "lvel 2 %s %s %s" % (F(4.0), F(5.0), F(6.0)), "q lvel 2", "lup 2 %s %s %s" % (F(0.0), F(0.0), F(-1.0)), "q lup 2",
        "lcone 2 %s %s %s" % (F(1.0), F(2.0), F(0.5)), "q lcone 2", "lenable 2 0", "q lenabled 2",
        "q closest %s %s %s" % (F(1.0), F(2.0), F(3.0)), "q closest %s %s %s" % (F(-1.0), F(-2.0), F(-3.0)),
        "render 100 1 2000", "q etime", "q etime_ms", "buf 0 ch=2 frames=500 salt=1", "q format 0", "q pan 0", "q panmode 0", "q pitch 0", "q vol 0", "q spat 0",
        "q atten 0", "q positioning 0", "q rolloff 0", "q mingain 0", "q maxgain 0", "q mindist 0", "q maxdist 0", "q cone 0", "q doppler 0", "q dirfac 0",
        "q pos 0", "q dir 0", "q vel 0", "q fadevol 0", "q playing 0", "q atend 0", "q loop 0", "q cursor 0", "q length 0", "q cursor_s 0", "q length_s 0",
        "q stime 0", "q stime_ms 0", "q listener 0", "q pinned 0", "q dirlis 0",
        "group 3", "q format 3", "q cursor 3", "q length 3", "q cursor_s 3", "q length_s 3", "q loop 3", "q atend 3", "q spat 3", "q playing 3", "q pinned 3",
        "loop 3 1", "q loop 3", "seek 3 5", "seeksec 3 %s" % F(0.5), "q atend 3",
    ]


@scenario("many")
def _():
    out = ["engine ch=2 rate=48000", "group 40 parent=-1", "group 41 parent=40", "group 42 parent=-1"]
    n = 0
    for i in range(24):
        ch = (1, 2, 2, 6)[i % 4]
        rate = (48000, 44100, 22050, 96000, 32000)[i % 5]
        grp = (-1, 40, 41, 42)[i % 4]
        flags = NO_SPAT if i % 3 == 0 else 0
        out.append("buf %d ch=%d frames=%d salt=%d rate=%d group=%d flags=%d" % (i, ch, 2500 + 137 * i, i, rate, grp, flags))
    for i in range(24):
        out.append("start %d" % i)
    for i in range(24):
        out.append("vol %d %s" % (i, F(0.3 + 0.03 * i)))
        out.append("pan %d %s" % (i, F(-1.0 + 2.0 * i / 23.0)))
        if i % 2 == 0:
            out.append("pitch %d %s" % (i, F(0.8 + 0.05 * i)))
        if i % 5 == 0:
            out.append("pos %d %s %s %s" % (i, F(i - 12.0), F(0.0), F(5.0 - i)))
    out += render(7000, 931) + ["vol 40 %s" % F(0.5), "pitch 41 %s" % F(1.2)] + render(2000, 700)
    for i in range(24):
        out.append("q endcount %d" % i)
    return out


@scenario("many_files")
def _():
    out = [ENG, "group 40 parent=-1"]
    files = [(ST, DECODE), (M22, STREAM), (S48, 0), (ST, STREAM), (M22, DECODE), (S48, DECODE | NO_SPAT), (C6, DECODE), (ST, 0)]
    for i, (p, f) in enumerate(files):
        out.append("sound %d file=%s flags=%d group=%d" % (i, p, f, 40 if i % 2 else -1))
    for i in range(len(files)):
        out += ["start %d" % i, "pos %d %s %s %s" % (i, F(i - 3.0), F(0.0), F(-2.0))]
    return out + render(24000, 1200) + ["vol 40 %s" % F(0.4)] + render(2400, 1200)


@scenario("period_sizes")
def _():
    return ["engine ch=2 rate=48000 period=100", "group 10 parent=-1", "buf 0 ch=2 frames=9000 salt=1 group=10 rate=44100", "buf 1 ch=1 frames=9000 salt=2 rate=48000",
            "start 0", "start 1", "render 1 2 3 99 100 101 199 200 201 1000 7 4000"]


@scenario("period_64")
def _():
    return ["engine ch=2 rate=48000 period=64", "buf 0 ch=2 frames=5000 salt=1 rate=44100", "group 10", "buf 1 ch=1 frames=5000 salt=2 group=10", "start 0", "start 1",
            "render 1 63 64 65 127 128 129 500 1000 2000"]


@scenario("period_480_stream")
def _():
    return ["engine ch=2 rate=48000 period=480", "sound 0 file=%s flags=%d" % (ST, STREAM), "sound 1 file=%s flags=%d" % (M22, DECODE), "start 0", "start 1"] + render(16000, 777)


# --------------------------------------------------------------------------- play_sound, copy
@scenario("play_sound")
def _():
    return [
        ENG, "play %s" % S48, "waitplay", "q inlined",
    ] + render(5000, 1000) + [
        "play %s" % M22, "waitplay", "q inlined",
    ] + render(5000, 1000) + [
        "group 10", "vol 10 %s" % F(0.5), "play %s group=10" % ST, "waitplay", "q inlined",
    ] + render(20000, 1000) + [
        # Everything has ended: the sounds are recycled.
        "play %s" % S48, "waitplay", "q inlined", "play %s" % M22, "waitplay", "q inlined",
    ] + render(12000, 1000) + ["q inlined"]


@scenario("copy")
def _():
    return [
        ENG, "sound 0 file=%s flags=%d" % (ST, DECODE), "sound 1 file=%s flags=%d" % (M22, 0), "group 10",
        "copy 2 from=0 flags=0", "copy 3 from=1 flags=%d group=10" % NO_PITCH,
        "start 0", "render 1500", "start 2", "start 3", "pitch 2 %s" % F(1.5), "render 2000", "seek 2 3000", "render 2000", "q cursor 0", "q cursor 2",
        "uninit 0", "render 500", "q cursor 2",
    ]


@scenario("uninit_order")
def _():
    return [
        ENG, "group 10", "group 11 parent=10", "buf 0 ch=2 frames=8000 salt=1 group=11", "buf 1 ch=2 frames=8000 salt=2 group=10",
        "buf 2 ch=2 frames=8000 salt=3", "start 0", "start 1", "start 2", "render 1000", "uninit 11", "render 1000", "q playing 0", "uninit 2", "render 500",
        "start 0", "render 500",
    ]


@scenario("initial_seek_range")
def _():
    return [
        # (A streamed sound with a range is left out: miniaudio's resource manager never delivers data
        # for one, every read answers MA_BUSY.)
        ENG, "sound 0 file=%s flags=%d seek=3000" % (ST, DECODE), "sound 1 file=%s flags=%d seek=1000 rb=500 re=6000" % (M22, DECODE),
        "sound 3 file=%s flags=%d seek=1000" % (M22, STREAM), "sound 4 file=%s flags=%d seek=700 rb=300 re=5000" % (S48, 0),
        "buf 2 ch=2 frames=9000 salt=3 seek=0 rb=1000 re=3000", "q cursor 0", "q cursor 1", "q length 1", "q cursor 2", "q length 2", "q cursor 3", "q cursor 4", "q length 4",
        "start 0", "start 1", "start 2", "start 3", "start 4",
    ] + render(18000, 1500) + ["q cursor 0", "q cursor 1", "q atend 1", "q atend 2", "q cursor 3", "q atend 4"]


@scenario("async_load")
def _():
    return [
        ENG, "sound 0 file=%s flags=%d" % (ST, DECODE | ASYNC), "sound 1 file=%s flags=%d" % (M22, ASYNC), "sound 2 file=%s flags=%d" % (S48, STREAM | ASYNC),
        "waitload 0", "waitload 1", "waitload 2", "q format 0", "q length 0", "start 0", "start 1", "start 2",
    ] + render(12000, 1500)


@scenario("start_without_load")
def _():
    # A sound started before it is loaded plays silence until it is, then plays: wait first.
    return [ENG, "sound 0 file=%s flags=%d" % (M22, ASYNC | DECODE), "waitload 0", "start 0"] + render(7000, 1000) + ["q atend 0"]


def write_script(name, lines):
    path = os.path.join(HERE, "eng_%s.txt" % name)
    with open(path, "w", newline="\n") as f:
        f.write("# generated by gen_engine.py; see refengine.c for the language\n")
        f.write("\n".join(lines) + "\n")
    return path


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--refengine", required=True, help="path to refengine.exe")
    ap.add_argument("--only", default="", help="comma separated scenario names")
    args = ap.parse_args()
    names = [n for n in args.only.split(",") if n] or list(SCENARIOS)
    bad = [n for n in names if n not in SCENARIOS]
    if bad:
        sys.exit("unknown scenario(s): " + ", ".join(bad))
    make_files()
    for name in names:
        script = write_script(name, SCENARIOS[name]())
        prefix = os.path.join(HERE, "eng_" + name)
        out = subprocess.run([args.refengine, script, prefix], capture_output=True, text=True, cwd=ROOT)
        if out.returncode != 0:
            sys.exit("refengine %s failed: %s%s" % (name, out.stdout, out.stderr))
        print(out.stdout.strip())
    # The list the test runs.
    print("scenarios:", " ".join(sorted(SCENARIOS)))


if __name__ == "__main__":
    main()
