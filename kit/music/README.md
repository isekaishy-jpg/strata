# `kit.music` — Pure-Strata Scores, Sequencer, Deterministic Generator, MIDI & Adaptive Audio

Start with [Strata Audio Studio](../../examples/audio_studio/README.md) for the native Windows editor, factory library, portable projects and render checks.

See [Portable instruments and Instrument Studio](../synth/INSTRUMENTS.md) to design layered sounds, bind them to a score and audition the same performance in Strata3D.

The [production and audition guide](../synth/STUDIO.md) covers shared banks, articulation,
routing, automation, stem export and the matched bass comparisons.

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
4. In Strata3D, register `Music.production`, start it with `Music.play`, then send `Music.section` and `Music.score_macro`. For a spatial event call `procedural.event_at` with a checked `kit.sfx.event.Event` and its asset directory. `adjust_event`, `finish` and `retrigger` send commands through the live voice queue. See `tools/src/music_checks.str` in Strata3D for a complete scene and ownership order.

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
- `kit.music.score` — Exact integer PPQ (`960` ticks/quarter), piecewise-exact tempo & meter maps (zero drift over 10+ minutes), scales/modes, deterministic swing & humanize (`kit.random.key`), `.sscore` text serialization.
- `kit.music.sequencer` — Polymetric `SeqLane` (1..64 steps, accents, ties, slides, cutoff/pan p-locks, deterministic probability), Bjorklund `euclidean_pattern`, and `emit_arp` (`Up`, `Down`, `UpDown`, `Order`, `Random`).
- `kit.music.gen` — `MusicBrief` deterministic multi-section composer using isolated per-part `kit.random.key` streams (`harmony_seed`, `bass_seed`, `melody_seed`, `counter_seed`, `drums_seed`) so locked tracks remain bit-for-bit identical when regenerating a single part.
- `kit.music.midi` — Standard MIDI File (SMF) Type 1 export (`export_smf`) and Type 0/1 import (`import_smf`) with bounds-checked VLQ decoding and malformed-file rejection.
- `kit.music.adaptive` — `AdaptivePlayer` with 5 states (`Calm`, `Explore`, `Tension`, `Action`, `Victory`), quantized transitions (`Immediate`, `NextBeat`, `NextBar`, `NextPhrase`), stingers, 6 additive pre-master layers, and 100% cadence independence (30/60/120/144 Hz bit-identical).
- `kit.music.performance` — shared patch bank and per-note control resolution for offline and live playback.
- `kit.music.mix` — 16 strips, four groups, four returns, automation, sidechains and compensated studio inserts.
- `kit.music.session` — score and club bus bridge with simultaneous strip, group and return prints.
- `kit.music.player` — Sample-accurate score-to-`PolySynth` renderer with per-track stem masks and WAV export.
