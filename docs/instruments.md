# Portable instruments

[Strata](../README.md) · [kit.synth](../kit/synth/README.md)

The format of an instrument, how a score uses one, and the tools that edit them. Written for Strata `v1.10.3`.

A playable sound lives in a directory. Copy the whole directory to move its voices, processing, controls and assets. The score binds to the ID inside the manifest, so renaming a directory or changing the display name preserves the binding.

See [Playing and authoring performer instruments](performer.md) for bass and vocal sources, sample maps, articulations, vocoding and keyed mix processing.

## The recordings

The WAV files under `kit/synth/factory`, some 85 MB, are not kept in the repository. In a fresh clone the 30 instruments made of synthesis alone load, and the 22 that play a recording do not: `Library.scan` of the whole folder fails, Audio Studio says what is missing and ends, and the tests that need a recording are skipped. Put the files back under the same names to have them. Some can be made again: `strata run examples/instrument_assets.str`, `examples/performer_assets.str` and `examples/audio_studio/assets.str` write the synthesized ones. The `SOURCES.md` or `ORIGINS.md` beside a recorded instrument names the takes it was cut from and their terms, and goes wherever the files go.

## Native editor

Build [Audio Studio](../examples/audio_studio/README.md) with `strata build examples/audio_studio`, or start it with `strata run examples/audio_studio`. Use Instrument to audition the factory preview scores, change macros and save variations. Each instrument has a stable `id`. Label a macro with `macro=Rust,0.2,Edge` or a layer with `layer=Core,core.spatch,Mid body`. Keep the first field stable when relabeling. New full patch files use `SPATCH=3`. An explicit `base` selects an inherited preset. The patch name is display text. Legacy permissive loaders keep their older behavior.

| Capability | Example asset |
| --- | --- |
| Stack, sub, FM operators and velocity modulation | [Ratchet](../kit/synth/factory/bass/ratchet/instrument.sinst) |
| Multiple streamed roots, overlapping velocity zones, release samples | [Atrium Piano](../kit/synth/factory/keys/atrium/instrument.sinst) |
| Round robin, key zones and choke groups | [Room Kit](../kit/synth/factory/drums/room/instrument.sinst) |
| Coupled bow model, independent layer processing and articulation | [Rosin Ensemble](../kit/synth/factory/strings/rosin/instrument.sinst) |
| Grain density, jitter, position, scatter and a synchronized curve | [Vapour Choir](../kit/synth/factory/pads/vapour/instrument.sinst) |

## Expressive voices

See [Cinder](../examples/audio_studio/instruments/cinder/instrument.sinst) for a complete example. Start with one layer, check pitch and velocity, then add movement and processing. Control IDs survive changes to display labels.

| Manifest entry | Fields in order |
| --- | --- |
| `envelope` | amp, mod or op1–op4, seconds or beats, attack, hold, decay, sustain, release, three curve exponents, once or loop |
| `fm` | Operator 1–4, fixed Hz (0 uses ratio), fine cents, modulation index, carrier gain, velocity sensitivity, key scaling. Requires matrix algorithm 6. |
| `phase` | reset, free, random or legato, then start, spread, fine cents, drift |
| `response` | Velocity exponent, color exponent, tracking, bend range in semitones |
| `foundation` | Direct mono sub gain, frequency ratio, phase, main path high-pass Hz |
| `quality` | 1, 2 or 4 for supported oversampled sources. Choose insert quality separately. |
| `motion` | sine, triangle, hold, drift or follower, then note or common, seconds or beats, rate, phase, delay, fade, slew, seed, reset or continue. Route lfo1 through lfo3 using `mod`. |
| `filter` | Mode blend, stages, center Hz, Q, tracking, envelope Hz, pre and post drive, mix, feedback. Two filters can use `parallel`. |
| `range` | Macro, destination, absolute or offset, first and last value, input start and end, exponent |
| `bind` | Macro, layer ID or master, stable insert ID, a/b/wet/q, absolute or offset, first and last value, input start and end, exponent |
| `layer_bus` | Group, voice budget, delay ms, rack send, bypass send |
| `transition` | all, detached or legato, minimum interval, maximum interval |
| `release_when` | Minimum and maximum held seconds, lift velocity range, pedal range |
| `resonator` | Mix, ratio, spread, decay, strike, pickup, hardness, friction |
| `course` | Second course cents, bridge coupling, stiffness |
| `section` | Players (1–12), seating, timing spread, tuning spread |
| `player` | Speed, friction, threshold, embouchure, air, register, tremolo, vibrato |
| `piano` | Hammer level and pedal resonance |
| `partial` | Partial 1–12, ratio, phase, initial and destination levels, decay, attack, noise |
| `vowel` | Mix, noise, consonant decay, vowel attack, three start and three end formants in Hz |

