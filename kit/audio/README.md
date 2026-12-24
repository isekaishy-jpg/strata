# `kit.audio`: sound

Reference for Strata `v1.10.3`: what the kit holds and what it expects of its caller. For signatures, settings and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/audio/mixer.str`). Each opens with what it is for and an example.

Playing, mixing, streaming, sounds in a world, effects, reading and writing files, recording, measuring. Windows' devices by WASAPI; everything else without a device too, in tests and tools. The whole kit is written in Strata and needs no library. Two parts of it, Opus and the ears for headphones, bring licences that a program which has them passes on: [LICENCES.txt](LICENCES.txt).

```strata
use kit.audio.block
use kit.audio.mixer
use kit.audio.sound
use kit.audio.speakers
use kit.audio.units
use std.mem

up fn once() -> void ! block.Err {
    let alloc = &mem.heap
    let out = try speakers.open(alloc, speakers.Setup { })   // the usual device, and the next one when that changes
    defer out.free()
    var hit = try sound.load(alloc, "hit.wav")
    defer hit.free()
    let v = out.mix.play(&hit, mixer.Play { gain: units.db(-6.0), pitch: 1.2, pan: -0.5 })
    out.mix.gain(v, 0.0, 0.3)                              // to nothing over 0.3 s
    return ok()
}
```

A newcomer meets four modules: `speakers`, `sound`, `mixer`, `stream`.

## What it promises

1. **What is shared never changes.** A `Sound` is made once and only read, by any number of voices.
2. **The audio thread never waits.** `mixer.render`, and all that it calls, takes and frees no memory, waits for no lock and reads no file. Whoever writes a `mixer.Source` or a `mixer.Effect` has to keep to that too; `fx.laws` tests an effect for it.
3. **Nothing clicks.** Every change of gain, pan, pitch, place and setting goes over a ramp, and a voice that is stopped or taken by another fades over 5 ms unless told otherwise.
4. **Everything has a time.** What is started, stopped or changed can be given a moment on the mixer's clock, and happens on that frame.
5. **The same bits everywhere.** The same calls at the same times give the same bits. With a device, when a call lands depends on the machine; rendered without one, nothing does.
6. **Any thread may ask, one renders.**
7. **A stale handle does nothing.** Asking something of a voice that is over is `false`, never another's voice.
8. **Nothing calls into the program.** What happened is fetched with `event()`.
9. **Nothing fails without a word.** What can fail gives a `block.Err`. A device that goes away is a state to be read, and the next one is played on.

## Which one to use

| To | Use |
|---|---|
| Play a sound | `sound.load`, `Mixer.play` |
| Play music, or anything longer than some ten seconds | `stream.Readers.open`, `Mixer.play_from` |
| Have hundreds of sounds by name, and hear a changed file at once | `bank` |
| Not hear the same step twice | `vary`; `cue` if it is to be written as data |
| Turn all of a kind up and down, or put an effect on it | a `mixer.Bus` |
| Have at most four of a kind, the nearest | `mixer.limit` |
| Sound paused, wounded, under water | `mixer.snapshot` |
| Tie many things to one number: a motor's speed, the danger | `mixer.steer` |
| Have speech lower the music | `fx.compressor` on the music's bus, with the speech's bus as its `key` |
| Make shots great without making them louder | `mixer.window` |
| Leave all this to a designer, as text | `mixer.desk` and `cue` |
| Put sounds in a world | `Play.place` and `Mixer.listen` |
| Have rooms, doors, walls | `space.rooms` |
| Hear places on headphones: behind, above, close by | `space.ears`, given to `mixer.Setup.ears` |
| Have height and sharp places on a receiver, or by what the user has switched on in Windows | `device.spatial` |
| Music that follows a game | `track`; the beat alone, to move something with it, is `clock` |
| Strike on a beat | `Play.at`, with `Clock.time_of` |
| Record | `microphone` |
| Talk to others | `talk` with `codec.opus` and `codec.opus_write`, or its parts in `speech` |
| Make sounds oneself | a `mixer.Source`; `tone` to begin with |
| Change recordings | `sound.edit`, `sound.repair`, `sound.stretch`; `Mixer.render` and a writer for whole mixes |
| Draw a wave, a meter, a spectrum | `sound.overview`, `measure.level`, `measure.spectrum` |
| Know why something is not heard | `mixer.look` |

Where more than one would do:

| Use | And not |
|---|---|
| `sound` for what is short and often heard | `stream`, which has a file open for each voice |
| `Hold.Small` for many long sounds that are held all the same | `Hold.Float`, unless they are changed or pitched up a lot |
| Opus for what is to be small: a voice from 32 kbit/s, music from 96 | QOA or `Hold.Small`, unless it must be read by hundreds at a time: Opus takes twice the time MP3 does |
| `Play.pitch` | `fx.pitch` or `sound.stretch`, unless the length must stay: those cost ten to twenty times as much, and can be heard |
| `fx.reverb` for rooms | `fx.convolution`, unless it has to be that one place |
| `Play.key`, in decibels | thinking about which voice to stop: the mixer lets the least audible rest, and they go on where they would be |
| `Mixer.begin` and `go` for what belongs together | hoping that calls land in one block |

## A frame, and what the program answers

```strata
m.begin(0.0)                                             // all of it lands on one frame of sound
m.listen(space.Listener { at: eye, ahead, above, moves: speed, room: here })
m.place(motor, space.Place { at: car.at, moves: car.speed })
m.go()
let asked = r.asks(8)                                    // only with `space.rooms`
loop i in 0..asked.len { asked[i].blocked = if world.hits(asked[i].from, asked[i].to) { 1.0 } else { 0.0 } }
r.look()
loop { let e = m.event() if e == null { break } }        // what ended, if `Play.tag` was given
```

Without a place or a room there is nothing to be called: sounds play, end and give back what they had by themselves. The kit knows nothing of a world's walls and imports no physics: the rooms ask, and the program answers exactly, roughly, or not at all. [`examples/audio_lab.str`](../../examples/audio_lab.str) is all of it in one small place, to be walked about in, and `between` there is such an answer in thirty lines.

## On headphones

```strata
let two = try ears.Ears.new(alloc)
let out = try speakers.open(alloc, speakers.Setup { mix: mixer.Setup { ears: two } })
out.wear(true)                                           // the program's own setting; `null` is as Windows says
```

Each voice with a place goes through what a dummy's head and ears do to a sound from there. It is on where Windows calls the device headphones or a headset, and off where Windows Sonic, Dolby Atmos or DTS for headphones are switched on, which do the same: it is never done twice. Windows often takes headphones in a socket for speakers, so have it in the settings. Sends, reverbs and recordings with more than two channels are heard as on two speakers. Offline, `Mixer.wear` says it.

The ears are those of KEMAR, from York's SADIE II database: 441 directions, within a decibel and 25 µs of what was measured. Other people's differ by more; `tools/ears.py` makes a table of another head for `Ears.load`.

## Conventions

| What differs | What there is |
|---|---|
| Interleaved or a row a channel | rows of `f32` inside, at most 128 frames at a time; interleaved at the way in and out |
| Full scale | 1.0, and more is no fault inside: only the way out limits it |
| Gain | a factor everywhere; `units.db(-6.0)` where it is written down |
| Pitch | a ratio everywhere; `units.cents`, `units.semitones`, `units.note` |
| Time | seconds as `f64`; frames only where a file or a device is met |
| Order of channels | Windows': left, right, centre, low, back left, back right, side left, side right, then the four above. Files that order them otherwise are put right on reading and back on writing |
| Pan | −1 left, 1 right, at equal power; 0 leaves the sound as it is |
| Axes and lengths of a world | `mixer.Setup.axes`, one of `kit.math.axes` |

## Modules

| The core | |
|---|---|
| `block` | Sound as it passes: 128 frames, layouts of channels, folding many into few, and the kit's errors |
| `units`, `param` | Decibels, cents, notes; values that move, and settings brought to the audio thread |
| `resample`, `filter`, `filter.ladder`, `oversample`, `delay`, `tone`, `past` | What voices and effects stand on, for whoever writes their own |

| Playing | |
|---|---|
| `speakers` | A mixer that is heard, whatever becomes of the device |
| `mixer`, `mixer.limit` | Voices, buses, sends, keys, effects, orders at a time; how many of a kind may sound |
| `mixer.steer`, `mixer.snapshot`, `mixer.window` | What moves a mix by itself: a number of the program's; a state gone to and left again; loud things that make room for themselves |
| `mixer.desk` | A whole mix as a text, which a running mixer follows |
| `mixer.look` | What every voice and bus is doing, and why something is not heard |
| `sound` | A sound held in memory, as floats, 16 bits or an eighth of that |
| `stream`, `stream.pages` | Read while it plays; any place of a long file by many voices, for samplers |
| `bank`, `vary` | The sounds of a folder by name, read anew when a file changes; one of several, never quite alike |
| `cue` | One name for all that is heard as one thing, with delays, chances and limits, as a text |
| `track` | Music in parts and layers that goes over on the beat, with bridges, stings and lists of songs |
| `clock` | Seconds to beats and bars and back, for any mixer's time |
| `microphone` | A microphone, all that the computer plays, or one program |
| `talk` | People who talk to each other: from a microphone to packets, and from packets to a voice in the mix |
| `speech.detect` | Whether somebody speaks |
| `speech.echo`, `speech.noise`, `speech.level` | The speakers taken out of a microphone, and the room; every voice as loud as the next |
| `speech.arrive` | Packets that come late, twice or never made into a voice that goes on evenly |
| `device`, `device.windows`, `device.none` | What a device is; Windows' own; and one that is not there, for tests |
| `device.spatial` | Dolby Atmos, DTS:X and Windows Sonic: speakers overhead, and sounds that go past the mix with a place of their own |

| In a world | |
|---|---|
| `space` | Places, listeners, distance, cones, size, Doppler, what stands between |
| `space.ears` | What two ears hear of each direction, for headphones |
| `space.rooms`, `space.field` | Rooms and doors and the echoes of walls near by; recordings of a whole surrounding |

| Effects, each a `mixer.Effect` | |
|---|---|
| Tone | `fx.equalizer`, `fx.dynamic`, `fx.sweep`, `fx.split`, `fx.body` |
| Loudness | `fx.compressor`, `fx.gate`, `fx.limiter`, `fx.transient`, `fx.tremolo` |
| Colour and movement | `fx.drive`, `fx.chorus`, `fx.phaser`, `fx.shift`, `fx.pitch`, `fx.vocoder`, `fx.width` |
| Places and echoes | `fx.echo`, `fx.reverb`, `fx.convolution` |
| For one's own | `fx`, `fx.laws` |

| Files | |
|---|---|
| `codec`, `codec.any` | What a reader and a writer are; any file, by its first bytes |
| Read | WAV, RF64, Wave64 and AIFF (`codec.wav`), FLAC, MP3, Vorbis, Opus, QOA; and by Windows AAC, M4A, ALAC, WMA (`codec.windows`) |
| Written | WAV (`codec.wav`), FLAC (`codec.flac_write`), Opus (`codec.opus_write`), QOA |
| Packets, without a file | `codec.opus.Decoder`, `codec.opus_write.Encoder` |
| Below them | `codec.adpcm`, `codec.celt`, `codec.ogg`, `codec.range`, `codec.silk`, `codec.tags` |

| Tools | |
|---|---|
| `sound.edit`, `sound.repair` | Cut, fade, join, any effect put on it; noise, clicks, hum and clipping taken out |
| `sound.stretch`, `sound.overview` | Another length or pitch; what to draw at any size |
| `measure.level`, `measure.loudness`, `measure.spectrum` | Peaks and power, loudness as broadcasters measure it, tones to draw or to move to |
| `measure.pitch`, `measure.beat` | Which note is sung; what strikes, how fast it goes and when the next beat is, live or of a whole recording |

## What it costs

Measured by [`examples/audio_bench.str`](../../examples/audio_bench.str) on one machine (i5-9600K), at 48,000 frames a second. A share of a core is of one core, while it plays.

| | % of a core | | ns a stereo frame |
|---|---|---|---|
| 256 voices as they are | 1.0 | Equalizer of four bands | 18 |
| 256 at other pitches, 16 points | 7.3 | Compressor, gate | 7, 11 |
| 256 in a world, still and moving | 3.6, 5.8 | Limiter, at rest and at work | 9, 25 |
| the same to twelve speakers | 7.0 | Reverb | 87 |
| the same on headphones, still and turning | 9.1, 19 | Opus at 128 kbit/s, written and read | 180, 45 |
| 1,000 that are not heard | 0.5 | A recorded room of 0.5 s, a hall of 3 s | 82, 104 |
| 32 streams of two channels | 0.5 | Drive at four times the rate | 34 |
| 48 echoes off walls | 1.3 | Another pitch, speech and music | 70, 120 |
| Echo taken out of a microphone | 0.6 | Noise taken from behind a voice (one channel) | 38 |

100 ns a stereo frame are 0.5% of a core. An order such as `gain` takes 44 ns from the asking to its being done. A minute of stereo is read in 1 ms from WAV, 41 from FLAC, 59 from Vorbis, 62 from MP3 and 131 from Opus. What `talk` sends is 0.35% of a core to write as Opus at 32 kbit/s, and 0.1% for each friend to read.

**A program holds what it calls.** One that plays a WAV on the usual device has 234 KB and builds in 0.4 s; with `sound.load`, which reads any file, 474 KB, of which Opus is 97. Sounds in a world add 36 KB, rooms or ears another 54 each, a reverb 54 by itself. [`tests/measure/kit_audio.str`](../../tests/measure/kit_audio.str) has each module's limit.

## What is not here

| | Why, and where instead |
|---|---|
| Instruments, notes, songs as scores, MIDI | `kit.music` and `kit.synth`, which play through a `mixer.Source` |
| ASIO | Its terms are a contract with Steinberg or the GPL 3. `Mixer.render` is all that a package for it needs |
| Plug-ins in VST or CLAP | a program's work, with windows and foreign crashes. One goes in as a `mixer.Effect` |
| Echoes worked out from a world's geometry | a tool of its own, whose answers `space.rooms` takes |
| Reading AAC by ourselves; writing MP3, Vorbis or AAC | Windows reads it; and there is Opus to write |
| Opus below 24 kbit/s as good as others write it | only the half of it for music is written, which has a voice thin there; what others write is read at any rate |
| Files in Atmos | Dolby's coder, under licence. A mix *plays* in Atmos by `device.spatial` |
| CAF, WavPack, APE, DSD, tracker files | a `codec.Reader` can come from outside |
| Speech to text and back, noise taken out by a trained model, a song split into its instruments | models, not signal work |
| Other systems than Windows | Strata has none yet. `device.windows` and `device.spatial` are all that would change |

**Refused**, though others have it:

- **A graph of nodes.** Buses, sends and keys say what a mix is; the freedom of a graph is in `Source` and `Effect`.
- **Calls into the program** when a sound is over. They would run on the thread that must not wait. `event` tells.
- **An `update` that must be called every frame.** Who forgets it hears nothing.
- **Choices of quality in many places.** There is `mixer.Setup.points`.
- **Volume in decibels here and as a factor there.** It is a factor, and `units.db` where that is easier to think in.

## Working on the kit

Tests stand at the end of each module; [`kit/tests/audio_files.str`](../tests/audio_files.str) reads the files of `kit/tests/fixtures/audio`, which other programs made and other programs read, as the scripts beside them say. `strata test kit/audio/mixer.str` runs one, and [`examples/audio_bench.str`](../../examples/audio_bench.str) times it all, each against a mark; [`tests/measure/kit_audio.str`](../../tests/measure/kit_audio.str) weighs what each module adds to a program, and looks that the kit imports only `std`, `kit.math` and itself. `strata run examples/audio_lab.str -- --check` walks through a small world without a device and looks at what is heard, and `--worn` does so on headphones. What Opus reads is held to the twelve official recordings of its standard, which are not in the repository; `kit/tests/fixtures/audio/gen_opus.py` made those that are. An effect is held to `fx.laws`: cut into other blocks it is the same sound, it is as late as it says, silent when it says, and asks for no memory.
