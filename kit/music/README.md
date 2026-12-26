# `kit.music`: scores, sequencing, mixing and adaptive music

Reference for Strata `v1.10.5`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/music/adaptive.str`).

See [portable instruments](../../docs/instruments.md) for the sounds a score plays, [instruments and production](../../docs/studio.md) for banks, automation and stems, and [Audio Studio](../../examples/audio_studio/README.md) for the editor.

## Production projects

[Foundry](../../examples/audio_studio/projects/Foundry.saudio) is the reference `SAUDIO 1` document. Its `SCORE` section embeds an `SSCORE 2` piece. Buses, placements and automation use zero-based indices. Times are score ticks unless the field says seconds. A bundle has a project file and an adjacent `instruments` directory. Resolve that directory with `kit.synth.catalog.Library.scan` before playback.

| Row | Values in order |
| --- | --- |
| OUTPUT | End tick (0 for automatic), tail seconds, limiter flag, delay seconds, feedback, decay, four return gains |
| BUS | Bus, fader dB, pan, width, parent group, sidechain strip, mute, solo, compress, threshold, ratio, attack seconds, release seconds, four send gains, pre-fader mask, silent key flag |
| FX | Bus, processor, A, B, mix, optional bypass, optional link |
| CLIP | Source track, start, length, destination track and start, transpose, repeat count, velocity multiplier, duration numerator and denominator, copy automation flag |
| RIDE | Bus, insert index, parameter, tick, value. Parameters 0 to 2 are A, B and mix. Slot −1 selects fader dB, pan and width offset. |

Tracks occupy 0–15, groups 16–19 and master 20. Parent groups use 0–3 or −1. Track controls include pan, width, sends and sidechain. Groups support nesting, fader, mute, solo, compression and inserts. The master accepts fader and inserts. Keep points strictly increasing per lane. Console automation runs every 16 frames. Instrument controls are evaluated by the timeline.

1. Call `project.open` with a `kit.synth.values.Problem` for diagnostics. `project.create` adopts an existing score. When constructing one manually, keep its borrowed string storage alive. `Document.save` stages the file before replacement. `bounce.bundle` copies the selected instruments and their dependencies into a fresh directory.
2. Compile with `transport.prepare(allocator, document, bank, sample_rate, &problem)`. It resolves bindings and validates arrangement, mixer routing and automation. The prepared player owns its playback state and borrows the bank. Free it before freeing the catalog. [profile.str](../../examples/audio_studio/profile.str) is an executable example.
3. Call `render_frames` or `tick` on the render thread. Use `section(index)` to queue a quantized jump, `restart(true)` for a deterministic restart and `plan.set_macro` for a live override. Negative macro values return to automation. Use `bounce.render` on a control thread to render all taps together.

The common insert format lives in [chain.str](../dsp/chain.str). `SCHAIN 1` presets use FX rows without the FX tag or bus. Load with `chain.read`, allocate a private instance with `chain.prepare`, process interleaved stereo through `Chain.block` or one frame through `tick`, then call `free` off the render thread. For a sidechain pass one detector sample per frame. Wire new processors into name, limits, preparation, processing, reset, free, the native selector and the processor tests. Existing numeric indices must stay stable.

### Offline mixing in `kit.music.production`

Use `production.render(&session, out, &rides)` with a `kit.synth.club` session
and a fresh `club.bus(frames)` of matching length. Free the output with
`defer club.free_bus(out)`. The four optional `Rides` lanes automate delay send,
bass filter opening, stereo width and return level in sample frames.
`production.master(out)` processes the buffer in place and `production.write_master(out,path)`
writes a dithered stereo PCM24 WAV. Both return a success flag.
See [Black Relay](../../examples/black_relay_afterimage.str) for a full arrangement.

`kit.music.{score,sequencer,gen,midi}` have zero dependency on any synthesizer or audio device. `kit.music.{player,adaptive}` bridge scores and adaptive state machines to `kit.synth.engines.PolySynth`.

### Timing and ownership in Studio productions

The first call to `transport.Player.tick` primes the mixer. Frame zero of
the returned master lines up with frame zero of `strip_tap`, `group_tap`
and `return_print`, including serial groups and master lookahead.
`return_print` already includes the return fader. Use `return_tap` for the
uncompensated signal before that fader. Callers of `Mixer.process_sample`
directly must discard the first `latency_frames` outputs and drain the same
number of frames at the end.

Each MIDI channel keeps its pedal destination until release. Call
`Input.clear` before disconnecting or swapping monitor players. Punch recording
and clip placement carry held pedal values into the selected range and
restore the destination controller values at its end.

## Modules

`score`, `sequencer`, `gen` and `midi` need no synthesizer and no audio device; the rest play through `kit.synth`.

| Writing | |
|---|---|
| `score` | Notes, tempo and meter in exact ticks (960 to a quarter note), swing and humanize, and the `.sscore` text |
| `sequencer` | Step lanes of 1 to 64 steps with accents, ties and slides; Euclidean patterns; arpeggios |
| `gen` | A piece from a `MusicBrief`, each part on a random stream of its own, so one can be made again without the others changing |
| `midi` | Standard MIDI files: `export_smf` (type 1), `import_smf` (types 0 and 1; a bad file is refused) |
| `arrangement`, `edit` | Regions copied, moved, repeated and transposed with their automation |
| `phrase`, `ostinato` | Offline single lines with explicit joins, and repeating cells |

| Playing | |
|---|---|
| `timeline` | A score compiled once for live, dry and mixed playback (`prepare`, `Plan.tick`) |
| `performance` | The `Bank` of instruments a score is played with |
| `player` | A score through one `PolySynth`, and to WAV |
| `conductor`, `adaptive` | The musical grid as other threads read it; states, quantized changes and stingers |
| `input` | Live MIDI input and punched-in recording |

| Producing | |
|---|---|
| `project`, `transport` | The Studio document, and its prepared player |
| `mix`, `session` | 16 strips, 4 groups and 4 returns with automation and sidechains; scores and club buses printed through them |
| `bounce`, `freeze`, `resample` | Offline renders: the mix with its stems in one pass, a frozen strip, an instrument made from a render |
| `production`, `bass_bus`, `focus`, `harmony`, `cuts` | The mastering chain and offline processors for `club` sessions |
| `media` | Recorded audio on a project's tracks |