For a sampled layer, add `region` after its sample declaration. The extended form takes group, low and high key, cents, tracking, gain, pan, cutoff, attack, release, fade in, fade out, forward or reverse, always or sustain, and weight. Use `take=unique,linked` for coordinated alternate takes. The optional `loop=forward,100.25,700.5` uses source frame positions. `pingpong` is also accepted. For grains, set the window, reverse probability, pitch scatter in cents and freeze or scan using `grains_mode`.

## Optional browser comparison tool

From the Strata checkout on Windows with a release compiler at `target/release/strata.exe` and Python 3.10 or newer, run the following.

```powershell
python -m pip install numpy scipy pyloudnorm "soundfile>=0.13"
python examples/instrument_studio.py
```

The optional Python host builds the Strata renderer, binds to loopback, and opens the browser. All synthesis, routing and score rendering run in Strata. Stop the host with Ctrl+C. Use `--no-browser` to print the URL, `--work PATH` to choose a project directory or `--gallery` to export comparisons and measurements without starting a server. The default directory is `Documents/Scratch/DarkClub/InstrumentStudio` under your home folder.

1. Choose **Undertow II**. Play Syncopated at MIDI 30 and 100 BPM. Compare Dry and Processed with Match level on. A always plays the saved program. B plays your edits.
2. Isolate Foundation, Body and Attack. Switch back to All, then solo the mid band. This solo excludes the direct sub. Turn Bite up and compare it with Weight. Check mono, small-speaker and kick playback at the same level.
3. Select a layer to change its gain, pan, envelope or filter where supported. Use Source for full manifest and patch editing, including node wiring and modulation. Apply source validates the change. Undo returns to the previous working state. The editor rerenders a two-bar buffer after an edit and switches at the current musical position. It does not stream live MIDI.
4. **Save a copy** gives the instrument a new project ID under `Saved`. It copies local WAV and patch assets and retargets an existing audition score. Keep any score controls consistent if you rename macros or remove layers. Reopen from the library to check recall. Install additional assets by placing them beside the saved manifest and refreshing the page. Use a separate folder for each instrument.
5. **Export WAV** writes the selected rendered phrase at 48 kHz, stereo PCM16 with a −1 dBFS ceiling and a short ending fade. Backing drums, monitor volume, matching, mono fold and speaker filtering are listening aids. The meters describe the exported signal before these aids. Peak is an estimate at 4× interpolation. L/R is channel correlation.

## Author a sound

For a new variation, duplicate [Undertow II](../kit/synth/factory/bass/undertow-ii/instrument.sinst) and assign a unique ID. For a new voice, write a local `.spatch` or use a graph. A complete small instrument using existing voices looks like this.

```ini
SINSTRUMENT=1
id=project.keys.dusk
name=Dusk
category=Keys
macro=Color,0.3
rack=2,lr4,120,2300,100,0,0.06,0.85
band=1,tape,0.7,0.35,0.83,1,1
fxmap=Color,mid.drive,1.3
layer=Body,14
set=gain=0.23
map=Color,cutoff,1400
curve=pitch,9,once,0,1,0.06,0
layer=Strike,18
zone=28,96,0.72,1,12,rack
set=gain=0.09
set=release=0.05
```

