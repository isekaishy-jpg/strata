# kit.audio: the design

Worked out with the user on 2026-12-23, for a kit that is the usual way to get sound with Strata: playing,
mixing, sound in space, effects, reading and writing files, recording, voices over a network, music that
follows a game, and measuring. **Nothing here is built.** The kit as it stands is a port of miniaudio with
some parts added; "What becomes of today's kits" says where each part of it goes, and each part of `kit.dsp`,
which this kit takes in. This file lives in the kit while the work lasts. When it is done, what holds goes
into the kit's README and into the comments beside the code, and this file is retired.

Breaking changes are allowed. Anything a function promises is said in its own comment. Signatures here are drafts:
they say what there is and what it is given, and building may better them.

1. [What it is for](#what-it-is-for)
2. [The rules of the whole kit](#the-rules-of-the-whole-kit)
3. [Conventions](#conventions), [the modules](#the-modules) and [what a program pays
   for](#what-a-program-pays-for)
4. [What was measured](#what-was-measured)
5. [The ground: `block`, `units`, `param`, `resample`, `filter`](#the-ground)
6. [Sounds: `sound`, `stream`, `bank`, `vary`, `cue`](#sounds)
7. [Mixing: `mixer`, voices, buses, limits, steering, snapshots](#mixing)
8. [Sound in space: `space`](#sound-in-space)
9. [Effects: `fx`](#effects)
10. [Music that follows: `clock`, `track`](#music-that-follows)
11. [Files: `codec`](#files)
12. [The machine: `speakers`, `microphone`, `device`](#the-machine)
13. [Voices over a network: `talk`, `speech`](#voices-over-a-network)
14. [Measuring: `measure`](#measuring)
15. [What becomes of today's kits](#what-becomes-of-todays-kits)
16. [The order of the work](#the-order-of-the-work)
17. [How it is tested and timed](#how-it-is-tested-and-timed)
18. [Chosen, refused, left out](#chosen-refused-left-out)
19. [How complete it is](#how-complete-it-is)
20. [Sources](#sources)

## What it is for

| Someone who wants to | needs |
|---|---|
| play a sound | `speakers`, `sound` |
| play music from a file without reading it all | `stream` |
| have a footstep never sound twice alike | `vary` |
| have one name for what is five sounds, delays and chances | `cue` |
| have an engine sound follow its speed | `mixer/steer` |
| place sounds in a world, on speakers or headphones | `space`, `space/ears` |
| be heard in Dolby Atmos | `device/spatial` |
| have walls, rooms and distance heard | `space/rooms`, `fx/reverb` |
| lower the music while someone speaks | a bus, `fx/compressor` with a key, or `mixer/snapshot` |
| have five hundred things sound and hear the right sixty | `mixer`, which does it unasked |
| change music with the game, on the beat | `clock`, `track` |
| build a mixing desk or an effects chain | buses, `fx`, `mixer/text` |
| write a synthesizer or make sound by rule | `mixer.Source`, `tone`, `filter`, `oversample` |
| write an effect of their own | `mixer.Effect`, which the kit's own are too |
| read, write or convert files | `codec`, `sound/edit` |
| record a microphone, the machine or one program | `microphone` |
| have players talk to each other | `talk`, `codec/opus` |
| make a rhythm game | `speakers.heard`, `clock`, `measure/beat` |
| draw a sound, a spectrum or a meter | `sound/overview`, `measure` |
| bring files to one loudness | `measure/loudness`, `sound/edit` |
| render sound without a device, in a test or a tool | `mixer.render` |

A newcomer meets four modules: `speakers`, `sound`, `mixer`, `stream`.

```strata
use kit.audio.mixer
use kit.audio.sound
use kit.audio.speakers
use kit.audio.units

let out = try speakers.open(alloc, speakers.Setup {})    // the usual device, and the next one when that changes
defer out.free()
let hit = try sound.load(alloc, "hit.wav")

let v = out.mixer.play(&hit, mixer.Play {})
out.mixer.play(&hit, mixer.Play { gain: units.db(-6.0), pitch: 1.2, pan: -0.5 })
out.mixer.gain(v, 0.0, 0.3)                              // to nothing over 0.3 s
```

And a music file, a bus of its own, and a sound in the world:

```strata
let readers = try stream.Readers.new(alloc, stream.Setup {})
let song = try readers.open("song.ogg")
let music = try out.mixer.bus("music", null)
out.mixer.play_from(song, mixer.Play { bus: music, gain: units.db(-9.0) })
music.gain(units.db(-20.0), 0.5)

out.mixer.listen(space.Listener { at: camera_at, ahead: camera_ahead, up: camera_up })
out.mixer.play(&hit, mixer.Play { place: space.Place { at: [3.0, 0.0, 8.0] } })
```

## The rules of the whole kit

1. **What is shared never changes; what changes is small.** A `Sound` is made once and only read, by any
   number of voices. A voice is a place in it, a few numbers and a handle.
2. **The audio thread never waits.** `mixer.render`, and all that it calls, allocates nothing, frees nothing,
   takes no lock, reads no file and calls nothing of Windows. What needs doing elsewhere is handed over.
3. **Nothing clicks.** Every change of gain, pan, pitch, place and setting goes over a ramp. A voice that is
   stopped, taken by another, paused or moved to another place in its sound fades over 5 ms unless told
   otherwise, and one that begins at its sound's first frame begins there exactly.
4. **Everything has a time.** Whatever is started, stopped or changed can be given a moment on the mixer's
   clock, and happens on that frame, however the blocks lie.
5. **The same bits everywhere.** The same calls at the same times give the same bits, on every machine and in
   every build. Chance comes from a seed. With a device, *when* a call lands depends on the machine; rendered
   without one, nothing does.
6. **Any thread may ask, one renders.** The mixer's calls may come from any thread. Those that ask share a
   short lock among themselves which the audio thread never takes. What several calls change between `begin`
   and `go` is heard in the same block.
7. **A stale handle does nothing.** Voices are handles that know their generation. Asking something of one
   that is over is `false`, never another's voice.
8. **No callbacks into the program.** What happened (a voice is over, a marker was passed, a device was lost)
   is fetched with `event()`. What makes sound (`Source`, `Effect`) is asked on the audio thread and says in
   its comment that rule 2 holds for it.
9. **32-bit floats, one row a channel, 128 frames at a time.** Full scale is 1.0 and more is no fault inside:
   only the way out limits it.
10. **Seconds, as `f64`.** Frames are met where a file or a device is, and nowhere else. A time is turned to
    the nearest frame once, where it enters.
11. **Nothing fails without a word.** Reading, opening and building give an error that names the file, the
    byte or the setting. What a device does is a state to be read. A number that is not finite is refused
    where it enters, and the last good one stays; an effect that gives one is silenced and says so in an event.
12. **Errors of the kit are one type**, `audio.Err` in `block`, with a line of text for people.

## Conventions

| What differs | What there is |
|---|---|
| Interleaved or a row a channel | rows inside, `[]f32` interleaved at the way out and in; `block.weave` and `unweave` |
| Whole numbers or floats | a file's own come out as `f32` in −1 to 1, as `x / 2^(bits - 1)`; going back rounds and dithers |
| Gain as a factor or in decibels | a factor everywhere; `units.db(-6.0)` where it is written down |
| Pitch as a ratio, cents or a note | a ratio everywhere; `units.cents`, `units.semitones`, `units.note` |
| Order of channels | Windows' own (`left, right, centre, low, back left, back right, side left, side right`, then the four above). FLAC's, Vorbis', Opus' and AIFF's are put into it on reading, and back on writing |
| Few channels to many and many to few | `block.Fold`, a matrix. The usual one by ITU-R BS.775: centre and surrounds at −3 dB, low left out |
| Up, ahead, right- or left-handed, metres or centimetres | `mixer.Setup.axes`, one of `kit.math.axes`. Distances are in its unit; the speed of sound follows from it |
| Which way a pan goes | −1 left, 1 right, at equal power, 0 leaves the sound as it is |
| Rates | the mixer has one, 48,000 unless told; a sound keeps its own and is played at the ratio, or is changed once on loading |
| Tempo | quarter notes a minute; beats and bars from `clock` |

## The modules

A module holds the main thing of its name, and the folder beside it the detail. `=` stays close to today's
code, `~` is worked over, `+` is new. 83 modules: 3, 46 and 34.

```
block             ~ sound as it passes: 128 frames, layouts, folding, errors
units             ~ decibels, cents, notes
param             ~ values that move: Ramp, and Dial, which carries settings to the audio thread
resample          + a sound at another speed
filter            ~ the one filter, its response, splitting in bands
filter/ladder     ~ the filter of old synthesizers
oversample        ~ work at two, four or eight times the rate
delay             + a line of the past, read anywhere
tone              ~ waves and noise

sound             ~ a sound held in memory
sound/edit        ~ cut, fade, join, reverse, change rate, bring to a loudness
sound/stretch     ~ longer or shorter at the same pitch, and the other way about
sound/repair      ~ noise, clicks and hum taken out
sound/overview    + what to draw at any size
stream            ~ a sound read while it plays; loading behind the program's back
stream/pages      ~ any place of a long file at any pitch, for samplers
bank              + sounds by name, and read anew when a file changes
vary              + one of several, never quite alike
cue               + one name for several sounds, with delays, chances and rules; as text

mixer             ~ voices, buses, sends, what is heard
mixer/limit       + how many of a kind may sound
mixer/steer       + one number of the program's that moves many settings
mixer/snapshot    + a state of the whole mix, gone to and left again
mixer/window      + loud sounds that make room for themselves
mixer/text        + a mix as text
mixer/look        + what every voice and bus is doing, and why

clock             ~ beats and bars
track             + music in parts and layers that follows what happens

space             ~ places, listeners, distance, cones, Doppler, what stands between
space/ears        + two ears on headphones
space/rooms       + which room is heard, and through which door
space/field       + recordings of a whole surrounding (ambisonics)

fx/equalizer      ~ bands, and their curve to draw
fx/dynamic        ~ bands that move with the sound; sibilants
fx/sweep          ~ one filter moved by hand or by itself
fx/compressor     ~ with a key, a knee and a look ahead
fx/gate           ~ quiet is made quieter
fx/limiter        ~ nothing above a mark, also between the samples
fx/transient      ~ attacks and what follows them
fx/split          ~ bands that each have effects of their own
fx/drive          ~ distortion: tape, valve, fold, clip, crush
fx/echo           ~ echoes, by time or by beat
fx/chorus         ~ chorus, ensemble, flanger
fx/phaser         ~ moving notches
fx/reverb         + a room made by rule
fx/convolution    ~ a room, a cabinet or a body that was recorded
fx/shift          ~ ring modulation, frequency shifting
fx/pitch          ~ another pitch while it plays
fx/tremolo        + loudness or side that goes to and fro
fx/width          ~ narrower and wider
fx/body           ~ strings, tubes, plates and bars that ring along
fx/vocoder        ~ one sound speaks through another

codec             ~ what a reader and a writer are, and where bytes come from
codec/any         ~ any file, by its first bytes
codec/wav         ~ WAV, RF64, W64, AIFF
codec/adpcm       ~ IMA and Microsoft's
codec/flac        ~ reading
codec/flac_write  + writing
codec/mp3         = layers 1 to 3
codec/ogg         + the pages Vorbis and Opus lie in
codec/vorbis      + reading
codec/opus        + reading, and what fills a gap
codec/opus_write  + writing
codec/qoa         + small and quick, both ways
codec/windows     + what Windows reads: M4A, AAC, WMA
codec/tags        + titles, pictures, loops, gains

speakers          ~ a mixer that is heard
microphone        ~ recording: a microphone, the machine, one program
device            ~ what a device is and can do
device/windows    = WASAPI
device/none       = a device that is not there, for tests
device/spatial    + Atmos, DTS:X and Windows Sonic: speakers overhead, and objects

speech            + whether someone speaks
speech/echo       + the speakers taken out of the microphone
speech/noise      ~ and the room's noise
speech/level      + speech brought to one loudness
speech/arrive     + packets that come late, twice or not at all
talk              + all of these joined: from a microphone to packets, and from packets to a voice

measure/level     ~ peak, true peak, average
measure/loudness  ~ loudness as broadcasters measure it
measure/spectrum  ~ what frequencies, while it plays
measure/pitch     + which note
measure/beat      + where it strikes, and how fast
```

**It imports `std` and `kit.math`, and no other kit.** From `math`: `fourier` with its block filters and lapped
cosines, on which convolution, spectra and four codecs rest; `ease`; `axes`; `quat` for listeners. Everything
else is met at a boundary.

| What it meets | The boundary |
|---|---|
| Something that makes sound: a synthesizer, a film, a network | `mixer.Source`: fills blocks |
| Something that changes sound | `mixer.Effect` |
| A file format it does not know | `codec.Reader` and `codec.Writer`; a voice, a stream and `sound.build` take any |
| A file that is not on disk | a `[]u8`, or a `codec.Bytes`: read at a place |
| A device or way out it does not know | `mixer.render(out)`, called by whoever has the device |
| The world: walls and rooms | questions and answers, as in `kit.anim`'s `solve/foot` |
| Threads, `kit.jobs` or another | `Readers.work()`, for whoever would rather lend a thread than have one made |
| A picture, a level meter, a tool | numbers in the caller's memory |

**What is above it**: `kit.synth` makes sound, `kit.music` writes and arranges it, `kit.sfx` designs it. They
import this kit and it none of them, where today `dsp` and `synth` import each other. Writing notes to MIDI and
reading a keyboard stay in `music`. Joined with a world, an animation or a user interface they are in a
megakit, or in a line of a program.

## What a program pays for

What nothing reaches is not in the program, but a `match` keeps all its arms. So:

1. **A folder's modules import the one they are named after, never the other way.** So `mixer` holds the types that
   its calls take (`Limit`, `Effect`, `Source`), and `mixer/limit` what makes and decides; `space` says what `Ears` can
   do, and `space/ears` does it; `codec` says what a reader is, and `codec/any` knows them all. `mixer` knows no effect
   but what the caller put in, `sound` no format but what the caller asked for.
2. **`render` holds the flat path only.** Placing, ears, windows and limits hang on the mixer as functions
   that the call which needs them puts there: a program that never calls `place` has none of `space`.
3. **`sound.load` and `Readers.open` read any file, and so hold all readers.** `sound.build(alloc, &reader, ...)` takes one:
   a game that ships only QOA has only that. `codec/windows` is never reached from `load`; it is asked for.
4. **The ears' table (about 60 KB) is in a program that makes `Ears`**, and no other.
5. **Tables of the resampler are worked out when a mixer is made**, and are not in the program.

Measured by programs that are built and weighed in a test, as `kit.math`'s are: a player of one WAV, the
same with any file, with space, with ears, with a reverb; and a program that uses `measure/loudness` alone.
Today's player of one file is 330 KB and builds in 0.68 s, with every reader and the whole engine in it. The
mark is **200 KB with WAV alone, 400 KB with every reader, and 0.7 s**.

## What was measured

On 2026-12-23, an i5-9600K at 3.7 GHz, release builds, 48 kHz.

**Today's kit.** A minute of stereo, and the same through C (`libsndfile`, called from Python in blocks of
4,096, so somewhat better than shown):

| | Strata | C | size |
|---|---|---|---|
| WAV, 16 bits | 4.7 ms | 17 | 11,250 KB |
| FLAC | 145 | 68 | 4,956 |
| MP3, 160 kbit/s | 114 | 138 | 1,111 |
| IMA ADPCM | 46 | 93 | 2,824 |
| Vorbis | none | 109 | 872 |
| Opus | none | 146 | 890 |

256 voices, as microseconds a voice for a second of sound, and as a share of one core:

| Today | µs | core |
|---|---|---|
| stereo, no pitch | 66 | 1.7% |
| mono, no pitch | 373 | 9.5% |
| mono, pitched | 652 | 16.7% |
| mono, pitched, placed | 567 | 14.5% |
| the same at volume 0 | 576 | 14.7% |

A voice nobody hears costs what a loud one does. None of the inner loops works on more than one number at a
time, and a mono sound going to stereo looks its channel map up for every frame (PERFORMANCE 168).

**What the design rests on**, written as prototypes, nanoseconds a frame of one channel:

| | ns | µs a second |
|---|---|---|
| a voice mixed into two channels under a ramp, no pitch | 0.22 | 11 |
| a voice at another pitch, 4 points (cubic) | 2.6 | 126 |
| the same, 16 points of a windowed sinc, rows with their steps | 5.2 | 248 |
| two channels with the same weights | 8.4 | 404 |
| a filter with state, one voice | 4.9 | 235 |
| the same, eight voices side by side, turned there and back | 11.6 for all | 69 each |
| two ears, 64 points each | 6.3 | 303 |
| the same while turning from one direction to another | 12.0 | 578 |
| spreading a voice over 16 ambisonic channels | 1.8 | 86 |
| a reverb of sixteen lines, eight frames at a time | 34 | 1,636 |
| a room of 2 s by convolution, blocks of 256 | 135 | 6,497 |
| the same, blocks of 1,024 | 45 | 2,156 |
| QOA to 16 bits | 11.5 | 550 |

- **Blocks of 32 to 512 frames cost the same** within a tenth (5.6 to 6.6 ns for a pitched voice). So 128:
  as short as a device's shortest period, and settings move every 2.7 ms.
- **The order of the loops is worth more than anything clever.** Two ears written point by point for one
  frame took 20.5 ns; eight frames point by point take 6.3. The reverb went from 91 to 34 the same way.
- **16-bit sounds play as fast as floats** (7.2 and 7.1 ns in the first writing of the loop), in half the
  memory.

**What another pitch does to a sound.** A tone read at 1.19 times its speed, what is wrong with it below the
tone itself, and in brackets how much of the tone is lost:

| | 400 Hz | 2 kHz | 6 kHz | 12 kHz | 16 kHz | 18 kHz |
|---|---|---|---|---|---|---|
| today's engine (three semitones up) | −78 at 440 | −52 | −32 | −18 | | |
| 8 points, 128 rows | −83 | −68 | −61 | −63 (0.1) | −41 (0.9) | −29 (1.9) |
| **16 points, 128 rows** | −94 | −83 | −95 | −90 | −86 (0.1) | −83 (0.5) |
| 24 points, 128 rows | −93 | −91 | −90 | −91 | −86 | −85 |
| 32 points, 256 rows | −107 | −105 | −120 | −106 | −106 | −93 |

Sixteen points are better than sixteen bits can hold, for less than half of what today's engine takes. Read
an octave up, what lies above 12 kHz folds back at full strength unless the weights are made for it: 32 points
cut at half the band leave 16 kHz at −87 dB.

## The ground

### `block`: sound as it passes

```strata
up let FRAMES = 128
up type Block = { frames: i64, rate: i64, layout: Layout, rows: [16]^f32, silent: bool }
up fn Block.row(b: *Block, channel: i64) -> []f32
up fn Block.clear(b: *Block)
up fn Block.add(b: *Block, from: *Block, first: f32, last: f32)        // a ramp from one gain to the other
up fn Block.scale(b: *Block, first: f32, last: f32)
up fn Block.finite(b: *Block) -> bool
up type Layout = { channels: i64, mask: u32 }
up let MONO, STEREO, QUAD, FIVE_ONE, SEVEN_ONE, SEVEN_ONE_FOUR: Layout
up type Fold = { ... }
up fn Fold.usual(from: Layout, to: Layout) -> Fold
up fn Fold.of(from: Layout, to: Layout, gains: []f32) -> Fold
up fn weave(b: *Block, out: []f32)
up fn unweave(from: []f32, b: *Block)
up type Err = | NotFound | Denied | Broken(i64) | Unknown | Unsupported | NoRoom | NoDevice | DeviceLost | Busy | Refused
up fn Err.text(e: Err, out: []u8) -> str
```

- Rows lie at 32 bytes and are padded to whole eights, so every loop is eights without a tail; what is past
  `frames` is written and never read.
- `frames` is 128 or fewer: a block ends early only where the way out does. Things that begin inside a block
  begin on their frame.
- `silent` says that all rows are nought without looking. A silent block costs nothing on its way: `add` of one
  returns, and an effect whose tail is over is not called (see [`Effect`](#effects)).
- Sixteen rows hold third-order ambisonics and everything a device takes. A file may have 255 channels; it is
  folded where it enters, or read as it is through `codec`.
- `Fold` knows its shape: one to two, two to two, two to one and "the same" are loops of their own; the rest is
  a matrix. This is what PERFORMANCE 168 asks for.
- A floor for tiny numbers: where a filter's or a line's state has fallen below 1e-20 at a block's end it is
  made nought. Strata does not change the processor's rounding or flushing, so sound that dies away must not
  drift into the numbers that are slow; other kits set the processor to flush them, for the same reason.

### `units`

```strata
up fn db(x: f64) -> f32                    // -6.0 is 0.501; anything at -144 or below is 0
up fn to_db(gain: f64) -> f64
up fn cents(x: f64) -> f64
up fn semitones(x: f64) -> f64
up fn note(number: f64, a4: f64) -> f64    // 69 is a4
up fn note_of(hz: f64, a4: f64) -> f64
up type Tuning = { ... }                   // equal, just, Pythagorean, or a list; hz(degree)
```

From `synth.core`, where every kit above took them from.

### `param`: values that move

```strata
up type Ramp = { now: f32, to: f32, left: i64, ... }
up fn Ramp.go(r: *Ramp, to: f32, frames: i64, curve: ease.Ease)
up fn Ramp.next(r: *Ramp, frames: i64) -> (f32, f32)      // at the first and past the last frame of a block
up type Dial[S] = { ... }
up fn Dial.new[S](alloc: mem.Allocator, first: S) -> Dial[S]
up fn Dial.set[S](d: *Dial[S], to: S, over: f64)          // from any one thread
up fn Dial.now[S](d: *Dial[S], frames: i64) -> S          // the audio thread's, once a block
up fn between[S](a: S, b: S, t: f32) -> S
```

- `Ramp` is linear inside a block between points on its curve. Gains go by ear: from 1 to 0 over a second is
  linear in the factor; `curve` gives others, and `units.fade` one that is even in decibels.
- **`Dial` is how settings reach an effect.** Three copies of `S`: the writer fills one that nobody reads and
  swaps it in; the reader takes the newest. Neither waits, a half-written record is never seen, and what was
  overtaken is dropped. It is today's `Mail` with a type.
- `between` goes through `S` field by field, worked out by the compiler: numbers are mixed, `hz` fields by
  ratio, choices and counts change at the half. So one line moves a whole effect from one setting to another,
  and nobody writes this per effect.

### `resample`

```strata
up type Kernels = { ... }                                   // made once, read by all voices
up fn Kernels.new(alloc: mem.Allocator, points: Points) -> Kernels
up type Points = | Four | Sixteen | ThirtyTwo
up fn read(k: *Kernels, from: ^f32, at: i64, step: i64, out: []f32)       // and `read_short`, `read_two`
up type Converter = { ... }                                 // from one rate to another, block by block
up fn Converter.new(alloc: mem.Allocator, from: i64, to: i64, channels: i64, points: Points) -> Converter
up fn whole(alloc: mem.Allocator, from: []f32, rate: i64, to: i64) -> []f32
```

- A place in a sound is a whole number of frames and 32 bits of a frame, in one `i64`. A step is at most 1/2^33
  of a frame wrong, which is a frame in 50 hours.
- Weights are a windowed sinc (Kaiser), 128 rows between two frames, each row kept with its step to the next, so
  that the weights between two rows are one multiplication away.
- **Going up in pitch the weights must cut lower.** There are seven sets, at 1, 1/1.26, 1/1.6 … 1/4 of the band,
  with 16 to 64 points, and a voice takes the one for its ratio; while the ratio glides over an edge it passes
  from one set to the other over a block. More than two octaves up, a little folds back; the comment says how much.
- At a ratio of exactly 1 and a whole frame nothing is worked out: the sound is added as it is.
- `Four` is for hundreds of voices on small machines, `ThirtyTwo` for rendering. It is the mixer's setting and
  not a voice's: one decision.
- Rates in fixed ratio (44,100 to 48,000 is 147 to 160) hit rows exactly and repeat to the bit.

### `filter`

```strata
up type Shape = | LowPass | HighPass | BandPass | Notch | AllPass | Bell | LowShelf | HighShelf
up type Band = { shape: Shape = Bell, hz: f32 = 1000.0, q: f32 = 0.7071, gain: f32 = 1.0, slope: i64 = 12 }
up type Filter = { ... }                                   // one band, up to 16 channels
up fn Filter.run(f: *Filter, block: *Block, to: Band)      // moves to `to` over the block
up type Eight = { ... }                                    // the same for eight voices side by side
up fn Band.at(b: Band, hz: f64, rate: f64) -> Complex      // what it does to a tone
up type Cross = { ... }                                    // two to five bands that add up to what went in
up type OnePole, Dc, Follow                                // smoothing; the mean taken out; an envelope
```

- **One filter**: Simper's state-variable form with the trapezoid's rule. It has every shape of the "cookbook"
  biquads with the same curve, stays whole when moved every frame, and is right at low frequencies in `f32`,
  where a direct biquad at 20 Hz is not. The biquads, and the first- and second-order kinds beside them, go.
- `slope` gives 6 to 96 dB an octave as Butterworth, by several in a row.
- `Cross` is Linkwitz-Riley's fourth order with the phases of the other bands put right, so that the bands add up
  flat.
- `Follow` is the envelope behind the gate, the compressor and the transient shaper: attack, hold, release, by
  peak or by power.
- `filter/ladder` is the synthesizers' four stages with feedback, at the low, band and high outputs.

### `oversample`, `delay`, `tone`

`oversample.Up` and `Down` go to 2, 4 or 8 times the rate and back by half-band filters: short symmetrical ones
where delay may be paid, and all-pass ones (`Now`) where it may not. `delay.Line` is a ring that is read at any
place between frames, by 4 points or by an all-pass, and written a block at a time; reading eight frames at once
is allowed where the delay is eight or more. `tone.Wave` gives sine, triangle, saw, square and pulse without
folding (polynomial steps at the edges), `tone.Noise` white, pink and brown from a seed; both are `Source`s, so a
test tone is `play_from`. `synth.core` takes its own from here.

## Sounds

### `sound`: held in memory

```strata
up type Sound = {
    rate: i64, layout: block.Layout, frames: i64,
    repeat: ?Repeat, markers: []Marker, gain: f32, tags: ...
}
up type Repeat = { from: i64, to: i64, times: i64 = FOREVER, both_ways: bool = false }
up type Marker = { at: i64, name: str }
up type Hold = | AsFound | Short | Float | Small
up type Load = { hold: Hold = AsFound, rate: i64 = 0, layout: ?Layout = null, repeat: ?Repeat = null, start: f64 = 0.0, seconds: f64 = 0.0 }

up fn load(alloc: mem.Allocator, path: str) -> Sound ! Err            // any file
up fn load_as(alloc: mem.Allocator, path: str, how: Load) -> Sound ! Err
up fn build[R: codec.Reader](alloc: mem.Allocator, from: *R, how: Load) -> Sound ! Err
up fn of(alloc: mem.Allocator, rows: [][]f32, rate: i64, how: Load) -> Sound
up fn Sound.free(s: *Sound)
up fn Sound.read(s: *Sound, at: i64, out: *Block) -> i64
up fn Sound.seconds(s: *Sound) -> f64
up fn Sound.marker(s: *Sound, name: str) -> ?f64
```

- **How it is held.** `Short`: 16 bits. `Float`: 32. `Small`: QOA, a fifth of 16 bits, unpacked twenty frames at
  a time while it plays, for about 11 ns a frame more. `AsFound`: floats where the file has more than 16 bits,
  and 16 bits otherwise. Which one it is changes nothing for the caller.
- **A row a channel, with room at both ends.** 64 frames before and after hold what the resampler reaches for:
  silence, or, past a repeat's end, the frames it goes back to. So reading asks nothing at the edges, and a
  repeat is as smooth as the recording. A voice that repeats other than the sound says takes a slower way: the
  frames it needs are laid out for it a block at a time. It sounds the same.
- **Where a loop comes from**: what the file says (WAV's `smpl`, the `LOOPSTART` family in Vorbis and Opus
  comments), unless `how.repeat` says otherwise. Markers are WAV's `cue ` with its labels, and chapters of the
  comments.
- **What is quiet is known.** For every 1,024 frames the loudest is kept in a byte, so the mixer knows that a
  tail has become inaudible (see [who is heard](#who-is-heard)). 47 bytes for a second.
- `how.rate` changes the rate once, on loading, at 32 points; then playing it unpitched is the 0.22 ns way.
- A sound is freed by its owner. `mixer.forget(&s)` ends the voices that read it and returns when none does;
  `free` in a debug build stops the program if one still does.
- `FROM_REPLAYGAIN`: a file's own gain (`REPLAYGAIN_*`, Opus' `R128_*` and header) is put in `gain`, which
  `Play.gain` is multiplied with. Opus' header gain is part of the format and is always applied.

### `stream`: read while it plays

```strata
up type Setup = { threads: i64 = 1, ahead: f64 = 0.5 }
up fn Readers.new(alloc: mem.Allocator, how: Setup) -> *Readers ! Err
up fn Readers.free(r: *Readers)
up fn Readers.open(r: *Readers, path: str) -> *Stream ! Err            // one playing of one file; a mixer.Source
up fn Readers.open_from(r: *Readers, from: codec.Reader) -> *Stream ! Err
up fn Readers.load(r: *Readers, path: str, how: sound.Load) -> *Loading // behind the program's back
up fn Loading.done(l: *Loading) -> ?(*Sound ! Err)
up fn Readers.work(r: *Readers) -> bool                                 // one piece, on the caller's thread
up fn Stream.ready(s: *Stream) -> bool
up fn Stream.late(s: *Stream) -> i64
```

- A `Stream` is one playing: a reader of its own and a ring of `ahead` seconds, at 48 kHz stereo 190 KB. Two
  voices from one file are two streams.
- The reader's thread fills the ring; the audio thread reads it and says what it took. If the disk is late the
  voice is silent for that long, keeps its time, and an event says so.
- **Loops are read ahead across the seam**, so a loop in a stream is as exact as one in memory. All readers
  give exact lengths, cut what encoders pad (LAME's, Opus' and iTunes' numbers), and seek to the frame.
- `play_from(song, Play { at: t })` starts on that frame if the ring is filled by then, which `ready` tells.
  Without `at` it starts as soon as it can.
- `seek` goes to a second ring half as long while the first still sounds, and passes over in 5 ms.
- Songs one after another without a gap: `Stream.after(next)`.
- With `threads: 0` nothing runs until the caller calls `work`: from a job, or by hand in a test, which is then
  the same every time.
- `stream/pages` is for samplers: any place of a file of gigabytes, at any pitch, by many voices. The start of
  each region is kept in memory, the rest in pages that are asked for ahead of where the voices read. It is
  today's `sample_stream` and `stream_pool`, read by `Readers`' threads instead of threads of their own.

### `bank`, `vary`, `cue`

```strata
let steps = try bank.Bank.open(alloc, "sounds/steps", readers)       // every file in the folder
let one = steps.get("stone_1")
let changed = steps.look()                                           // files that changed are read anew

let step = vary.Vary { of: steps.like("stone_*"), pitch: units.semitones(1.5), gain: units.db(2.0) }
out.mixer.play(step.next(), step.play(mixer.Play { place: here }))
```

`Bank` holds each file once under its name. `look` reads changed files again: new voices get the new sound,
those that play keep the old one until they are over, and then it is freed. For tools and for working on a game;
nothing is watched unless `look` is called.

`Vary` picks: `Shuffle` (all before one comes again, and never the same twice in a row, which is the default),
`Chance` with weights, or `Turn`. Pitch and gain are drawn within what is given, evenly in cents and decibels.
From a seed, so a replay sounds the same.

**`cue`** is one name for what someone hears as one thing:

```
cue explosion
    limit 4 oldest, 0.05 s apart
    fall blast                          # a `space.Fall` by name
    play boom_*                         # one of these, by `vary`
    play debris_* after 0.12 s gain -6 dB pitch ±2 st chance 70%
    play tail_far when distance > 40 m
    send room -8 dB
```

```strata
let boom = try cues.find("explosion")
boom.play(m, mixer.Play { place: here })            // gives a tag, by which all of it is stopped
```

Made in code or read from text, and written back. What to play when is then a designer's file, or an agent's, and
the program names it. It has no language of its own beyond these lines: no variables, no branches but `when` on
distance or on a `steer`. `kit.sfx` makes its sounds from oscillators; this one plays recordings.

### `sound/edit`, `sound/stretch`, `sound/repair`, `sound/overview`

For tools, offline. Each takes a `Sound` and gives a new one; the first is never changed.

- **`edit`**: `cut`, `join` with a crossfade, `fade`, `gain`, `reverse`, `trim` (silence at the ends, by a
  level), `fold`, `rate`, `mix` (one over another at a time), `through(effects)` (with the tail kept), `loudness(target)` (measured, then
  limited so that the true peak stays below a mark), `seam` (finds the best place for a loop near a given one,
  by likeness). An edit that is wanted again is a list of these as text, `Edits`, which is today's `dsp.edits`.
- **`stretch`**: longer or shorter by a ratio, pitch by another, or by a map of anchors ("this beat goes
  there"). `Speech` and drums by overlapping grains that are looked up by likeness (WSOLA, today's `warp`);
  `Music` by a phase vocoder that keeps the phases of neighbouring bands together and lets attacks through
  whole. `Auto` takes the second and splits attacks off. Also as a `Source`, for changing speed while it plays.
- **`repair`**: noise by a profile taken where nothing else is heard, hum with its overtones, clicks, clipped
  tops, the mean. From `recording.denoise`, with the rest new.
- **`overview`**: least, greatest and average power for 256 frames, 4,096, 65,536 and so on, so a view of any
  length draws in the time of its width. Built while loading or streaming, saved beside a file if wished.

## Mixing

```strata
up type Setup = {
    rate: i64 = 48000, layout: block.Layout = block.STEREO,
    heard: i64 = 64, playing: i64 = 1024, buses: i64 = 64,
    points: resample.Points = Sixteen, axes: axes.Axes = axes.HOME, seed: u64 = 1,
}
up fn Mixer.new(alloc: mem.Allocator, how: Setup) -> *Mixer ! Err
up fn Mixer.free(m: *Mixer)
up fn Mixer.render(m: *Mixer, out: []f32)            // interleaved, any length; the audio thread, or a tool
```

A mixer needs no device. `speakers` calls `render` from Windows' thread; a tool calls it as fast as it can; a
test calls it and looks at the numbers. All memory is taken by `new` and by `bus` and `insert`.

### Voices

```strata
up type Voice = distinct u64                         // NONE is 0
up type Play = {
    gain: f32 = 1.0, pitch: f32 = 1.0, pan: f32 = 0.0,
    bus: ?*Bus = null, place: ?space.Place = null,
    at: f64 = 0.0, from: f64 = 0.0, seconds: f64 = 0.0, fade: f64 = 0.0,
    repeat: Again = AsMade, paused: bool = false,
    key: f32 = 0.0, limit: ?*Limit = null, unheard: Unheard = Usual, tag: u64 = 0,
    object: bool = false,
}
up type Again = | AsMade | Never | Always | Times(i64)

up fn Mixer.play(m: *Mixer, s: *Sound, how: Play) -> Voice
up fn Mixer.play_from(m: *Mixer, s: Source, how: Play) -> Voice

up fn Mixer.stop(m: *Mixer, v: Voice, over: f64) -> bool
up fn Mixer.pause(m: *Mixer, v: Voice, over: f64) -> bool
up fn Mixer.resume(m: *Mixer, v: Voice, over: f64) -> bool
up fn Mixer.gain(m: *Mixer, v: Voice, to: f32, over: f64) -> bool
up fn Mixer.pitch(m: *Mixer, v: Voice, to: f32, over: f64) -> bool
up fn Mixer.pan(m: *Mixer, v: Voice, to: f32, over: f64) -> bool
up fn Mixer.place(m: *Mixer, v: Voice, at: space.Place) -> bool
up fn Mixer.muffle(m: *Mixer, v: Voice, to: space.Muffle, over: f64) -> bool
up fn Mixer.send(m: *Mixer, v: Voice, to: *Bus, gain: f32, over: f64) -> bool
up fn Mixer.seek(m: *Mixer, v: Voice, to: f64) -> bool
up fn Mixer.finish(m: *Mixer, v: Voice) -> bool      // out of its repeat, and on to the end

up fn Mixer.state(m: *Mixer, v: Voice) -> State      // Waiting, Playing, Paused, Unheard, Over
up fn Mixer.position(m: *Mixer, v: Voice) -> f64
up fn Mixer.each(m: *Mixer, tag: u64, do: Do)        // Stop(over), Pause(over), Resume(over), Gain(to, over)
up fn Mixer.forget(m: *Mixer, s: *Sound)

up fn Mixer.now(m: *Mixer) -> f64                    // seconds rendered so far
up fn Mixer.when(m: *Mixer, at: f64)                 // the calls that follow take effect then; 0 is at once
up fn Mixer.begin(m: *Mixer)
up fn Mixer.go(m: *Mixer)
up fn Mixer.event(m: *Mixer) -> ?Event
```

- **One verb, one way.** Everything that moves takes where to and over how long. `over: 0.0` is as fast as goes
  without a click, one block. There are no pairs of functions for frames and milliseconds, of which
  today's engine has nine.
- `play` gives a voice at once and it sounds in the next block. It gives `NONE` when a limit refused it or
  1,024 play already and none is less important. All calls take `NONE` and do nothing.
- `at` in the past is now. Voices given the same `at`, or played between `begin` and `go`, start on the same
  frame.
- `when(t)` puts what follows on the mixer's clock: `m.when(bar); m.stop(a, 0.0); m.play(...); m.when(0.0)`.
- **How orders travel**: a ring that the asking side writes and the audio thread empties at each block's start.
  An order that finds it full waits in the mixer's own list and goes with the next, so none is lost; `render` with
  nobody asking costs one read of a number. `go` puts a whole group out by one store.
- **Events**: `Over(voice, why)` for those that asked with `tag != 0`, `Marker(voice, index)`, `Late(voice)`,
  `NotFinite(bus, effect)`, `DeviceLost`, `DeviceBack`. Room for 1,024; that a voice is over is also in its
  state, so it is known even if nobody fetched for an hour; for the others `missed()` counts what did not fit.
- What a voice does in a block, in this order: read at its pitch; muffled, if anything stands between; gain and
  place as a ramp into its bus; the same into its sends. Filters of up to eight voices are worked side by side.

### Buses

```strata
up fn Mixer.bus(m: *Mixer, name: str, into: ?*Bus) -> *Bus ! Err      // `null` is the last one, `m.main`
up fn Mixer.find(m: *Mixer, name: str) -> ?*Bus
up fn Mixer.drop(m: *Mixer, b: *Bus)
up fn Bus.gain(b: *Bus, to: f32, over: f64)
up fn Bus.pause(b: *Bus, over: f64)        up fn Bus.resume(b: *Bus, over: f64)
up fn Bus.pitch(b: *Bus, to: f32, over: f64)                          // all that plays into it: slow motion
up fn Bus.mute(b: *Bus, on: bool)          up fn Bus.solo(b: *Bus, on: bool)
up fn Bus.insert(b: *Bus, e: Effect, at: i64) -> void ! Err           // -1 is the end
up fn Bus.remove(b: *Bus, e: Effect)
up fn Bus.send(b: *Bus, to: *Bus, gain: f32, over: f64, tap: Tap) -> void ! Err     // Before or After its gain
up fn Bus.key(b: *Bus, e: Effect, from: *Bus) -> void ! Err           // what a compressor listens to
up fn Bus.level(b: *Bus) -> Level                                     // peak and power of each channel
up fn Bus.tap(b: *Bus, into: *Ring) -> void ! Err                     // to record it, or draw it
```

- Buses are few and live as long as the mixer, so they are pointers with their own methods. A name is for text,
  tools and `find`.
- Each has one bus it goes into, any number of sends and any number of effects. **This is the whole graph.**
  What a free graph of nodes can do, this does: in parallel is two sends, in a row is a chain, a new kind of node
  is a `Source` or an `Effect`. A send or key that would go round in a ring is refused, by name.
- The order is worked out by the caller's thread when something is joined, and swapped in whole. The audio
  thread walks a list.
- **Delay is made up for.** An effect that looks ahead or works in blocks says by how many frames (`latency`), and
  everything that goes round it to the same bus is held back as long, so parallel ways stay together. `Bus.live`
  leaves a bus out of this: voices of a game's hero should not wait for the music's limiter.
- A bus that got nothing but silence, and whose effects' tails are over, is not worked.
- **An effect for one voice is a bus for one voice.** A bus without effects costs the adding of a block, a tenth of a
  microsecond, so there is no second place where effects hang. `mixer.own(v)` makes such a bus and drops it with the voice.
- `pause` stops the voices, not the sound: what they had already sent rings out in the effects.

### Who is heard

At most `heard` voices are worked out; the others are *unheard*: their place goes on for a few nanoseconds a
block, and nothing is read. Every 512 frames each voice is given a number, how loud it is just now:

    gain of the voice × its bus and those above × distance and what stands between × how loud the sound is there

and `key` in decibels is added. The loudest are heard. A voice below −80 dB is not, even if there is room.
Whoever sounds already gets 2 dB, so that two alike do not take turns. Going and coming take 5 ms.

| `Unheard` | |
|---|---|
| `Usual` | a sound that ends is stopped if it has been unheard for its rest or for a second; one that repeats goes on in silence |
| `Carry` | goes on in silence and is heard at the place where it would be |
| `Wait` | stays where it is, and goes on from there |
| `Stop` | is over |
| `Never` | is always worked out: speech, music |

This is on by itself and needs no setting: a program that plays nine sounds has nine voices heard.

### `mixer/limit`: how many of a kind

```strata
let shots = try limit.new(m, limit.Limit { most: 6, over: Oldest, gap: 0.03 })
m.play(&shot, mixer.Play { limit: shots, place: muzzle })
```

`over` says who gives way: `New` (is refused), `Oldest`, `Quietest`, `Farthest` (then oldest), `Least` (by
`key`). `gap` is the least time between two starts. `each: *Limit` holds a second one that counts by `tag`: at
most two of one character's, six in all. `lower: units.db(-2.0)` makes each one before the newest quieter,
which keeps a crowd from adding up. A voice that gives way fades over 20 ms.

### `mixer/steer`: one number moves many

```strata
let speed = try steer.new(m, "speed", steer.Range { from: 0.0, to: 60.0, up: 0.3, down: 1.0 })
speed.gain(wind_bus, [[0.0, 0.0], [20.0, 0.3], [60.0, 1.0]])
speed.pitch(engine_bus, [[0.0, 0.7], [60.0, 2.1]])
speed.dial(&sweep.dial, slow_settings, fast_settings)       // an effect, from one record to another
speed.set(car.speed)                                        // each frame: one call
```

A number the program knows (speed, health, how far the sun has set) is given once, and what it does to gains, pitches,
sends, muffling and effects is a set of curves beside the mix, not lines spread over the program. The number is
smoothed, up and down apart. Several numbers on one setting multiply. `steer.blend` passes from sound to sound along a
number at equal power: an engine recorded at five speeds. Per voice, as for ten cars, a `Steer` is made for a voice's
tag. Known as *RTPC* and as *parameters*.

### `mixer/snapshot`, `mixer/window`, `mixer/text`, `mixer/look`

**Snapshots.** A `Snapshot` is what some buses' gains, sends and effects' settings should be; what it does not
name it leaves. `s.weight(1.0, 0.8)` goes to it in 0.8 s, `s.weight(0.0, 2.0)` back. Several may hold at once:
they are laid over what was set by hand in the order of their `rank`, each by its weight, so leaving one gives
back whatever is right by then. Underwater, paused, wounded, in a dialogue: each is one, and none knows the others.

**Window.** Loud things make room: a bus with a window has a loudness that the ear is set to. It follows the
loudest voice up at once and down slowly; what lies more than its width below that is not heard, and what is
between is moved into what the speakers can give. `Play.loudness` says how loud a thing is in the world, in
decibels, as a designer thinks of it: a shot 130, a step 50. Known in games as *HDR audio*. A bus without a
window ignores it.

**Text.** A whole mix, its buses, effects, sends, keys, limits, steering and snapshots, is read from and written to text:

```
bus music
    gain -9 dB
    equalizer { low_shelf 120 Hz +2 dB; bell 3 kHz -3 dB q 1.2 }
    compressor { threshold -18 dB ratio 3 attack 10 ms release 200 ms key speech }
bus effects
    send room -12 dB
bus speech
    never_waits
bus room
    reverb { seconds 1.8 before 20 ms damp 6 kHz }
snapshot paused
    music gain -20 dB
    effects gain silent
```

Settings are read by the fields' names and units, worked out from the record's type, so a new effect can be
written this way without a line of code for it. What is wrong is told by line, with the words that would do.
`apply` on a running mixer moves to the text over a time: a designer saves, and hears it. `steer` lines and `cue`s belong to the same text. Written text is the same
every time and gives the same mix when read. A program that uses it holds every effect; one that ships a finished
mix may build it in code instead.

**Look.** `mixer/look` fills the caller's lists: every voice with its sound's name, state, bus, place, how loud
it was counted, and *why* it is not heard (`TooQuiet`, `TooMany`, `Limit`, `Paused`); every bus with its levels,
effects and what each took; how full the orders' ring is; the share of the time that a block took, now and at
most; how often the device ran dry. What a debugging view, or an agent looking for a missing sound, needs.

## Sound in space

```strata
up type Place = {
    at: [3]f32, moves: [3]f32 = [0.0; 3], ahead: [3]f32 = [0.0; 3],
    fall: ?*Fall = null, size: f32 = 0.0, shape: Shape = Ball, room: Room = Room.NONE,
    follows: bool = false,                      // `at` is as seen by the listener: a gun in the hand
}
up type Shape = | Ball | Line([3]f32) | Box(Box) | Points(*[][3]f32)
up type Listener = { at: [3]f32, moves: [3]f32 = [0.0; 3], ahead: [3]f32, up: [3]f32, gain: f32 = 1.0 }
up type Fall = {
    near: f32 = 1.0, far: f32 = 100.0, curve: Curve = Inverse,
    cone: ?Cone = null, air: f32 = 1.0, doppler: f32 = 1.0, blend: f32 = 0.0, sends: ...
}
up type Curve = | Inverse | Linear | Square | Decibels | By(*[]Point)
up type Muffle = { gain: f32 = 1.0, high: f32 = 1.0, send: f32 = 1.0 }
up fn Mixer.listen(m: *Mixer, to: Listener)             // and `listen_all([]Listener)` for a split screen
up fn Mixer.shift(m: *Mixer, by: [3]f32)                // the world's origin moved: nothing is heard of it
```

- **`Fall` is shared** by all sounds of a kind and is not copied: near (full strength up to here), far, and how
  it goes between. `Inverse` is the world's own, made to reach nothing at `far` so that a voice past it can rest;
  `By` is a curve a designer drew.
- `moves` is given, not guessed from `at`: a thing put elsewhere must not whistle. The pitch follows the parts
  of both speeds along the line between them, at the speed of sound in `axes`' unit, times `doppler`, and never
  more than an octave either way.
- **A thing with `size`** is a ball: nearer than that it is all around, and beyond it covers the angle it would.
  `blend` keeps a part of a stereo sound's own left and right. A stereo sound is placed as two, the width of
  `size` apart.
- **`shape` is for what is no ball**: a river is a `Line` through many points, a waterfall a `Box`, a crowd or a row of
  machines `Points`. How loud it is follows the nearest place on it; where it comes from is the mean of all of it, the
  near parts counting most; how wide it is, the angle it covers. So walking along a river does not make it jump, as a
  point that slides along would, and it is one voice, not twenty.
- A `Cone` is gain and brightness inside, outside and between, for what sounds ahead more than behind.
- **Air** takes highs with distance: ISO 9613-1's loss at 20 °C and half damp, made into a low-pass; `air` times
  as much, for fog and for style.
- **`Muffle`** is what stands between: gain of all, gain of the highs, and what still goes to the room.
  `space.through(0.8)` and `space.around(0.4)` give the usual ones: something shut in is muffled both ways, a
  pillar only takes the straight way.
- With several listeners a voice is heard as the one who hears it loudest does. It is not played twice.

### Speakers

Voices go to the two or three speakers next to their direction (vector panning), at equal power, on any layout to
7.1.4. The triangles are worked out once from the layout's angles; with stereo it is a pan law whose back is a
little duller than its front. A `size` is several directions at once. A voice's gains move over the block, so a
fast one passes smoothly. The low channel gets what `Bus.send` gives it: nobody's explosion goes there unasked.

### `space/ears`: headphones

```strata
let ears = try ears.Ears.new(alloc, 48000)
let out = try speakers.open(alloc, speakers.Setup { ears })        // used when the device is on someone's head
```

- **Each voice goes through two filters of 64 points and two delays**, for its direction. Measured at 6.3 ns a
  frame, 12 while it turns: 64 voices heard are 1.9% to 3.7% of a core, on top of reading them.
- **It goes into its bus as two channels like any other voice.** Compressors, reverbs and snapshots do not know.
  The other way, all voices in an ambisonic field that is turned to ears once at the end, costs 86 µs a voice
  instead of 303 and the turning to ears once, but blurs directions at the orders one can afford, and an effect on a
  bus would need sixteen channels or an ear of its own. With 64 voices heard it saves a hundredth of a core at most, so
  it is not worth it.
- The data: the KEMAR head of York's SADIE II database, Apache License 2.0, taken to minimum phase and a delay,
  thinned to some 400 directions, one ear kept and mirrored. Between directions the three nearest are mixed.
  `tools/ears.py` makes the table from the files; a caller's own table loads with `Ears.load`. The licence's text
  and the authors' names lie beside the table and in the README.
- Nearer than a metre the ears hear different distances; the gains follow, and the low end with them.
- **Never twice.** When the user has Windows Sonic, Atmos or DTS for headphones switched on, Windows turns the sound to
  ears itself. Then ours are off, and the mix goes out as [spatial sound](#atmos-and-the-like) if the program has that.
- Off with `speakers.Setup.ears = null`, which is the default, because a program should say that it wants the
  table. Windows says whether a device is headphones or a headset, and changes are followed.

### `space/rooms`

A `Room` is a bus with a reverb and a name. The program says which room a sound and the listener are in
(`Place.room`), and which doors lie between:

```strata
let hall = try rooms.add(rooms.Room { bus: hall_bus, wet: units.db(-10.0) })
rooms.door(hall, yard, rooms.Door { at: door_at, half: [1.0, 1.2, 0.2], open: 0.7 })
rooms.asks(&questions)                          // which lines the kit would like to know about
loop i in 0..questions.len { questions[i].blocked = world.hits(questions[i].from, questions[i].to) }
rooms.answer(questions)
```

- A sound in another room is heard from the door it comes through, with the way it goes added to its distance and
  dulled by how far it bends. Its own room's reverb is heard through that door too, and the listener's around.
- Standing in the doorway is a mix of both rooms by how deep one is in the door.
- **The kit asks only for voices that are heard**, a few a frame, the longest unasked first; the caller answers by
  whatever it has. An answer is gone to over 0.1 s. It has no geometry of its own and imports no physics.
- **Echoes off what is near**: with `rooms.near(6)` the kit asks where the nearest walls are, too (six lines out from the
  listener, a wall's place, its direction and how dull it is as the answer). For the loudest eight voices each wall
  gives a copy from behind it, as a mirror would show it: later by its longer way, duller, from its own side. So a wall
  is heard as one walks up to it, a narrow street sounds narrow, and it is another thing outdoors. All others get the
  reverb's own early strikes. A copy costs about what a voice does, 48 of them by the prototypes 1.5% of a core, so it
  is off unless asked for.
- `rooms.from_size(metres, walls)` gives a reverb's settings by Sabine's rule, for a first try.

### Atmos and the like

```strata
let above = try spatial.Spatial.new(alloc, spatial.Setup { objects: 16 })
let out = try speakers.open(alloc, speakers.Setup { ears, spatial: above })     // each is used when it is the right one
```

Windows has one door for Dolby Atmos, DTS:X and Windows Sonic, for a receiver on HDMI as for headphones, and the
program need not know which it is. The user chooses in Windows' settings; a program that wants to says
`speakers.kind_of()`. What goes through that door is a *bed*, speakers at fixed places, and *objects*, single sounds with
a place that whoever renders them sets on the speakers there are:

| | bed | objects beside it |
|---|---|---|
| Atmos on a receiver | 7.1.4 | 20 |
| DTS:X on a receiver | 8.1.4.4 | 32 |
| Atmos, DTS or Sonic for headphones | 8.1.4.4 | 128 (16, 32 and 112 before Windows 11 22621 was updated) |
| switched off, or plain speakers | none | 0 |

- **The bed is the mix.** The mixer works in 7.1.4, which it does anyway, with buses, effects and snapshots as always, and
  its twelve channels are the twelve of the bed. Nothing in a program changes, and height is heard.
- **Objects are for the few that should be sharp**: `mixer.Play { object: true }`, for a helicopter, a shot from the
  roof. The loudest of these go as objects while there is room, and any other plays into the bed as it would; going from
  one to the other takes 5 ms. On a receiver with more speakers than 7.1.4 an object uses them all.
- **An object is outside the mix.** It is read, muffled and given its gain, its buses' gains and its sends, so its room
  is heard; but no effect on a bus reaches it, no compressor hears it and the last limiter does not hold it. Microsoft
  says as much of its own way. That is why it is asked for by sound and never on by itself.
- The numbers change while a program runs, when another takes some or the user switches. That is followed as a change of
  the device is; the mix's layout is then built anew beside the old one and passed over to.
- Recording a mix with height is a WAV of twelve channels. **Atmos files are neither read nor written**: what is
  streamed is packed by Dolby's own encoder, under licence. Their open master form (ADM in a WAV) is a studio's matter.
- Tested by Windows Sonic, which every Windows has and any headphones will do for. Atmos itself needs a receiver, or
  Dolby's app for headphones.

### `space/field`

Recordings of a whole surrounding (ambiX, first to third order: WAV, or Opus with channel family 2) play as a
bed that stays put while the listener turns. To speakers and to ears by one matrix each. A voice is a voice; a
field is only a recording's kind.

## Effects

```strata
up type Effect = interface {
    fn prepare(rate: i64, layout: block.Layout) -> void ! Err     // may allocate; before it is heard
    fn run(b: *Block, key: ?*Block)                               // in place, 1 to 128 frames
    fn latency() -> i64
    fn tail() -> f64                                              // how long it rings after silence
    fn clear()
    fn free()
}
```

```strata
let room = try reverb.Reverb.new(alloc, reverb.Settings { seconds: 2.2, damp: 5000.0 })
try music.insert(room, -1)
room.dial.set(reverb.Settings { seconds: 0.6 }, 1.5)              // heard as a room that shrinks
```

- **Every effect is made of the same three things**: a record of settings with names and units and good defaults,
  a `Dial` of it, and `run`. The mixer sees `Effect`; the settings' type is known to whoever made it, so nothing
  is set by a number of a parameter, as `dsp.chain`'s `a`, `b` and `q` are for its 29 kinds.
- All have `mix` where a dry part makes sense, laid against a dry sound that was held back as long.
- A block of any length gives the same as the same frames in other lengths, up to how settings step. Tested.
- An effect whose settings leave the sound as it is gives back the same bits.
- `tail` lets it sleep. An effect that makes sound from nothing says `f64` infinity.
- Used without a mixer it is the same: `prepare`, then `run` on blocks of one's own.

| Module | What it does and how |
|---|---|
| `fx/equalizer` | up to 16 `filter.Band`s; `curve(hz)` for drawing; both channels, or middle and side apart. Steep and gentle, no delay |
| `fx/dynamic` | up to 4 bands whose gain follows how loud the band is, down or up. `dynamic.sibilants()` is a setting of it, where today there is an effect more |
| `fx/sweep` | one filter, moved by a slow wave, by the loudness (*wah*), by the beat or by hand; the ladder too |
| `fx/compressor` | feed-forward, worked out in decibels, a smooth and decoupled detector, soft knee, ratio to infinity, hold, look ahead 0 to 10 ms, make-up, a key with a filter of its own, channels tied or not, up as well as down |
| `fx/gate` | expander and gate, opening and closing levels apart, hold, range, key |
| `fx/limiter` | look ahead (1.5 ms unless told): the least gain needed over the time ahead, smoothed by boxes that add up to that time, so the mark is never passed; true peak found at four times the rate; slow and fast release together |
| `fx/transient` | the difference of a quick and a slow envelope raises or lowers attacks, and what follows |
| `fx/split` | `filter.Cross` into 2 to 5 bands with a chain each. Of a compressor in each it makes a multiband one |
| `fx/drive` | shapes `Soft`, `Hard`, `Tape`, `Valve`, `Diode`, `Fold`, `Crush` (bits and rate); level kept; tone. Against folding, the shape's integral is used, with 2 or 4 times the rate: Vicanek finds that together these make folding negligible, where 2 times alone takes only 6 dB off |
| `fx/echo` | one to eight taps, seconds or beats, crossing sides, a filter and a drive in the loop, ducked by what comes in; time glides as tape does, or fades |
| `fx/chorus` | one to eight voices, depth and rate, stereo; `ensemble()` and `flanger()` are settings |
| `fx/phaser` | 2 to 12 stages, feedback, stereo |
| `fx/reverb` | see below |
| `fx/convolution` | a recorded room, cabinet or horn, mono or stereo or "true stereo", cut, stretched, faded, with a time before. The first part in blocks of 128, what follows in 1,024 and 8,192, whose work is laid out evenly over the blocks between, so no block is dearer than another. Delay 128 frames, or none by working out the first 128 points directly |
| `fx/shift` | the tones moved by hertz, up on one side and down on the other if wished; ring modulation is the same without the second half |
| `fx/pitch` | a pitch by grains or by the phase vocoder of `sound/stretch`, the formants kept if wished |
| `fx/tremolo` | loudness or pan by a slow wave, free or on the beat |
| `fx/width` | middle and side, mono below a frequency, the Haas trick with a warning in its comment |
| `fx/body` | tubes, strings, plates and bars that ring at their own tones when sound strikes them: `dsp.material`. `synth` and `sfx` strike it too |
| `fx/vocoder` | 8 to 32 bands of one sound put on another, the key; sibilants let through, and freeze |

**`fx/reverb`.** Sixteen delay lines that feed each other through a matrix that keeps their power (Householder's,
with Hadamard's in front of it), four steps of short lines before them so that it starts dense and not as a
spatter, early strikes from a table by the room's size, damping of highs and lows a line, slow movement of some
lines against ringing, a time before, and width. Settings are what one hears: `seconds`, `size`, `before`,
`damp`, `low`, `spread`, `early`, `moving`, `mix`; `Settings.hall()`, `room()`, `plate()`, `cave()`, `tunnel()`
and so on are starting points in code, and what games' files say in the old I3DL2 and EFX terms has a function
that turns it into these. How long a line's sound lives follows from its length, so `seconds` is true: tested by measuring
it. `seconds: FOREVER` freezes. Going through the lines eight frames at a time took it from 91 ns a frame to 34.

## Music that follows

### `clock`

```strata
let beat = try clock.Clock.new(m, clock.Tempo { bpm: 124.0, beats: 4 })
beat.start(m.now() + 0.1)
m.play(&crash, mixer.Play { at: beat.next(clock.Bar) })
beat.tempo(140.0, 4.0)                            // over four beats
let where = beat.at(out.heard())                  // bar, beat and part of a beat that is being heard now
```

Ticks are whole numbers and the frame of each is exact however long it runs, which today's clock has and
keeps. Tempo may change, at once or gradually, and beats in a bar may; `next(Beat | Bar | Bars(n) | Ticks(n))`,
`frame_of`, `beat_of`. It moves with the mixer, stops when told, and can follow a song's own list of beats, which
`measure/beat` writes. Effects that go by the beat are given one.

### `track`: music in parts and layers

Recorded music that follows a game, in the two ways composers write it: one part after another, and layers over each
other.

```strata
var t = try track.Track.new(alloc, m, readers, music_bus)
let calm  = try t.part("calm.ogg",  track.Part { bpm: 92.0, bars: 16, tail: 2.0 })
let fight = try t.part("fight.ogg", track.Part { bpm: 140.0, bars: 8, tail: 1.5 })
let drums = try t.layer(calm, "calm_drums.ogg")
t.way(calm, fight, track.Way { on: Bar, by: "to_fight.ogg", fade: 0.0 })

t.go(calm)
t.layer_gain(drums, 1.0, 2.0)
t.go(fight)                                       // at the next bar, over the bridge
t.sting(&won, track.Sting { on: Beat })
```

- A part has a tempo, a length in bars and a tail that rings over what comes next. Parts that follow each other
  are joined on the frame; tails overlap.
- `Way`: when one may leave (`Now`, `Beat`, `Bar`, `Bars(n)`, `Marker(name)`, `End`), where one comes in
  (`Start`, `Same` place, `Marker`), a bridge, fades. A way from any part and to any part may be given, and the
  nearest rule holds.
- Layers of a part run on one clock and never part. A layer nobody hears is unheard as any voice is.
- `list` for songs one after another: in turn or shuffled, with a crossfade or without a gap.
- It asks for the next parts ahead of time from `stream`, so that a change on the beat is not late, and
  says if one was.
- `save` and `restore`: which part, where, which layers: for a saved game.

## Files

```strata
up type Info = { rate: i64, layout: Layout, frames: ?i64, bits: i64, floats: bool, repeat: ?Repeat, format: Format }
up type Reader = interface {
    fn info() -> Info
    fn read(b: *Block) -> i64 ! Err          // 0 is the end
    fn seek(frame: i64) -> void ! Err        // to the frame, in every format
    fn tags() -> *Tags
    fn free()
}
up type Writer = interface { fn write(b: *Block) -> void ! Err    fn finish() -> void ! Err }
// codec/any
up fn open(alloc: mem.Allocator, path: str) -> Reader ! Err        // looks at the first bytes, never at the name
up fn open_bytes(alloc: mem.Allocator, bytes: []u8) -> Reader ! Err
```

| | Reads | Writes | Why |
|---|---|---|---|
| WAV, RF64, W64 | 8 to 32 bits, floats, A-law, µ-law, ADPCM | 16, 24, 32, floats; over 4 GB as RF64 | everywhere |
| AIFF, AIFF-C | as today | no | old libraries of sounds |
| FLAC | all, checksums on | levels 0 to 8 | without loss |
| MP3 | layers 1 to 3 | no | what people have |
| Ogg Vorbis | all | no | what games ship and tools export |
| Ogg Opus | all: speech, music, both; families 0, 1, 2 | music and speech at 48 kHz | half the size of MP3; voices over a network |
| QOA | all | yes | 277 kbit/s for stereo at 44.1 kHz, about 400 lines both ways, and each piece of 5,120 frames stands alone |
| IMA and Microsoft ADPCM | in WAV | IMA | where many hundred voices are unpacked while they play |
| M4A, AAC, WMA | through Windows | no | phones' recordings; fees fall on whoever sells a decoder of their own |
| CAF, ALAC, WavPack, APE, DSD, tracker files | no | no | see [left out](#chosen-refused-left-out) |

- **Every reader gives exactly the frames that went in.** What an encoder put before and after is cut (LAME's
  delay and padding with the decoder's own 529, Opus' pre-skip and end, Vorbis' last page), and `frames` is
  known without reading the whole file where the file says it or can be measured by its last page.
- **Every seek is to the frame.** By FLAC's table or by halving, by MP3's index or a scan that is kept, by Ogg's
  pages and then on: Opus from 80 ms before, so that it has settled.
- **A broken file is an error with its byte, never a crash or a long wait.** What can be played up to there is.
  Every reader takes files cut at every length and with changed bytes in its tests, under `rails`.
- `tags`: title, artist, album, number, date, pictures (as the bytes they are), ReplayGain, tempo, loops, markers,
  and every other as it stands. From ID3v1 and 2, Vorbis comments, RIFF `LIST` and `bext`, iTunes'. Written into WAV,
  FLAC and Opus.

**Vorbis.** Floors 0 and 1, residues 0 to 2, any block sizes, by the public specification. Its lapped transform
is `kit.math.fourier.cosine`'s, which has it. The codebooks are made into tables of ten bits with a second step.
Compared with `libsndfile`'s on files of every quality from −1 to 10, and with chained and cut ones.

**Opus.** The decoder of RFC 6716 with RFC 8251's mends: SILK, CELT and both at once, all lengths from 2.5 to
120 ms, mono and stereo and changes between, and what fills in for a lost packet. **Measure of done**: the twelve
official test vectors pass the official comparison at all rates. Packets can be read without Ogg, which `talk` does.

The writer makes CELT frames of 2.5 to 20 ms, 24 to 256 kbit/s, constant or varying, with the choices that
matter for how it sounds: attacks, tilt, stereo, how bits are shared out. SILK is not written. Speech at 32 kbit/s
and more is good this way; below 16 it is not what `libopus` gives, and lost packets are filled in and not
repeated in the next. Said in its comment.

**FLAC writing** has fixed and linear predictors by Levinson and Durbin, middle and side by the block, Rice
codes in parts. What it writes is read back by ours and by `libsndfile` in the tests, and is within 2% of the
reference's size at levels 0, 5 and 8. **Reading gets faster**: the inner loops go from one number at a time to
kinds by order, and bits are taken by the word. Mark: C's time.

**`codec/windows`** asks Media Foundation's source reader for floats. What is there depends on the Windows: the N
editions have it only with the Media Feature Pack. If it is not there, the error says so. Seeks are made exact by
starting earlier and counting.

## The machine

```strata
up type Setup = {
    device: str = "", rate: i64 = 0, layout: Layout = AsDevice,
    delay: Delay = Usual, alone: bool = false, limiter: bool = true,
    ears: ?*Ears = null, spatial: ?*Spatial = null,
    kind: Kind = Game, mix: mixer.Setup = mixer.Setup {},
}
up fn open(alloc: mem.Allocator, how: Setup) -> *Speakers ! Err
up fn Speakers.free(s: *Speakers)
up fn Speakers.heard(s: *Speakers) -> f64             // the mixer's time that comes out of the speakers now
up fn Speakers.delay(s: *Speakers) -> f64
up fn Speakers.state(s: *Speakers) -> State           // Playing, Lost, Waiting, Stopped
up fn Speakers.use(s: *Speakers, device: str) -> void ! Err
up fn Speakers.sleep(s: *Speakers)                    up fn Speakers.wake(s: *Speakers)
```

- **`""` is the usual device and follows it.** When it is pulled out or the user chooses another, sound goes on
  there within a tenth of a second, and time does not jump: `now` goes on. When there is none, the mixer runs on
  a timer against nothing, so that games' logic that waits for a sound does not hang, and takes the next
  device that comes. All of this today's kit does or nearly does, with tests that pull devices.
- **No device is an answer, not an error**, unless one was named: a program on a machine without sound runs.
- `delay`: `Least` (IAudioClient3's shortest period, often 3 ms), `Usual` (10 ms), `Safe` (40). `alone` takes the
  device for itself: its own rate, bit for bit, nobody else heard.
- **`heard` is for eyes and thumbs.** The device says how much it has played and when; that is made into an
  even line, so that it never goes back and does not step with the blocks. A rhythm game compares a key's moment
  with it. `Speakers.offset` is for what a television adds and a player has to set.
- `limiter`: at the very end, a limiter at −1 dBTP that only acts when needed, and costs its 1.5 ms. Today nothing
  is there, and an explosion clips.
- `kind` tells Windows what this is (`Game`, `Music`, `Speech`, `Talk`), and whether others may be lowered or it
  may be while a call is on.
- The mixer is worked out by Windows' own event, in a thread at its "Pro Audio" rank.
- Who wants the device and no mixer uses `device/windows`, which `speakers` is built on: open, start, and be asked for
  frames.

```strata
let mic = try microphone.open(alloc, microphone.Setup {})
let n = mic.read(&block)                              // from any thread
let take = try mic.record(alloc, 10.0)                // to a Sound
mic.listen_in(m, bus)                                 // heard through the mixer: a karaoke, a guitar
```

`microphone.Setup.of`: a device, `Machine` (all that is heard), `Program(id)` or `AllBut(id)`: one program's sound, or
all but ours. The last two are Windows' process loopback, officially since build 20348 and working on updated
versions of Windows 10; where not, the error says so. `ahead` seconds of the past are kept, so that a recording may
begin before the key was pressed. A recording says where it overran. Heard through the mixer it is read at a
speed that follows the difference of the two devices' clocks, some parts in a hundred thousand, so it neither
runs dry nor late over hours.

`speakers.devices` and `microphone.devices` give names, ids, kinds (headphones, speakers, a screen), rates and
layouts, and `changed` says that a list is no longer right. `device/spatial` is
[above](#atmos-and-the-like): the usual way to Windows ends at 7.1. `device/none` is a device made of a clock and tests' levers.

## Voices over a network

`speech` has the parts of a voice chat, `talk` joins them. How packets travel is the caller's.

```strata
var mouth = try talk.Mouth.new(alloc, mic, talk.Setup { echo_of: m.main, bits: 32000 })
loop {                                                // 20 ms each; none while silent
    let p = mouth.packet(buf)
    if p == null { break }
    net.send(p)
}

let friend = try talk.Friend.new(alloc)               // a mixer.Source
m.play_from(friend, mixer.Play { bus: voices, place: their_head, unheard: Never })
friend.arrived(packet)                                // from any thread, in any order
```

- `speech/echo`: the speakers' sound, taken from the bus as it goes out, is found again in the microphone and
  subtracted, by an adaptive filter in blocks (*MDF*) of 200 ms whose step follows how much of the error is
  speech, as Valin has it; the two clocks are brought together first; what is left is lowered by the last step.
- `speech/noise`: the noise is learnt between words, by its least over time, and lowered band by band without the
  "musical" leftover. No trained network: that is a megabyte and another kit's.
- `speech`: whether someone speaks: power against the noise, tilt, periodic or not, with a hold. `speech/level`
  brings what is speech to −20 LUFS, slowly, and leaves the noise.
- `speech/arrive`: packets by number; how late they come is watched and held against as much as needed; too much
  held is played a little faster, too little a little slower (by grains, unheard); a gap is filled by Opus' own
  means and then fades. `Friend.quality` says loss, delay and how much was filled in.
- Every part works alone, and each is an `Effect` where that makes sense.

## Measuring

| Module | |
|---|---|
| `measure/level` | peak, true peak (four times the rate, `bandlimit`'s `Peak4`), power over a time; how the two sides agree. As an `Effect` that changes nothing, or on numbers |
| `measure/loudness` | ITU-R BS.1770 and EBU R 128: momentary, short, whole with both gates, range, greatest true peak; every layout. Exact against EBU's test signals. For playing and for files; `sound/edit` uses it |
| `measure/spectrum` | windows, hops, bands as the ear has them (thirds, mel, bark), falling slowly, for drawing and for lights that dance |
| `measure/pitch` | which note a voice or a string is at, how sure, by McLeod's way; from 40 Hz in 50 ms |
| `measure/beat` | where something strikes (spectral flux against its own median), tempo, and the beats that fit (by going back along the best). While it plays, or whole with a `clock` map as the result |

## What becomes of today's kits

`kit/audio` has 27,654 lines in 33 modules with their tests; about 1,000 public functions. `kit/dsp` has 2,827 in 11.

| Today | Becomes |
|---|---|
| `core` | `block`; `AudioErr` is `Err` |
| `source`, `source_base`, `audio_buffer`, `paged_buffer`, `dataconv`, `util` | gone: `sound`, `codec.Reader` and `mixer.Source` are what is left of them |
| `convert`, `channels` | `block`; rounding and dither as they are |
| `resample`, `bandlimit` | `resample`; `Peak4` to `measure/level` |
| `ring` | gone: `std.spsc` and `microphone`'s |
| `filter` | `filter`, one kind |
| `effects`, `spatial` | `param`, `delay`, `space` |
| `gen` | `tone` |
| `wav`, `flac`, `mp3`, `decoder`, `encoder` | `codec` and its folder, with their exact tests |
| `job`, `resource`, `sample_stream`, `stream_pool` | `stream`, `stream/pages`, `bank` |
| `graph`, `graph_nodes`, `engine`, `mixer` | `mixer`. The engine's 131 functions become about 60 |
| `tween`, `clock` | `param`, `clock` |
| `wasapi`, `device` | `device/windows`, `device`, `speakers`, `microphone`, `device/none`; what tests the loss and change of devices stays |
| `dsp.chain`: 29 kinds by number, `Recipe`, `Chain` | the 20 modules of `fx`; `Recipe` as text is `mixer/text` |
| `dsp.rack` | `fx/split` |
| `dsp.space`, `shift`, `vocoder`, `material` | `fx/convolution`, `fx/shift`, `fx/vocoder`, `fx/body` |
| `dsp.warp`, `edits`, `recording`, `capture`, `alignment` | `sound/stretch`, `sound/edit`, `sound/repair` with `measure/loudness`, `microphone`, the buses' own delays |
| `synth.fx`, `synth.studio` | `fx`: the same things a second and third time |
| `synth.core` | units, tuning, filters, noise and band-limited waves come here; envelopes, slow waves, wavetables and commands stay |
| `synth.sample_data` | `Sound`; the maps of keys and regions stay |
| `kit.media.codec.wav` | `codec/wav`: one reader of WAV |

**Every pinned number of miniaudio's mixer goes**: the scripts that hold the engine to it bit for bit, with its
steps and its oddities, are what keeps it slow and hard to use. What the decoders are held to stays: a file has one
right answer. The README's list of deviations goes with the port. miniaudio and the `dr_` readers are named where
code still comes from them; their licences ask for nothing.

**The kits above.** `synth`, `music` and `sfx` call effects a sample at a time, in 64-bit floats, 275 calls in 39
files. A call a sample through `Effect` would be slow, so their inner loops go to blocks of up to 128 frames,
cut where a note begins. That is the largest single piece of this work outside the kit, and it changes what
their pinned tests hold; those are measured anew, by ear and by numbers. Their own design is not touched: each has
its turn. **It is done now and not then**, because until it is, `kit.dsp` cannot go and there would be two of
everything. `examples/audio_studio` and the synthesizers' examples move with them.

While both stand, the old modules lie in `kit/audio/old`, where nothing new may import them. It is empty, and
gone, at the end.

## The order of the work

It is in [ROADMAP.md](ROADMAP.md): the ground, sounds and the mixer first, until the examples run on them; then
effects and space; then files; then the machine's rest; then the kits above, after which nothing of the old is
left; then what is wholly new on top: music that follows, talk, measuring, tools.

## How it is tested and timed

**Rendered, not heard.** Everything but the device runs without one, and its result is numbers. So most tests are:
play this, look at frame 4,801.

1. **Exactness.** A sound at pitch 1 comes out with its own bits. A voice at `at: t` starts on that frame, for
   every offset in a block. Two voices given one time are on one frame. A loop of a sine is the sine. All of it
   is the same however the caller cuts `render`.
2. **No clicks.** For every verb, on a steady tone: the greatest step between neighbours stays within what the
   ramp makes.
3. **Nothing is allocated, freed or locked in `render`**: with an allocator that stops the program, for every
   effect and source.
4. **The answers of others.** Decoders against `libsndfile` and the official vectors; filters against `scipy`'s
   and the formula at 200 frequencies; loudness against EBU's signals; the resampler by the table above; the ears
   against the database's own measurements; reverb time by measuring it.
5. **Laws.** Bands of `Cross` add up; a limiter's true peak never passes its mark, on noise and on the worst
   signals known; the gains of panning have power 1; a block cut in two gives the same; an effect at rest gives
   back the bits.
6. **Threads.** Many threads ask while another renders, under `rails`' check of threads; orders are neither lost nor
   seen by half. Handles of voices long over stay harmless after a thousand million.
7. **Bad files**: every reader, cut at each length and with bytes changed, under `rails`' check of memory, within a
   time.
8. **Devices**: pulled, changed, refused, too slow, by `device/none`; and by hand on real ones, by a list in
   the test's file.

**Timed** by `examples/audio_bench`, each against its mark:

| | Today | Prototype | Mark |
|---|---|---|---|
| a voice, mono, no pitch, into stereo, ns a frame | 7.8 | 0.22 | 0.5 |
| the same, pitched, 16 points | 13.6 | 6.2 | 7 |
| the same, on two ears, still and turning | | 11.5, 17.2 | 13, 19 |
| 256 pitched voices, share of a core | 16.7% | 7.6% | 9% |
| 1,000 voices unheard | 57% | | 0.5% |
| an order from `gain` to the audio thread | | | 60 ns |
| reverb, a stereo frame | | 34 ns | 45 |
| equalizer of four bands, a stereo frame | | 4.9 a band | 20 |
| a room of 2 s by convolution, a channel | | 45 to 135 | 45 |
| a minute of stereo: FLAC | 145 ms | | 80 |
| MP3 | 114 | | 100 |
| Vorbis (C: 109), Opus (C: 146) | | | 130, 180 |
| QOA | | 66 | 66 |
| IMA | 46 | | 25 |
| `render` of nothing | | | 100 ns |
| the smallest player | 330 KB, 0.68 s | | 200 KB, 0.7 s |

## Chosen, refused, left out

**Chosen**

- *Buses and sends, not a graph of nodes.* Web Audio, miniaudio and Firewheel have the graph; Wwise, FMOD Studio,
  Unreal, Unity, Godot and kira have buses. The graph's freedom is had by `Source` and `Effect`, and its price is
  everybody wiring nodes to lower the music.
- *Handles for voices, pointers for buses.* A voice may end on another thread at any moment. A bus does not.
- *Orders by a ring, a short lock among those who ask.* One thread only, as Firewheel has it, is a rule that is
  broken once and found weeks later. A lock with the audio thread in it is what the whole field warns of.
- *128 frames always.* As Web Audio. Measured: longer blocks gain nothing.
- *Sixteen points for every voice.* OpenAL Soft's default is four, miniaudio's two and a filter.
- *Ears by voice, not by field.* Measured, above.
- *What is unheard is settled by loudness, with a priority in decibels.* Wwise and FMOD weigh priority first.
  One number is easier to see through, and `key: 100.0` is a priority that always wins.
- *Settings are records.* Numbers of parameters are for hosts that load strangers' plug-ins.
- *Fold `dsp` in.* A mixer without effects is no mixer, and effects without one had no home.

**Refused**

- *A thread for each stream, or a thread pool in the mixer.* 256 voices take a thirteenth of one core.
- *Callbacks for "over".* They run on the wrong thread, and miniaudio's warns that one must not free the sound in it.
- *`update()` every frame.* FMOD needs it. Who forgets it hears nothing; here orders go by themselves, and
  `begin` and `go` are for those who need togetherness.
- *Quality settings in ten places.* `points` is the one.
- *Fades in milliseconds and in frames, volume in decibels and as a factor*, each with functions of its own.

**Left out, and why**

| | |
|---|---|
| ASIO | Its terms are a contract with Steinberg or the GPL 3, and neither suits a kit anyone may link. `mixer.render` is all that a package for it needs |
| Hosting VST or CLAP plug-ins | a program's work, with windows and foreign crashes; `Effect` is the place where one goes in |
| Sound worked out from a world's geometry | Steam Audio's and Project Acoustics' field: a tool with a baking step. `rooms` takes its answers |
| MP3 and Vorbis writing | Opus is better at every rate, QOA simpler |
| AAC written or read by ourselves | Windows reads it; those who sell a decoder owe fees |
| Tracker files, MIDI files with sounds | a player of instruments: `music`'s and `synth`'s |
| CAF, ALAC, WavPack, APE, DSD | nobody ships them to a program; a `Reader` can come from outside |
| Speech to text and back, trained noise removal, splitting a song into its instruments | models, not signal work |
| Files in Atmos, read or written | Dolby's coder, under licence. A mix *plays* in Atmos, by `device/spatial` |
| A keyboard's MIDI | `music.input` has it |
| Other systems than Windows | Strata has none yet; `device/windows` is the only module that would notice |

## How complete it is

Laid beside what others have, as far as their documents say:

| | miniaudio | FMOD | Wwise | Web Audio | kira | SDL_mixer 3 | JUCE | here |
|---|---|---|---|---|---|---|---|---|
| voices that rest when unheard, limits | | yes | yes | | | | | yes |
| buses, sends, keys | nodes | yes | yes | nodes | yes | | | yes |
| snapshots, one number that steers many | | yes | yes | | the second | | | yes |
| a window for loud and quiet | | | yes | | | | | yes |
| cues as data | | yes | yes | | | | | yes |
| beats, parts, layers, bridges | | yes | yes | | beats | | | yes |
| ears on headphones | | by plug-ins | by plug-ins | yes | | | | yes |
| Atmos: a bed, and objects | | yes | yes | | | | | yes |
| rooms and doors | | | yes | | | | | yes |
| what stands between, found by geometry | | yes | yes | | | | | asks |
| compressor, delay, equalizer, reverb | delay, filters | yes | yes | yes | yes | | yes | yes |
| Vorbis | | yes | yes | the browser's | yes | yes | yes | yes |
| Opus | | | yes | the browser's | | yes | | yes |
| loudness | | yes | yes | | | | | yes |
| voice chat, beats and pitch found, stretching, repair | | in part | in part | in part | | | in part | yes |
| a tool with windows for designers | | yes | yes | | | | | text |
| ASIO | | yes | | | | | yes | no |

What it does not have is above, with its reason. What nobody but time can tell: how the reverb, the Opus writer
at low rates, and the echo canceller *sound*. Their marks are numbers, and a listening example goes with each.

**What needs the user**: before `space/ears` is built, some 120 MB of York's database must be downloaded once,
and a table of 60 KB made from it. And ears: the listening examples.

## Sources

- **miniaudio**, [0.11.25 and what 0.12 plans](https://releasealert.dev/github/mackron/miniaudio), and its source, of
  which today's kit is a port.
- **Engines.** [FMOD Core](https://fmod.com/docs/2.03/api/core-api-concepts.html) and
  [Studio's mixing](https://www.fmod.com/docs/2.03/studio/mixing.html), and its
  [objects](https://www.fmod.com/docs/2.03/studio/advanced-topics.html); Wwise on
  [HDR](https://www.audiokinetic.com/en/blog/wwise-hdr-overview-and-best-practices-for-game-mixing),
  [codecs](https://www.audiokinetic.com/en/blog/a-guide-for-choosing-the-right-codec) and
  [rooms and portals](https://audiokinetic.com/en/blog/rooms-and-portals-with-wwise-spatial-audio);
  [Unreal's concurrency](https://dev.epicgames.com/documentation/unreal-engine/sound-concurrency-reference-guide);
  [Unity's](https://docs.unity3d.com/Manual/AudioFiles-compression.html) and
  [Godot's](https://docs.godotengine.org/en/latest/tutorials/audio/audio_streams.html) kinds of sound, and Godot on
  [playing in time](https://docs.godotengine.org/en/stable/tutorials/audio/sync_with_audio.html);
  [SoLoud's voices](https://solhsa.com/soloud/voicemanagement.html).
- **Libraries.** [kira](https://docs.rs/crate/kira/latest),
  [Firewheel's design](https://docs.rs/crate/firewheel/0.12.1/source/DESIGN_DOC.md),
  [SDL 3](https://wiki.libsdl.org/SDL3/CategoryAudio) and
  [SDL_mixer 3](https://wiki.libsdl.org/SDL3_mixer/README-migration/raw),
  [Web Audio's parameters](https://developer.mozilla.org/docs/Web/API/AudioParam),
  [JUCE's processors](https://docs.juce.com/master/group__juce__dsp-processors.html),
  [OpenAL Soft](https://openal-soft.org/), [Steam Audio](https://valvesoftware.github.io/steam-audio),
  [aubio](https://aubio.readthedocs.io/).
- **The audio thread.** [Bencina](http://www.rossbencina.com/code/real-time-audio-programming-101-time-waits-for-nothing);
  slow tiny numbers in [Mixxx](https://bugs.launchpad.net/bugs/1404401) and
  [Firefox](https://bugzilla.mozilla.org/show_bug.cgi?id=944143).
- **Resampling.** [r8brain](https://github.com/avaneev/r8brain-free-src/).
- **Filters.** Simper's form, by [one that ports it](https://docs.rs/simper-filter) and
  [his own post](https://mail-archive.com/music-dsp@music.columbia.edu/msg02431.html).
- **Effects.** [Luff on reverbs](https://hn.jakechampion.name/reader/https://signalsmith-audio.co.uk/writing/2021/lets-write-a-reverb)
  (the opening only was read) and [FDNs argued over](https://www.kvraudio.com/forum/viewtopic.php?p=8122342);
  [Giannoulis, Massberg and Reiss](https://aes2.org/publications/elibrary-page/?id=16354) on compressors;
  [a limiter after Luff's](https://pypi.org/project/sf-limiter/);
  [Vicanek](https://www.vicanek.de/articles/AADistortion.pdf) and
  [Kahles, Esqueda and Välimäki](https://acris.aalto.fi/ws/portalfiles/portal/34665796/ELEC_Kahles2019_Oversampling_JAES.pdf)
  on distortion; [convolution in unequal parts](https://core.ac.uk/download/157817231.pdf);
  [stretching reviewed](https://www.cs.bu.edu/fac/snyder/cs583/Literature%20and%20Resources/AReviewOfTimeScaleModification.pdf)
  and [the phase vocoder done right](https://ar5iv.arxiv.org/html/2202.07382).
- **Space.** [SADIE II](https://zenodo.org/records/12092466), Apache 2.0 by its record, and
  [its paper](https://eprints.whiterose.ac.uk/137829/1/applsci_08_02029_1_.pdf);
  [minimum phase and delay](https://mural.maynoothuniversity.ie/id/eprint/2334/1/VL_Binaural_paper_15.pdf);
  [ambisonics to ears](https://arxiv.org/html/2603.27342v1);
  [panning by vectors](https://docs.rs/crate/vbap/0.1.0/source/README.md) and
  [spread](https://www.ioa.org.uk/system/files/publications/A%20FRANCK%20FM%20FAZI%20E%20HAMDAN%20AN%20OPTIMIZATION%20APPROACH%20TO%20CONTROL%20SOUND%20SOURCE%20SPREAD%20WITH%20MULTICHANNEL%20AMPLITUDE%20PANNING.pdf).
- **Files.** [Vorbis](https://www.xiph.org/vorbis/doc/Vorbis_I_spec.html) and [its freedom](https://xiph.org/vorbis/faq/);
  Opus in [RFC 6716](https://rfc-editor.org/rfc/rfc6716.html), its [licence](https://opus-codec.org/license/) and
  [Ogg Opus](https://rfc-editor.org/rfc/rfc7845.html); [FLAC](https://www.rfc-editor.org/rfc/rfc9639.html);
  [QOA](https://qoaformat.org/qoa-specification-draft-03.pdf);
  [Windows' AAC](https://learn.microsoft.com/en-us/windows/win32/medfound/aac-decoder) and
  [who pays for AAC](https://www.via-la.com/licensing-2/aac/).
- **Windows.** [One program's sound](https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ns-audioclientactivationparams-audioclient_process_loopback_params)
  and [where it works](https://github.com/bozbez/win-capture-audio);
  [spatial sound, and how many objects](https://learn.microsoft.com/en-us/windows/win32/coreaudio/spatial-sound);
  [headphones or speakers](https://learn.microsoft.com/en-us/windows/win32/coreaudio/pkey-audioendpoint-formfactor);
  [being lowered](https://learn.microsoft.com/en-us/windows/desktop/api/audiopolicy/nf-audiopolicy-iaudiosessioncontrol2-setduckingpreference);
  [ASIO's terms](https://forums.steinberg.net/t/asio-sdk-proprietary-licensing-faq/1044024).
- **Speech.** [Valin on echo](https://jmvalin.ca/papers/valin_taslp2006.pdf);
  [WebRTC's processing](https://webrtc.googlesource.com/src/+/HEAD/modules/audio_processing/g3doc/audio_processing_module.md) and
  [its jitter buffer](https://webrtc.googlesource.com/src/+/HEAD/modules/audio_coding/neteq/g3doc/index.md).
- **Loudness.** [BS.1770-5](https://www.itu.int/dms_pubrec/itu-r/rec/bs/R-REC-BS.1770-5-202311-I!!PDF-E.pdf),
  [EBU R 128](https://tech.ebu.ch/docs/r/r128v5_0.pdf), [3341](https://tech.ebu.ch/docs/tech/tech3341.pdf),
  [3342](https://tech.ebu.ch/docs/tech/tech3342.pdf).
- **Music that follows.** [Phillips](https://www.gamedeveloper.com/audio/horizontal-resequencing-and-dynamic-transitions-for-game-music-composers).
