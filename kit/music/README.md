# `kit.music` — Pure-Strata Scores, Sequencer, Deterministic Generator, MIDI & Adaptive Audio

### Offline mixing in `kit.music.production`

Use `production.render(&session, out, &rides)` with a `kit.synth.club` session
and a fresh `club.bus(frames)` of matching length. Free the output with
`defer club.free_bus(out)`. The four optional `Rides` lanes automate delay send,
bass filter opening, stereo width and return level in sample frames.
`production.master(out)` processes the buffer in place and `production.write_master(out,path)`
writes a dithered stereo PCM24 WAV. Both return a success flag.
See [Black Relay](../../examples/black_relay_afterimage.str) for a full arrangement.

`kit.music.{score,sequencer,gen,midi}` have zero dependency on any synthesizer or audio device. `kit.music.{player,adaptive}` bridge scores and adaptive state machines to `kit.synth.engines.PolySynth`.

## Modules
- `kit.music.score` — Exact integer PPQ (`960` ticks/quarter), piecewise-exact tempo & meter maps (zero drift over 10+ minutes), scales/modes, deterministic swing & humanize (`kit.random.key`), `.sscore` text serialization.
- `kit.music.sequencer` — Polymetric `SeqLane` (1..64 steps, accents, ties, slides, cutoff/pan p-locks, deterministic probability), Bjorklund `euclidean_pattern`, and `emit_arp` (`Up`, `Down`, `UpDown`, `Order`, `Random`).
- `kit.music.gen` — `MusicBrief` deterministic multi-section composer using isolated per-part `kit.random.key` streams (`harmony_seed`, `bass_seed`, `melody_seed`, `counter_seed`, `drums_seed`) so locked tracks remain bit-for-bit identical when regenerating a single part.
- `kit.music.midi` — Standard MIDI File (SMF) Type 1 export (`export_smf`) and Type 0/1 import (`import_smf`) with bounds-checked VLQ decoding and malformed-file rejection.
- `kit.music.adaptive` — `AdaptivePlayer` with 5 states (`Calm`, `Explore`, `Tension`, `Action`, `Victory`), quantized transitions (`Immediate`, `NextBeat`, `NextBar`, `NextPhrase`), stingers, 6 additive pre-master layers, and 100% cadence independence (30/60/120/144 Hz bit-identical).
- `kit.music.player` — Sample-accurate score-to-`PolySynth` renderer with per-track stem masks and WAV export.