Save UTF-8 without a BOM as `instrument.sinst`. Put one directive per line, without spaces around separators. Blank lines and lines starting with `#` are allowed in manifests. The first line must be the version. Names for IDs, categories, files, layers and macros use ASCII letters, digits, underscores, hyphens and internal single dots. Display names can include spaces. File references are local filenames. Use decimal values or scientific notation. Gains are linear unless a field explicitly says dB.

| Directive | Meaning |
| --- | --- |
| `macro=name,default` | Up to eight distinct performance controls in 0…1. Declare before mapping. |
| `layer=name,source` | Start one of eight independent voices. Use a frozen slot 0–79, a local .spatch file, `init.fm4op`, another `init.<engine>` or `graph`. |
| `set=field=value` | Apply a checked patch override to this layer. Use a different source to change engine. `set=reset_matrix=1` clears inherited routes. |
| `zone=keyLo,keyHi,velLo,velHi,transpose,direct|rack` | Inclusive MIDI 0…127 and velocity 0…1 bounds before transposition. Transpose by up to 48 semitones. Default is full range and rack. Direct bypasses inserts and compensates their fixed oversampling delay. |
| `sample=file.wav,root,velLo,velHi,group,index` | Native decoder input, mono or stereo, up to 32 samples per sampler layer. The first matching group wins. Matching regions in it cycle by index with stable insertion order for ties. Counters are private to a track and layer. |
| `region=keyLo,keyHi,cents,gain,pan` | Refine the preceding sample. Keys follow layer transposition. Tuning is ±2400 cents, gain 0…4, pan ±1. |
| `loop=forward|pingpong,start,end` | Frames within the preceding sample, exclusive end. Default one shot. |
| `grains=ms,speed` | Two overlapping Hann windows, 4…240 ms, 0…4× scan speed. Requires one-shot PCM. Pitch and scan rate are independent. |
| `table=file.wav,cycles,slot` | First channel of PCM16 with 1…16 equal cycles of 16…8192 samples each. Slot 0 for Motion, Wavetable or Stack. Slot 1 is Stack B. Tables are prepared before playback. |
| `lfo=beats,phase,sync|note` | Period in quarter notes and initial phase 0…1. Score phase or per-note start. |
| `map=macro,target,depth` | Up to 12 mappings per layer. Each contributes macro × depth. |
| `curve=target,depth,once|loop|sync,beat,value,...` | Up to four curves per layer with 2…12 increasing beat positions and values in ±1. Smooth interpolation. Once holds the final value, loop restarts per note, sync follows the score. |
| `stream=file.wav,root,velLo,velHi,group,index` | Disk-backed variant of sample with a pinned attack and three rotating pages. Use short resident samples for random access. |
| `playback=quality,first,end,crossfade` | Apply after a sample and any loop. Frame positions use an exclusive end. Quality 0 selects linear interpolation. Quality 1 through 3 increase the sinc kernel length. |
| `cloud=density,jitter,scatter,position` | After grains. Launches per second, jitter in ms, stereo scatter and normalized starting offset. Up to 16 simultaneous grains per note. |
| `trigger=press,0,0,0.24` | Trigger phase (press or release), articulation index and low and high velocity fade widths. |
| `mod=velocity,fm2,1.6,square,Rust` | Source, destination, depth, shaping function and optional macro. |
| `physical=bow,0.36,0.64,0.033,0.22` | Model (bow, reed or lip), blend, pressure, loss and excitation position. |
| `operator=1,0.006,0.23,0.6,0.1` | Operator number, attack, release, velocity sensitivity and keyboard scaling. |
| `layer_fx=highpass,113,0.74,1` | Insert on this layer. Use `insert` for the whole instrument. Optional fifth and sixth fields control bypass and linking. |

