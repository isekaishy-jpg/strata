# `kit.synth`: synthesizers, samplers, instruments and effects

Reference for Strata `v1.10.5`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/synth/archive.str`).

Sound made and shaped in Strata, with nothing allocated while it renders. It does not use `kit.music`, which plays scores through it.

| Guide | |
|---|---|
| [Portable instruments](../../docs/instruments.md) | the instrument manifest, its directives, and binding one to a score |
| [Performer instruments](../../docs/performer.md) | the performer sources, phrases and recorded instruments |
| [Instruments and production](../../docs/studio.md) | the numbered bank, patch design, stems and mixing |
| [Audio Studio](../../examples/audio_studio/README.md) | the editor, its library and its projects |

## Modules

| Voices and patches | |
|---|---|
| `core` | Tuning, noise, `Osc`, band-limited `WaveFrame`, `Env`, `Lfo`, `Svf`, `LadderFilter`, `Smoother`, and the `CmdRing` between threads |
| `engines` | `PolySynth`, up to 64 voices: `note_on`, `set_sustain`, `render_frames` |
| `patch`, `patch_io`, `factory`, `modes`, `values` | `Patch` and its text form (`checked` refuses what `Patch.from_text` lets by), the numbered presets 0 to 79, the names of modes, and the number readers they share |
| `voice`, `motion`, `stack`, `fm`, `timbre`, `bank` | One note's state and sound, modulation routes, the two-bank wavetable oscillator, four-operator FM, and stages any voice may use |
| `performer`, `phonetics`, `induction`, `sub_voice`, `saw_drive` | The performer's oscillators and voice, and single-voice basses |
| `drums`, `percussion` | Struck sounds |

| Samples | |
|---|---|
| `sampler`, `sample_data`, `sample_map` | `SampleData` (resident, streamed or paged), `SampleBank` regions, round robin and loops |
| `disk`, `sinc` | Long recordings read from the disk by many voices, and a sound at any place between its frames |
| `granular` | `GranularEngine`, at most 128 grains, with live capture |
| `mapping` | Pitch and zone checks of recorded takes |

| Instruments | |
|---|---|
| `instrument`, `instrument_model`, `catalog` | A manifest compiled (`load`, `compile_text`) into a program that owns its files; `Library` finds them by id (`scan`, `add`, `find`) |
| `parameters`, `control`, `design` | What can be automated, stable parameter ids, and edits to a manifest |
| `assets`, `archive` | Files kept by digest, and an instrument copied with only what it uses |

| Processing and output | |
|---|---|
| `fx` | `FxRack`: equalizer, delay, chorus, phaser, reverb, compressor and limiter of `kit.audio.fx`, set by plain numbers |
| `studio` | `Desk`: an instrument's bands, drive, cabinet and bells, from the settings its file writes |
| `insert` | Effects in a row as files write them, a line each: `Recipe` holds them, `Chain` runs them |
| `take` | A recording cut, cleaned, stretched, measured and written |
| `material` | A bore or string and a body of six tones, for one voice |
| `graph` | A patch of modules compiled to a plan; a new plan fades in over the old |
| `source` | `Heard`, a synthesizer as a `kit.audio` source; `AudioStats` |
| `club`, `deep` | Offline tracks in sixteenths at 48 kHz |
| `sfx`, `terminal_sfx` | Impacts by material, ambience, and machinery |

## Play one through `kit.audio`

```strata
use kit.audio.block
use kit.audio.mixer
use kit.audio.speakers
use kit.synth.core as sc
use kit.synth.engines as seng
use kit.synth.source as ssrc
use std.mem

up fn once() -> void ! block.Err {
    let alloc = &mem.heap
    let out = try speakers.open(alloc, speakers.Setup { })
    // Last made, first freed: `synth` and `heard` stay where they are while they sound.
    var synth = seng.PolySynth.init(alloc, 48000, 32)
    defer synth.free()
    defer out.free()
    var heard = ssrc.Heard.of(&synth)
    let _ = out.mix.play_from(&heard, mixer.Play { })

    // From here only through the ring: never call `render_frames` while it plays.
    let _ = synth.cmd_ring.push(sc.SynthCmd { kind: sc.CmdKind.NoteOn, a: 69, x: 0.85, y: 0.0 })
    return ok()
}
```

## Offline, with `club`

`club.Session.init(frames, bpm, tape_steps)` allocates stereo buses at 48 kHz; `defer session.free()` once. Positions and lengths are sixteenths, pitches MIDI notes, hat decay and bow attack seconds. `Lead.Wire`, `Lead.Smoke` and `Lead.Arc` are chosen apart from `Accent.Relay`, `Accent.Damped` and `Accent.Piston`. Print a growl into the tape bus before `cut`, and the hook before `halo` reads it. `kit/tests/synth_club.str` is a short render.

## Tests

`powershell -File tests/run_synth_music.ps1` runs the synthesizer and score suites; `tests/run_studio.ps1` the instrument, mixing and studio ones.
