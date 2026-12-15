# `kit.synth` — Pure-Strata Modular Synthesis, Instruments & Procedural SFX

Start with [Strata Audio Studio](../../examples/audio_studio/README.md) for the native Windows editor, factory library, portable projects and render checks.

See [Portable instruments and Instrument Studio](INSTRUMENTS.md) to design layered sounds, bind them to a score and audition the same performance in Strata3D.

Zero external dependencies, zero `kit.music` or MIDI dependency, zero heap allocations in audio render callbacks.

See the [production and audition guide](STUDIO.md) for the 80-preset bank,
modulation, wavetable editing, mixer inserts, stem printing and listening tests.

### Offline instruments in `kit.synth.club`

`club.Session.init(frames, bpm, tape_steps)` allocates stereo buses at 48 kHz.
Call `defer session.free()` once. Positions and musical lengths use sixteenths.
Pitches use MIDI note numbers. Hat decay and bow attack use seconds.
Choose `Lead.Wire`, `Lead.Smoke` or `Lead.Arc` independently of
`Accent.Relay`, `Accent.Damped` or `Accent.Piston`. Set `muted_pluck` for a softer bell.
Print a growl into the tape bus before calling `cut`, and record the hook before
`halo` reads it. See [the short render test](../../tests/synth_club.str).

## Modules
- `kit.synth.core` — Math, 12-TET/Just/Pythagorean `Tuning`, SplitMix64 white/pink/brownian `NoiseGen`, PolyBLEP & Phase Distortion `Osc`, 8-mip band-limited `WaveFrame` (with DFT single-cycle import), DAHDSR `Env`, `Lfo`, ZDF `Svf`, 4-pole `LadderFilter`, `DcBlocker`, `Smoother`, lock-free SPSC `CmdRing`.
- `kit.synth.source` — `Renderer` interface & `SynthSource` (`kit.audio.source.DataSource` bridge with exact 64-bit cursor, `read(null, n)` parity, finite/infinite streams), `AudioStats` analyzer & PCM16 WAV exporter.
- `kit.synth.fx` — 3-band `StereoEq`, ping-pong/stereo `StereoDelay`, `StereoChorus`, 4-stage `StereoPhaser`, 4-line Hadamard FDN `StereoReverb`, sidechain `Compressor`, `SafetyLimiter`, and reusable `FxRack`.
- `kit.synth.sampler` — Immutable `SampleData` (WAV loader), multi-region `SampleBank` (velocity layers, round-robin, forward/ping-pong loops, equal slice maps), `PagedStream`, and bounded 128-grain `GranularEngine` with rolling live capture & freeze.
- `kit.synth.engines` — `PolySynth` (1–64 pre-allocated voices, 80 named presets including layered basses, scanning dual oscillators and percussion, poly/mono/legato, portamento, sustain, choke groups, de-click voice stealing, text patch serialization).
- `kit.synth.motion` and `kit.synth.stack` — layered bass models, modulation routes, scanning wavetable banks, unison and four-operator FM routing.
- `kit.synth.percussion` — tunable electronic drums, cymbals and transitions.
- `kit.synth.studio` — latency-aware multiband drive, compression, dynamic EQ, transient shaping and stereo control.
- `kit.synth.graph` — Off-callback modular signal graph compiler (topological sort, zero-delay cycle rejection, positive-delay feedback loops, click-free crossfaded `Plan` hot-swap).
- `kit.synth.sfx` — Material-aware procedural impacts (`Metal`, `Pipe`, `Wood`, `Stone`, `Glass`, `Gravel`), steam hiss, 16-voice `SfxBank`, and continuous `HarbourAmbience`.

## Strata3D Engine Handoff Snippet

```strata
use kit.audio.engine as eng
use kit.audio.source_base as sb
use kit.synth.engines as seng
use kit.synth.source as ssrc

// 1. Setup (off audio thread; keep synth, src, and base pinned while snd lives)
var synth = seng.PolySynth.init(alloc, 48000, 32)
var src = ssrc.SynthSource.init(&synth) catch { return }
var base = sb.new(alloc, &src) catch { return }
let snd = eng.sound_init_from_data_source(engine, &base, eng.SOUND_FLAG_NO_SPATIALIZATION, null) catch { return }
snd.start() catch {}

// 2. Gameplay thread: lock-free control pushes (never call render_frames directly)
let _ = synth.cmd_ring.push(sc.SynthCmd { kind: sc.CmdKind.NoteOn, a: 69, x: 0.85, y: 0.0 })

// 3. Focus loss / pause:
snd.stop() catch {} // or push AllNotesOff + ramp volume

// 4. Shutdown (strict reverse order: stop/uninit sound BEFORE freeing base & synth!)
snd.uninit() catch {}
base.free()
synth.free()
```

### Mapping Physics Events (e.g. `kit.physics.pogo`) to `kit.synth.sfx`
- Map collision surface tag to `sfx.SurfaceKind` (`Metal`, `Pipe`, `Wood`, `Stone`, `Glass`, `Gravel`).
- Normalize landing/contact impulse `imp = clamp(impulse_ns / 12.0, 0.08, 1.0)` and stereo pan from listener-relative X direction.
- Call `sfx_bank.play_impact(surface, imp, object_size, pan)` (zero allocations).