Layer offsets include `pitch` in cents, `cutoff` in Hz, `resonance` in Q, plus `drive`, `scan`, `spread`, `warp`, `level` and `pan`. Independent A/B scan, warp and pitch, balance, ring, phase modulation, FM levels, feedback, damping, excitation and grain controls extend the registry to 31 destinations. Check [parameters.str](../kit/synth/parameters.str) for bounds and engine support. Multiple routes add together. Level is relative to the saved gain. A level offset of zero preserves that gain. Engine support checks catch incompatible destinations. An inaudible depth, a disconnected graph node or masking by another layer can still make a permitted route ineffective.

For a playable graph see [Relay Flux](../kit/synth/factory/keys/relay-flux/instrument.sinst). Each `node=kind,in0,in1,in2,v0,v1,v2` uses zero-based node references and −1 for absent inputs. Node kinds include param, constant, sine, saw, pulse, noise, add, mul, pm, fold, lowpass, ladder, morph, clip, pan and out. The first value of a param node selects 0 frequency, 1 amplitude envelope, 2 velocity, 3 cutoff, 4 gate, 5 filter envelope, 6 MIDI key, 7 strike, 8 resonance, 9 LFO or 10 accent. A voice applies its amplitude envelope at the output. Graphs are bounded to 64 nodes without per-note delay lines. Plan preparation allocates separate state for every potential voice.

## Keep the inserts with the instrument

| Directive | Fields in order |
| --- | --- |
| `rack` | Oversampling 1, 2 or 4, split mode lr4, lr8 or residual, low split Hz, high split Hz, side high-pass Hz, cabinet blend, transient attack, output |
| `chain` | Each stage once in the desired order. Default `transient,split,cabinet,eq`. The final side filter and output follow all stages. |
| `band` | Index 0 low, 1 middle or 2 high, shape tape, diode, fold, hard or harmonic, amount, wet mix, drive output trim, width, band gain |
| `compress` | Band index, threshold dB, ratio, attack seconds, release seconds, wet blend |
| `bell` | Slot 0…3, Hz, Q, fixed dB, dynamic range dB, detector threshold dB |
| `fxmap` | Macro, rack destination, signed depth. Up to 12 mappings shared by the instrument. |

Rack offsets include `low.drive`, `mid.drive`, `high.drive`, the corresponding `.width` and `.gain` controls, `attack`, `sustain`, `cabinet` and `output`. The chain and split frequencies stay fixed during performance. The three bands each process width, compression, distortion and gain. Assign the kick key, room sends, mix groups and final mastering separately in the song.

Residual preserves the old unity reconstruction. LR4 and LR8 sum at flat magnitude with frequency-dependent phase. The direct path and other tracks compensate the oversampling delay of 0, 16 or 24 samples. This does not undo crossover phase, so check for cancellation when layering overlapping fundamentals. Keep the catalog and any borrowed sample banks or legacy patch arrays alive until the final stream and plan are freed. Do not edit them during playback.

## Bind a score

A minimal example from the Strata root follows. The bank is passed unchanged to prepare and render.

```str
use std.env
use std.mem
use std.fmt
use kit.synth.catalog
use kit.synth.values
use kit.music.score
use kit.music.performance
use kit.music.timeline

up fn main() -> i64 {
    var lib = catalog.Library.init(&mem.heap)
    defer lib.free()
    var issue = values.Problem {}
    var paths = mem.Arena.new(&mem.heap)
    defer paths.destroy()
    // The kit's own instruments: beside the program once built, where they lie under `strata run`.
    if !lib.scan(env.file("kit/synth/factory", &paths) catch "", &issue) {
        fmt.println("Line {} patch line {} {}", issue.line, issue.patch_line, issue.reason)
        return 1
    }
    let bank = performance.Bank { library: &lib }
    var piece = score.Score.init(&mem.heap, "First bass", 100.0, 4, 4)
    defer piece.free()
    let t = piece.add_instrument("Bass", "strata.bass.undertow-ii", 0.8, 0.0)
    piece.add_note(score.NoteEvent { track:t, pitch:30, velocity:0.88, dur_tick:960 })
    piece.controls.push(score.ControlPoint { track:t, name:"Bite", tick:0, value:0.15 })
    piece.controls.push(score.ControlPoint { track:t, name:"Bite", tick:840, value:0.82 })
    var plan = timeline.prepare(&mem.heap, &piece, 48000, -1, bank) catch { return 2 }
    defer plan.free()
    loop i in 0..48000 {
        let frame = plan.tick(bank, null, true)
        if i == 1000 { fmt.println("Stereo {} {}", frame.l, frame.r) }
    }
    return 0
}
```

- `Library.add(directory, "instrument.sinst", &issue)` loads just one program. `scan` recursively finds manifests and rolls back that scan on failure. Load project directories into the same library with unique IDs. `Score.from_text` borrows strings from its input until the score is prepared.
- [Undertow’s audition score](../kit/synth/factory/bass/undertow-ii/audition.sscore) uses `BIND track "id"` and `CONTROL track layer target tick value smooth`. A layer of −1 sets an absolute macro, −2 adds a rack offset, and 0…3 adds a voice offset. Points per lane must advance in frame order. The first and last values hold outside their interval. Use smooth 0 for linear or 1 for smoothstep. Use [arrangement.Clip.place](../kit/music/arrangement.str) to place, repeat, transpose, stretch and scale notes with their controls.
- Named tracks use gain after voice generation. Legacy numeric tracks still scale velocity unless `audio_gain` is set. A zero gain track contributes no events. Playable layers share 64 voices. A three-layer chord can consume three voices per note. Repeated samples rotate within each layer. Drum layers share a kit scope inside their track. Separate legacy hat tracks can use the same positive `kit_scope`.
- [timeline.prepare](../kit/music/timeline.str) resolves bindings and routes, orders releases before starts at a shared frame, and prepares racks and graph state. `plan.rewind(true)` clears voices, sample rotations, live overrides and delays. `plan.set_macro(track, index, value)` runs on the render thread. Values below zero release control to the score. Live transitions use a 6 ms time constant.
- For a buffer use `player.render_score_bank`. For stems or a full mix set `Mixer.bank` and use `mix.render_score_checked`. Use the checked APIs for user-authored material. Legacy convenience wrappers assume valid scores.
- The ID list 0–79 remains in [factory.str](../kit/synth/factory.str). Out-of-range numeric lookups return a silent placeholder. Score preparation rejects missing slots without an override. The compatibility facade [engines.str](../kit/synth/engines.str) manages polyphony. [voice.str](../kit/synth/voice.str) renders voices, [patch.str](../kit/synth/patch.str) defines settings, and [patch_io.checked](../kit/synth/patch_io.str) validates authored patch files. Legacy `Patch.from_text` remains permissive. The manifest loader validates assets and routes in [instrument.str](../kit/synth/instrument.str).

## Verification

From the Strata checkout, run the kit's checks. The second command also requires Playwright for Python and installed Edge. It uses a temporary project and closes its browser and local server. Either also checks a game's checkout when given one: `-Strata3D` for the first, `--game` for the second.

```powershell
./tests/run_studio.ps1
python examples/test_instrument_studio.py
```

[The benchmark](../examples/instrument_bench.str) reports wall time, p99 and missed 256-frame blocks at 48 kHz. Use a representative target system and its game workload before deciding the device buffer size. [The asset generator](../examples/instrument_assets.str) overwrites the included original factory waveforms when explicitly run from the Strata root. Normal builds and auditions use the checked-in PCM directly.
