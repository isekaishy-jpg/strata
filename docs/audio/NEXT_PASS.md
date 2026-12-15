# Strata audio development · Next pass

**Primary goal** — make it possible to design an instrument with a distinct identity, play it expressively over its useful range, and keep that behavior through editing, arranging, export and game playback.

This is a proposed implementation queue for the shared Strata kits, native Audio Studio and the Strata3D audio host. The 108 checkboxes track changes to those systems. The [instrument checks](#instrument-checks) are optional ways to hear the changes. A particular patch, bank, recording, demo, song, benchmark suite or report is never a prerequisite for developing the next capability. Keep verification proportional to the change and use existing material first.

## Start here

For a developer focused on instrument quality, start with **P01 → P02**, then **V03 → V02**, then **V01 → V04**. Those three pairs cover phrasing, touch and bass definition. In parallel where practical, fix **D01–D03**, **S01** and **G01**. Begin **A01** with the first control that needs it. Extend the common model through actual engine work. No preliminary framework rewrite is necessary.

| First problem | Change the shared behavior | Quick way to tell |
| --- | --- | --- |
| A line breaks when a finger lifts | Keep held keys separate from the currently sounding voice. Preserve pressure and choose glide and retrigger behavior independently. | Hold C, press G, release G. C should return under the selected priority rule. Repeat with a deliberate gap. |
| Soft and hard notes differ mostly in loudness | Give the strike, modulator and sustained body independent envelopes and velocity response. | Play the same chord softly and firmly. Match playback loudness after recording and listen for a different onset and overtone balance. |
| An industrial bass loses its center under processing | Control phase, tuning and voice reset. Route the sub around midrange distortion, account for latency and constrain stereo spread by frequency. | Sweep drive under a held low note. Check the isolated fundamental, mono sum and timing against a kick. |
| A knob is technically connected but musically ineffective | Resolve a macro to meaningful ranges across operators, filters and inserts. Show the actual value and the source of any override. | Compare multiple points through a sweep at two velocities. Check where the response saturates or disappears. |
| Layers sound like unrelated instruments | Let the designer share one gesture while adjusting each layer’s onset, response, tuning, damping and release. | Play a short attack, a held note and a key release. Mute each layer to identify which part of the sound it contributes. |
| A sampled instrument breaks under a pedal or long note | Keep readers independent and blend zones inside a musical layer. Treat key-up, pedal movement and damper motion as separate events. | Hold one take while two new strikes read distant positions. Listen through a pedal change and inspect cache misses. |

### How to read the queue

- **Wave 1** addresses immediate playing and correctness problems. **Wave 2** deepens the engines and editable instrument architecture. **Wave 3** connects expressive performances, more realistic sources and production workflows. **Wave 4** tackles long-session and deployment limits. These are suggested starting points inside this pass. Start a later item whenever its actual inputs are ready.
- **Fix** addresses broken or misleading behavior. **Mature** develops an existing capability. **Build** adds a new one. The small set of IDs in parentheses identifies the related implementation dependencies. The item after the dash describes observable behavior, including a proposed check where useful.
- **Track capability by scope.** A local correction is ready when it works in the relevant playback path and has a focused regression check. A new user-adjustable parameter also needs a working edit path, meaningful defaults and recall. Test shared behavior in each affected host. Allow one experimental sound to stay rough while the underlying work progresses.
- **Avoid collateral changes.** Keep previously approved music and factory definitions loadable. When a correction audibly changes older material, expose the improved behavior through an explicit revision or migration and keep a legacy playback path. Use the three existing reference WAVs when a change reaches those legacy engines.

## Engineering decisions

1. **Keep the render path bounded.** Editable definitions own names and dependencies. Preparation resolves IDs, validates routing, estimates resources and builds immutable data. A player owns mutable state. The game and Studio enqueue timed commands. Keep allocation, decoder setup, directory walks, graph compilation and logging off the audio callback.
2. **Make data flow in one direction.** A source supplies audio. Excitation, resonators, filters, envelopes and processors should be usable from an instrument or an event when appropriate. Keep the DSP below the editor and game host. Preserve the language’s acyclic module structure by extracting small shared contracts before adding cross-kit imports.
3. **Share parameter meaning.** Parameter identity must survive reordering and renaming. Keep the saved base, automation, live gesture, modulation and final limits distinguishable. Resolve the combination rule per parameter. Show it to the editor and test both offset and absolute control. Avoid another collection of parallel integer tables.
4. **Preserve timing intentionally.** Separate a musical delay or pre-delay from processing latency. Align dry and parallel signals where they are meant to coincide. Treat key response, transport lookahead, audio device buffering and disk prefetch as separate budgets.
5. **Preserve creative intent.** Differentiate one-shot, sustained and physically driven sounds. Sustain should affect the damper independently of a finger lifting. Speed should not automatically transpose every sound. A group of loud layers should not win a comparison simply by being louder.

## Verified starting points

These observations came from the preceding local capability review. They are specific to its fixtures. Reproduce them at the point of change. They are not universal performance targets.

| ID | Observation | Desired behavior |
| --- | --- | --- |
| P01 | Mirage dropped the lower key after releasing the overlapping upper key. | Defined note priority and return behavior, scoped to each part. |
| R01 | A track named `Hall "A" Piano` could save and fail to reopen. | Round-trip accepted names and never publish an invalid replacement. |
| R02, R03 | Two overlapping notes returned as one. A separate test lost slide, accent, bend, pan, macro endpoint, a marker and a meter change. | Preserve all native data. Transfer standard MIDI events where possible and disclose unavoidable external losses. |
| D01 | At 1 kHz, +12 and −12 dB bell settings measured +9.27 and −5.67 dB. | Calibrated center gain with independent bandwidth. |
| D02 | At zero semitones, a 50 ms window and 50% mix almost nulled 12 kHz. Fully wet measured unity. | Neutral shift is neutral across the mix range. |
| D03 | A 100 ms impulse recording with 250 ms fully wet delay returned 4,800 frames of silence. | Preserve intentional crops and allow complete effect tails. |
| S01 | Two readers on pages 1 and 4 lost 25,231 of 38,400 reads. Pages 1 and 2 lost none. | Remove the slot collision. Miss counts vary with scheduling. |
| A03, V02 | All 18 previews restarted identically and all 44 macros changed samples. Ember Drive’s full-range difference was −73.65 dB relative to its starting signal. | A timbre control has a useful range in context. A null difference alone cannot establish musical value. |
| F01 | Eight cue types produced identical signals at 600 and 3,000 Hz. Impact size saturates at 480 Hz for five materials. | Source-specific controls, useful ranges and no misleading inactive sliders. |
| G01 | The first and last of 32 short automatic events still reported playing after a second of rendering. | Automatic effects retire. Persistent emitters remain explicitly retriggerable. |
| G03, G04 | For four seconds of Foundry, median render times were 2,881 ms normally, 2,831 ms with mixer mutes and 484 ms with score tracks disabled. | Skip work where safe. Preserve detector inputs and audible tails. |
| G05, G06 | The buffered device runs completed cleanly after tuning. The direct profile still exceeded 5.33 ms in 196 of 6,487 blocks. | Budget the game callback and interactive playing separately from buffered playback. |

## Work areas

| Area | Tasks | Start with |
| --- | ---: | --- |
| [Playing behavior and expressive control](#p-playing-behavior-and-expressive-control) | 8 | P01, P02, P03 |
| [Tone generation, playing dynamics and timbre](#v-tone-generation-playing-dynamics-and-timbre) | 14 | V01, V02, V03, V04, V05 |
| [Instrument architecture and parameters](#a-instrument-architecture-and-parameters) | 8 | A01, A02, A03 |
| [Acoustic behavior, percussion and shared material models](#b-acoustic-behavior-percussion-and-shared-material-models) | 8 | B01 |
| [Sampling, time control and recorded sources](#s-sampling-time-control-and-recorded-sources) | 11 | S01, S02 |
| [DSP accuracy, latency and processing quality](#d-dsp-accuracy-latency-and-processing-quality) | 12 | D01, D02, D03 |
| [Native instrument and recording workflow](#u-native-instrument-and-recording-workflow) | 11 | U01, U02 |
| [Recall, schema and interchangeable assets](#r-recall-schema-and-interchangeable-assets) | 7 | R01, R02, R04 |
| [Composition, multitrack production and adaptive playback](#m-composition-multitrack-production-and-adaptive-playback) | 11 | M01 |
| [Procedural sound and event composition](#f-procedural-sound-and-event-composition) | 9 | F01 |
| [Runtime, scheduling and game integration](#g-runtime-scheduling-and-game-integration) | 9 | G01, G02, G03 |

**Total** · 108 changes. Wave 1 contains 27 · Wave 2 contains 46 · Wave 3 contains 30 · Wave 4 contains 5.

### P. Playing behavior and expressive control

Start in [kit/synth/engines.str](../../kit/synth/engines.str), [kit/synth/voice.str](../../kit/synth/voice.str), [kit/music/timeline.str](../../kit/music/timeline.str), [kit/music/performance.str](../../kit/music/performance.str), [examples/audio_studio/src/host.str](../../examples/audio_studio/src/host.str).

#### Wave 1 · P

- [ ] **P01 · Fix** Track held notes per part and layer group — Mirage plays C, then G, then returns to C when G lifts. Test reversed releases, repeated note IDs, velocity-zero note-on, same pitch on another track, pedal and all-notes-off.
- [ ] **P02 · Mature** Separate key priority, glide, envelope restart and outgoing slides (P01) — Offer last, high and low priority, overlap-only glide, constant-rate or constant-time travel and envelope reset choices. Check held trill, gap, deliberate slide and detached attacks. Retain legacy playback settings.
- [ ] **P03 · Mature** Make voice stealing and retriggering musically consistent (P01) — Exercise a four-layer instrument at and beyond the voice budget. Keep sibling voices together, avoid orphan releases and discontinuities, expose stolen note counts and verify deterministic ordering.

#### Wave 2 · P

- [ ] **P04 · Build** Carry stable performance IDs and per-note expression through a score (P01, R01) — Record, save, reopen and render pitch, pressure, timbre, release velocity, articulation and note length on two overlapping notes with different envelopes. Match the original performance within the declared timing resolution.
- [ ] **P05 · Mature** Model pedal depth, key-up and damper state independently (P04) — A held chord can be repedaled. Repeated keys release the correct voice and trigger mechanical layers once. Define behavior when the current deferred queue fills. Exercise sustain, half pedal, soft pedal and sostenuto.
- [ ] **P06 · Build** Add articulation groups and legato transition rules (P04) — Support exclusive and additive articulations, keyswitches, velocity conditions and interval-sensitive transitions. Switch Rosin from bow to pluck without the unintended bow layer. Remember the original articulation at note-off.
- [ ] **P07 · Build** Expose velocity curves and pitch response per source (P04) — Soft notes can change color independently of level. Override key tracking, tuning and bend range per zone. Render a chromatic scale and velocity staircase with no unintended pitch jumps or double attacks.

#### Wave 3 · P

- [ ] **P08 · Build** Timestamp live MIDI and controller input (P04, U01) — Provide device selection, hot detach, channel mapping, pressure, wheel, pitch, sustain and independent per-note bends. Replay a captured event log through Studio and the kit. A device disconnect cannot strand a key.

### V. Tone generation, playing dynamics and timbre

Start in [kit/synth/voice.str](../../kit/synth/voice.str), [kit/synth/stack.str](../../kit/synth/stack.str), [kit/synth/motion.str](../../kit/synth/motion.str), [kit/synth/core.str](../../kit/synth/core.str), [kit/synth/graph.str](../../kit/synth/graph.str), [kit/synth/patch.str](../../kit/synth/patch.str).

#### Wave 1 · V

- [ ] **V01 · Mature** Control oscillator phase, tuning, drift and unison explicitly — Offer free-running, reset, seeded random and legato-preserving phase. Separate static detune, pitch drift, per-voice spread and phase spread. Repeated bass attacks are stable by choice. Mono summing a wide chord preserves the intended center.
- [ ] **V02 · Mature** Give FM operators independent amplitude and modulation behavior — Separate carrier level from modulation index. Support operator attack, hold, decay, sustain, release, curves, key and velocity scaling, fixed Hz or ratio and fine offset. Changing strike brightness need not raise sustain level.
- [ ] **V03 · Mature** Replace uniform envelope behavior with responsive segments — Provide time and beat modes, per-segment curvature, hold, retrigger from zero or current value, release from the actual level and optional loops. Test a 2 ms pluck, rapid repeated key, slow swell and interrupted release.
- [ ] **V04 · Mature** Preserve low fundamentals through complex synthesis (V01) — Support independently tuned sub oscillators, phase relation, crossover and mono placement. Split the sub before nonlinear processing and account for technical delay on recombination. A drive sweep can add harmonics without detuning the fundamental.
- [ ] **V05 · Mature** Expand modulation beyond one shared motion pattern (A02, V03) — Provide multiple per-note or common LFOs with retrigger modes, delay, fade, tempo ratios, phase, sample-and-hold, seeded random drift, slew and envelope followers. Support via modulation and bipolar depth without steps at loop boundaries.

#### Wave 2 · V

- [ ] **V06 · Mature** Correct oscillator aliasing under demanding modulation (V01) — Band-limit sync resets, pulse edges, phase distortion, warp, phase modulation and modulated unison. Choose table levels from effective phase speed. Compare against high-rate renders over a chromatic sweep and a fast bend.
- [ ] **V07 · Mature** Make the FM matrix fully playable (V02, A02) — Modulate individual edges, carrier mix and per-operator feedback, define feedback delay and bound runaway levels. Preserve phase through a legato change. Keep quiet modulators adjustable without changing unrelated operators.
- [ ] **V08 · Build** Build a reusable wavetable preparation path (V01, V06) — Import unequal cycles with pitch and seam checks, align phase and level, remove DC, interpolate spectra and prepare band-limited levels. Scanning and pitch bends should avoid clicks and unintended level collapse.
- [ ] **V09 · Build** Make filter routing independent of the source engine (A02, V03) — Offer per-source and shared filtering, serial and parallel paths, selectable slopes, multimode blends, key tracking, envelope depth and pre/post drive. Compare the same cutoff modulation on FM, PCM, graph and Stack sources.
- [ ] **V10 · Mature** Improve the sound of resonant and nonlinear filters (V09) — Calibrate cutoff and resonance over rates, add controllable input saturation, passband compensation and bounded self-oscillation where intended. Test smooth cutoff sweeps, accented notes and fast modulation near instability.
- [ ] **V11 · Build** Add quality control for FM and nonlinear oscillator interactions (V02, V06) — Expose oversampling at the voice or nonlinear subgraph where aliasing originates. Account for cost per voice and delay. A high-register chord remains stable during an index or sync sweep.

#### Wave 3 · V

- [ ] **V12 · Mature** Make additive and spectral voices editable over time (V03, V08) — Control partial ratios, phase, level, inharmonicity, noise content and decay by partial group. Morph between spectra with consistent phase and loudness. Preserve a short attack separately from the sustained spectrum.
- [ ] **V13 · Build** Support a reusable formant and noise-excitation path (V05, V09) — Blend pitched excitation, filtered noise and moving formants with separate consonant and vowel envelopes. Preserve intelligible movement over transposition without transposing every resonance with the key.
- [ ] **V14 · Mature** Make layered variation repeatable and musically correlated (A05, V05) — Assign independent seeds to tuning, attack time, source choice and stereo placement. Link player-level drift across related layers while keeping attacks individual. Reordering a layer leaves unrelated variations stable.

### A. Instrument architecture and parameters

Start in [kit/synth/parameters.str](../../kit/synth/parameters.str), [kit/synth/instrument.str](../../kit/synth/instrument.str), [kit/synth/voice.str](../../kit/synth/voice.str), [kit/synth/patch_io.str](../../kit/synth/patch_io.str), [kit/dsp/chain.str](../../kit/dsp/chain.str).

#### Wave 1 · A

- [ ] **A01 · Mature** Unify parameter descriptions across voices, modulation and inserts — Start with cutoff, FM amount, EQ and drive. Define stable ID, unit, default, valid range, mapping, scope, smoothing, rate and support in one place. Studio and the loaders agree without independent arrays of names and defaults.
- [ ] **A02 · Build** Resolve typed modulation and automation bindings at prepare time (A01) — Resolve paths to compact handles with no string work on the render thread. Reordering layers, operators or inserts retains the intended targets. Unsupported routes name the failing source and destination.
- [ ] **A03 · Mature** Give macros control over timbre at every stage (A02) — Map a single macro to multiple signed, curved or split ranges including layer and instrument insert parameters. Distinguish absolute values from offsets. Avoid parameter jumps when returning from live control to automation.

#### Wave 2 · A

- [ ] **A04 · Mature** Separate instrument definitions, compiled programs and voice state (A02) — Share immutable tables, sample data and routing plans. Give each performance independent phase, random streams, held keys, round robin, controller and DSP state. Two players can share a definition without influencing each other.
- [ ] **A05 · Build** Support independent reusable layer and region groups (A04) — Move beyond the four fixed layer and macro slots with bounded prepared layouts. Budget voices per group, define stale binding errors and allow independent per-layer gain, pan, tuning, delay, output, sends and key ranges.
- [ ] **A06 · Mature** Make source, modulation and FX routing inspectable (A03, A05) — Solo any layer pre- or post-processing. Trace a macro to the affected control and current value. Warn on zero-depth, disconnected, permanently clamped and unsupported routes. Respect intentional velocity, pedal and key conditions.
- [ ] **A07 · Build** Support safe edits to active programs (A04) — Update continuous values in place. Swap structural changes at a block boundary, preserving held notes on the old program until release or a defined crossfade. Reclaim obsolete state off the render thread.

#### Wave 3 · A

- [ ] **A08 · Mature** Unify the modular graph and authored instrument path (A04, A02) — Expose typed audio and control ports, table sources, modulation, feedback with explicit positive delays and bounded storage. Reject algebraic cycles and invalid channel counts. A graph voice can use the same routing and expression as built-in engines.

### B. Acoustic behavior, percussion and shared material models

Start in [kit/dsp/material.str](../../kit/dsp/material.str), [kit/synth/percussion.str](../../kit/synth/percussion.str), [kit/synth/sfx.str](../../kit/synth/sfx.str), [kit/synth/voice.str](../../kit/synth/voice.str).

#### Wave 1 · B

- [ ] **B01 · Mature** Separate contact, pitch body, noise and tail in percussion — Let velocity and articulation alter pitch contour, hardness, damping and spectral balance independently. Kick pitch settles on the requested fundamental. Low velocity snare strokes retain a distinct body.

#### Wave 2 · B

- [ ] **B02 · Build** Separate exciter, resonator, pickup and environment (A04) — Share a bounded resonant body between a mallet note, a string and an impact. Accept impulses, noise, friction and a sample as excitation. Preserve tuning when changing exciter or pickup position.
- [ ] **B03 · Mature** Develop coupled plucked and struck strings (B02) — Model pick position, stiffness, dispersion, multiple courses, damping, bridge coupling and sympathetic modes. Verify decay and tuning at low, middle and high keys. Stopping one course need not kill the body.
- [ ] **B04 · Mature** Give bowed strings independent articulation and continuous control (B02, P06) — Bow position, speed, pressure, friction and direction shape onset and sustain. Add controllable vibrato onset and bow changes. Distinguish détaché, legato, tremolo and pizzicato under the same score.

#### Wave 3 · B

- [ ] **B05 · Build** Differentiate reed, lip and air-column response (B02, P07) — Provide separate pressure thresholds, bore loss, register changes, breath noise and embouchure response. A crescendo changes register stability and overtone balance while remaining tunable.

#### Wave 2 · B

- [ ] **B06 · Mature** Make drum and cymbal articulation coherent across a kit (B01, S05) — Add open, half-open, closed and pedal states, directed choke rules, rim and center strikes, variation and shared room sends. A rapid roll avoids identical hits and abrupt choke clicks.

#### Wave 3 · B

- [ ] **B07 · Mature** Connect piano excitation, string response and pedal state (B03, S06) — Model or sample the hammer, damper, key return and shared resonance separately. Pedal position changes damping and sympathetic response. Support both synthetic and legitimately sourced recorded instruments.
- [ ] **B08 · Build** Make playable ensembles from independent performers (B02, V14) — Model section size, seating, timing, vibrato, tuning and bow or breath variation with bounded spread and seeds. Compare unison, divisi and mono output for unstable tuning or loss of the center.

### S. Sampling, time control and recorded sources

Start in [kit/audio/sample_stream.str](../../kit/audio/sample_stream.str), [kit/audio/resource.str](../../kit/audio/resource.str), [kit/audio/bandlimit.str](../../kit/audio/bandlimit.str), [kit/synth/sampler.str](../../kit/synth/sampler.str), [kit/dsp/recording.str](../../kit/dsp/recording.str).

#### Wave 1 · S

- [ ] **S01 · Fix** Keep simultaneous readers from evicting each other — Replace direct slot assignment with bounded page ownership and reader tracking. The paced pages 1+4 and 1+2 cases both read all 38,400 expected values after warm-up. A reader never waits for disk or overwrites a pinned page.
- [ ] **S02 · Mature** Share streaming work and make starvation recoverable (S01) — Use a bounded worker queue, per-reader hints, seek cancellation, bidirectional lookahead and loop prefetch. Reserve attacks. Expose late and dropped reads. A forced disk stall gives a bounded fade and recovery without blocking the audio thread.

#### Wave 2 · S

- [ ] **S03 · Mature** Share long recordings safely across players and exports (S02, A04) — Use immutable asset IDs and separate reader state. Cache by content and decode settings. Support bounded offline reads independent of live playback. Verify a long source plays and exports without requiring a resident copy per instrument.
- [ ] **S04 · Mature** Make playback consistent across resident, streamed and sliced PCM (S01) — Handle fractional loop boundaries, interpolation guards, forward and reverse crossfades, ping-pong turns, very short slices and release loops. Compare resident and disk-backed reads across a seam at multiple playback ratios.
- [ ] **S05 · Build** Allow overlapping sample regions within one musical layer (A05) — Separate exclusive selection, crossfaded neighbors, simultaneous groups and round robin. Give each region tuning, offset, loop, pan, level, filter and an envelope. A velocity blend no longer consumes a synth layer per dynamic.
- [ ] **S06 · Mature** Add release, mechanical and alternate sample behavior (S05, P05) — Select release by duration, key-up speed and pedal state. Support weighted choices, round robin per zone and no immediate repeat. Keep linked stereo and multi-mic recordings in phase and choose the same take at each mic.
- [ ] **S07 · Build** Improve sample preparation and mapping (S04) — Expose root pitch and confidence, transient and silence detection, loop candidate scoring and seam audition at several transpositions. Keep user overrides and never destructively trim the source during analysis.
- [ ] **S08 · Mature** Expand grain scheduling and control (S04, V05) — Provide individual grain windows, density, overlap, direction, independent scan and pitch, freeze, position envelopes, pan distributions and deterministic scatter. Prevent clicks and loudness surges as density changes.

#### Wave 3 · S

- [ ] **S09 · Build** Separate time stretching from granular texture synthesis (S07, S08) — Offer transient-preserving rhythmic warp and a sustained-source mode. Preserve pitch at different tempos, support beat anchors and stereo coherence, and carry real processing latency through the mixer.
- [ ] **S10 · Build** Support batch mapping and sample provenance (R05, S07) — Map key and velocity from filenames or explicit manifests. Detect holes, conflicting regions, missing roots, inconsistent channels and duplicated takes. Track origin, permitted uses and source hashes for shipped recordings.
- [ ] **S11 · Build** Make resampling reusable as an instrument source (S03, D03) — Capture a voice, layer, group, return or event with optional tail, key, velocity and tuning metadata. Rebuild a set of sampled notes from its source definition with deterministic seeds. Keep the editable source.

### D. DSP accuracy, latency and processing quality

Start in [kit/dsp/chain.str](../../kit/dsp/chain.str), [kit/dsp/recording.str](../../kit/dsp/recording.str), [kit/synth/studio.str](../../kit/synth/studio.str), [kit/music/mix.str](../../kit/music/mix.str).

#### Wave 1 · D

- [ ] **D01 · Fix** Calibrate the bell EQ and separate bandwidth — At 1 kHz and 48 kHz measure ±12 dB center gain within 0.25 dB after settling. Sweep Q and frequency, test 0 dB unity and automation. Preserve the legacy path for prior projects.
- [ ] **D02 · Fix** Make zero-shift pitch processing neutral — At zero semitones with a 50 ms window, verify a flat dry/wet sweep at 1, 5 and 12 kHz. Match phase after stated latency. Check moving across zero and switching bypass without discontinuity. Preserve the legacy path for prior projects.
- [ ] **D03 · Fix** Keep recording effects audible beyond the selection — Offer crop, fixed extension, bounded auto tail and loop-wrap policies. A fully wet 250 ms echo on a 100 ms impulse appears in extended output. Show the resulting bounds in preview and export.

#### Wave 2 · D

- [ ] **D04 · Build** Declare, accumulate and compensate processing latency (D02, A01) — Align technical delays across parallel branches, layers, groups and returns. Preserve creative echo timing. Compare impulse positions and dry nulls after reordering, linked processing and bypass.
- [ ] **D05 · Mature** Carry oversampling into shared tape, fold and diode inserts (D04) — Offer selectable quality for live and offline use. Compare 1×, 2× and 4× on the same hot tone and transient, log alias energy, latency and cost. Check linked wet paths and an automated drive sweep.
- [ ] **D06 · Build** Expand filtering and EQ for actual mixing (A01, D01) — Implement shelves, adjustable bell Q, slope options, mid/side placement and optional dynamic bands. Overlay calculated and measured responses. Check extreme frequencies, automation and gain-matched bypass.
- [ ] **D07 · Build** Give dynamics independent detector controls (A01, D04) — Add attack, release, knee, range, makeup, RMS or peak detection, sidechain filtering and gain reduction metering. A kick ducks bass without a second unintended compressor or audible key leakage.

#### Wave 3 · D

- [ ] **D08 · Build** Add lookahead limiting and calibrated export metering (D04, D07) — Measure reconstructed peaks and gated loudness against known fixtures. Exercise intersample peaks, short effects, silence, mono fold-down and multichannel-to-stereo paths. Report overs before quantization.
- [ ] **D09 · Build** Expand musical time and modulation effects (A01, D04) — Implement synchronized stereo and multitap delay, feedback filtering, ducking, flanger, phaser and ensemble with tempo ramps. Check repeat spacing, bounded feedback, mono and changing delay time.
- [ ] **D10 · Build** Add spatial processors and convolution (D03, D04) — Separate early reflections, late field, predelay, damping and width. Load a stereo impulse response, compare the result to direct convolution, and account for partition latency and the complete tail.

#### Wave 4 · D

- [ ] **D11 · Build** Create a reusable multiband and parallel processing rack (D06, D07) — Support independent band chains, sidechain sources, parallel gain and polarity. Demonstrate unity reconstruction, preserve routing after save and detect accidental feedback before rendering.
- [ ] **D12 · Mature** Finish the mastering and delivery path (D08, D10) — Render level-matched references and an explicitly targeted master, audition mono, dither integer formats once and export float taps. Save target, quality, peak and loudness measurements with the job.

### U. Native instrument and recording workflow

Start in [examples/audio_studio/src/session.str](../../examples/audio_studio/src/session.str), [examples/audio_studio/src/actions.str](../../examples/audio_studio/src/actions.str), [examples/audio_studio/src/panel.str](../../examples/audio_studio/src/panel.str), [examples/audio_studio/src/host.str](../../examples/audio_studio/src/host.str).

#### Wave 1 · U

- [ ] **U01 · Mature** Make a patch editable without losing the musical context — Keep the phrase and position while moving continuous controls. Provide layer solo, mute, dry, processed, gain trim, mono and level-matched A/B on a common playhead. Preview must not rewrite the current project or normalize away dynamics.
- [ ] **U02 · Build** Generate accurate controls for each source and processor (A01) — Use the parameter definitions for names, ranges, fine adjustment, units, reset and value entry. Hide inactive controls and indicate when a lane overrides a setting. Eliminate parallel editor defaults and labels.

#### Wave 2 · U

- [ ] **U03 · Build** Author an instrument from an empty patch in native Studio (U02, A05, A07) — Add, replace, duplicate and reorder layers, change engines, set key and velocity coverage, route to buses, assign macros and save a variation with matching audition material. Editing one layer leaves others intact.
- [ ] **U04 · Build** Edit envelopes, modulation and mappings visually (U02, V05) — Drag time and depth with precise numeric entry, show actual modulation around a base value and inspect a source-to-target path. Audition a held note through changes, undo and reopen.
- [ ] **U05 · Build** Edit the oscillator and FM signal paths (U02, V07, V08) — Expose A/B table frames, harmonic content, phase, unison and sync. Provide operator nodes and an FM matrix with audible carrier indication and safe feedback editing. Inspect the output spectrum before effects.
- [ ] **U06 · Build** Map samples graphically by key and velocity (U02, S05) — Audition zones in place, highlight triggered takes and overlaps, drag boundaries and crossfades, assign release layers and correct tuning without editing text. Show missing coverage and duplicate samples.
- [ ] **U07 · Mature** Make waveform editing non-destructive (D03, S07) — Add sample-accurate zoom, snapping, trim handles, loop audition, fades, reversible processing and a persistent edit list. Compare against original PCM. Preserve edits independently from the rendered derivative.

#### Wave 3 · U

- [ ] **U08 · Build** Record through the existing capture, duplex and loopback devices (U07) — Expose input device, channels, monitoring, armed state, latency compensation, take management and dropout indication. Handle rates and disconnects. Distinguish device capture from internal resampling.
- [ ] **U09 · Build** Expose modular synthesis as an editable graph (A08, U04) — Connect sources, filters, signals, controllers and delays, visualize type mismatches and reject invalid cycles before publishing. Keep the last valid sound playing while an edit is incomplete.
- [ ] **U10 · Mature** Improve restoration and spectral editing (U07, D06) — Select a noise profile separately from the render selection, audition removed material, remove isolated clicks and hum and preserve attacks. Support spectral selection and repeatable batch operations.
- [ ] **U11 · Mature** Make a growing sound library manageable (R06, U03) — Search by family, role, articulation and tags. Compare favorites at a common level. Inspect dependencies, relink missing assets and create a variant with independent ID and parent history.

### R. Recall, schema and interchangeable assets

Start in [kit/music/score.str](../../kit/music/score.str), [kit/music/project.str](../../kit/music/project.str), [kit/music/midi.str](../../kit/music/midi.str), [kit/synth/archive.str](../../kit/synth/archive.str), [kit/synth/catalog.str](../../kit/synth/catalog.str).

#### Wave 1 · R

- [ ] **R01 · Fix** Share reversible string encoding and validate saves before replacement — Round-trip embedded quotes, Unicode, empty names, backslashes and supported whitespace across project, score and editor history. The Hall "A" Piano case must reopen. A rejected save leaves the previous file intact.
- [ ] **R02 · Fix** Repair MIDI note pairing — Track active onsets by port or track, channel and key with a documented same-key pairing policy. Preserve both 0–960 and 480–1440 notes. Include running status, velocity zero and cross-channel unison.

#### Wave 2 · R

- [ ] **R03 · Mature** Preserve MIDI performance and conductor data (R02, P04) — Round-trip tempo and meter changes, markers, expression, pedal and pitch events. Use standard messages where possible. Match private metadata to stable notes conservatively after external edits. Warn about loss when unrepresentable.

#### Wave 1 · R

- [ ] **R04 · Build** Keep earlier patch and project behavior available as engines evolve — Resolve an explicit revision per sound and processor. Old bindings stay stable while an editor can opt a single instance into a new version.

#### Wave 2 · R

- [ ] **R05 · Mature** Resolve dependencies with a portable asset manifest (R01, R04) — Hash local patches, tables, recordings, clips and event dependencies. Deduplicate identical content. Move a bundle to a clean machine, disconnect factory assets and verify all routes. Diagnose a missing or conflicting file before playback.
- [ ] **R06 · Mature** Make variations independent and auditable (R05) — Save a modified voice, layer combination, labels, macro defaults, optional audition phrase and mappings together. Move it to a fresh library, edit it again and confirm the parent is unchanged.

#### Wave 3 · R

- [ ] **R07 · Mature** Make migrations, history and recovery use the same document model (R05) — Support transactional undo across note, event, sample, chain and instrument edits. Load older fixtures, fail mid-write, recover an unsaved change and confirm original assets survive.

### M. Composition, multitrack production and adaptive playback

Start in [kit/music/score.str](../../kit/music/score.str), [kit/music/arrangement.str](../../kit/music/arrangement.str), [kit/music/project.str](../../kit/music/project.str), [kit/music/bounce.str](../../kit/music/bounce.str), [kit/music/transport.str](../../kit/music/transport.str), [examples/audio_studio/src](../../examples/audio_studio/src).

#### Wave 1 · M

- [ ] **M01 · Fix** Use one meter-aware musical grid everywhere — Use the score PPQ and meter map for entry, navigation, clip repetition, automation and section boundaries. Test 3/4 to 7/8, pickup measures, tempo changes and PPQ not divisible by four. Prevent cumulative rounding drift.

#### Wave 2 · M

- [ ] **M02 · Build** Navigate and edit actual note ranges (M01) — Add a draggable playhead, seek, loop selection, zoom, snapping, note move and resize, multi-selection, duplication, transpose, velocity tools and reversible quantization. Preserve off-grid notes and overlapping pitches.
- [ ] **M03 · Build** Expose performance editing and musical automation (M02, P04, A02) — Edit bends, dynamics, pressure, articulations, slide destinations, pedal, tempo and groove. Draw, select and reshape multiple automation points including held and curved segments. Editing one target preserves other lanes.
- [ ] **M04 · Mature** Make clips reusable with local variations (M01, A02) — Separate source from instance. Place linked and detached copies, crop, transpose, vary repeat endings and alter local automation. Preserve incoming note and curve semantics at edges. Guard against recursive expansion and quadratic scans.

#### Wave 3 · M

- [ ] **M05 · Build** Support recorded audio beside instrument tracks (M04, U07) — Reference original takes with offsets, non-destructive gain, fades, crossfades, looping and optional tempo anchors. Route through the same mixer and retain source offsets after relocation.
- [ ] **M06 · Build** Record performances without destroying the original (P08, M03) — Provide count-in, punch in/out, loop takes, overdub, replace, take comparison and quantized or unquantized playback. Align expressive events with the heard timeline under playback lookahead.
- [ ] **M07 · Mature** Complete mixer control and automation (M03, D04) — Expose independent group and return processing, pre/post sends, sidechain and detector routing, gain reduction, delay status, automation read/write/touch and compensated parallel branches. Reject illegal routing before swapping.
- [ ] **M08 · Mature** Define musical behavior on seek and adaptive jumps (M04, P04) — Reconstruct controller and pedal state at the destination. Offer tied-note continuation, retrigger, cut or release policies, with tails, preroll, synchronized stingers and crossfades. Verify transitions across tempo and meter changes.
- [ ] **M09 · Build** Freeze expensive tracks and restore editable sources (G04, R05) — Cache by notes, tempo, samples, insert state and relevant dependencies. A changed sidechain invalidates the right render. Unfreeze restores the source exactly and avoids stale mixes.

#### Wave 4 · M

- [ ] **M10 · Mature** Keep long sessions usable during editing and delivery (M05, M07, R07) — Render from a consistent snapshot in the background. Provide progress and cancel, distinguish stage taps from additive stems, handle partial writes and low disk space, and reopen a moved session with no factory fallback.
- [ ] **M11 · Mature** Use the same production behavior in Studio and the game (M08, G08) — Play the same command sequence and adaptive score through both hosts. Account for intentional differences in spatialization and monitor paths. Match event timing, automation, releases and transitions.

### F. Procedural sound and event composition

Start in [kit/sfx/event.str](../../kit/sfx/event.str), [kit/synth/sfx.str](../../kit/synth/sfx.str), [kit/synth/terminal_sfx.str](../../kit/synth/terminal_sfx.str), [examples/audio_studio/src/actions.str](../../examples/audio_studio/src/actions.str).

#### Wave 1 · F

- [ ] **F01 · Fix** Give each event source meaningful controls — Replace the universal frequency control with actual resonance or size, nozzle, pitch, rate or filter parameters as appropriate. Eliminate dead ranges above 480 Hz on size-sensitive impacts. Hide irrelevant controls and distinguish a sustained hiss from a short puff.

#### Wave 2 · F

- [ ] **F02 · Build** Add per-cue envelopes, curves and parameter bindings (A02) — Independently animate pitch, level, position, send and material controls. Separate movement progress and pitch from sample transport speed. Speeding up an event should not shorten every release by accident.
- [ ] **F03 · Mature** Give events reusable layers, conditions and stable randomness (F02) — Support bounded sub-events, weighted choices, no-repeat groups, explicit stop policies, per-cue effects and random streams based on stable IDs. Inserting an unrelated cue leaves existing variations unchanged.
- [ ] **F04 · Build** Share instruments and samples between notes and sound effects (A04, F02) — Trigger a prepared instrument, graph, sample region or processed recording as an event source. Allow independent pitch, offset and loop selection. Share immutable assets and avoid decoder setup on trigger.
- [ ] **F05 · Mature** Model contact through materials and surfaces (B02, F02) — Separate contact duration, hardness, velocity, mass, friction and body response. Support scrape, roll, rattle, bounce and footsteps. Recover useful impact and timing behavior from existing terminal sound families.

#### Wave 3 · F

- [ ] **F06 · Build** Drive machinery with continuous state (F03, F05) — Represent speed, inertia, load, engagement, slip, braking and direction. Tie shaft harmonics, chatter and enclosure vibration to motion. Interrupt or reverse a lift during travel without replaying its startup.
- [ ] **F07 · Build** Develop air, fluid and pressure sources (F02, B02) — Model airflow, valve opening, pressure loss, turbulence, droplets, bubbles and different receiving surfaces. A sustained valve can open, hold and close with the correct transient at each change.
- [ ] **F08 · Build** Make environments evolve across time and space (F03, F07) — Combine a diffuse bed with independent sparse events, gusts, density, shelter and distance. A change from outdoor rain to a covered walkway alters impact distribution and reflections as well as level.
- [ ] **F09 · Mature** Make events performable and editable in Studio (F04, U04) — Edit cue length, trigger, curves, sends, seed and conditions. Scrub deterministic sequences, vary runtime controls and replay captured movement. Audition a single source or the full event and preserve sample dependencies.

### G. Runtime, scheduling and game integration

Start in [kit/music/timeline.str](../../kit/music/timeline.str), [kit/music/transport.str](../../kit/music/transport.str), [kit/music/mix.str](../../kit/music/mix.str), [examples/audio_studio/src/host.str](../../examples/audio_studio/src/host.str), `Strata3D/engine/src/audio/procedural.str`, `Strata3D/engine/src/audio/system.str`.

#### Wave 1 · G

- [ ] **G01 · Fix** Give auto-finishing one-shots a real end of life — Separate transient and persistent emitters. After 32 short automatic sounds finish and tails expire, no one-shot reports playing. A persistent emitter can still be retriggered intentionally.
- [ ] **G02 · Build** Register event assets once and reuse bounded instances (G01) — Preload assets and pools, distinguish voice and asset handles, reject stale generations, apply concurrency limits and release resources off the audio thread. Repeated playback does not register another cue or decode the same PCM each time.
- [ ] **G03 · Mature** Expose render cost and latency where they originate — Measure voice, layer, insert, routing and callback time, queue fill, underruns, steals and stream misses without logging from the audio thread. Separate key-to-output delay from render throughput. Profile dense and sparse passages.

#### Wave 2 · G

- [ ] **G04 · Mature** Suspend work only where signal dependencies allow it (G03) — Propagate demand from output, sends, sidechains and tails. Distinguish mute, disable, freeze and solo. Silence idle effects safely. A muted kick still ducks a live bass when configured as its detector.
- [ ] **G05 · Mature** Move repeated work into preparation and bounded blocks (G03) — Cache static settings, update suitable controls at lower rates and split blocks at note, pedal, tempo and automation boundaries. Vectorize measured hotspots. Verify output under varied callback sizes and monitor worst-case work.
- [ ] **G06 · Mature** Separate performance monitoring and arrangement lookahead (G03, A07) — Keep live keys and controller monitoring responsive while the song renders ahead. Compensate recording timestamps. Measure physical or loopback latency, handling starvation without increasing every buffer globally.

#### Wave 3 · G

- [ ] **G07 · Build** Prioritize, pool and virtualize game voices (G02) — Use audibility, distance and importance. Maintain phase or event time for virtual voices as appropriate. Exercise repeated moving events, stop/reversal, starvation and device restoration without unbounded allocation.
- [ ] **G08 · Build** Connect reusable chains to general Strata3D buses (G02, D04) — Adapt prepared DSP to the game graph with channel and latency contracts. Reuse room, occlusion and ducking services. Verify positional mono sources, stereo beds and a non-spatial music bus independently.

#### Wave 4 · G

- [ ] **G09 · Mature** Provide a bounded operating mode on actual target hardware (G04, G05, G06, G07, S02) — Choose render quality and budgets by device. Stress concurrent synthesis, streaming and moving game events under graphics load. Expose impending overruns and an explicit fallback such as frozen tracks or reduced-cost tails.

## Instrument checks

Use these as diagnostic starting points when working on the corresponding behavior. **There is no requirement to remake the 18 instruments.** A few seconds of a relevant performance can be enough. Keep any useful redesign in a separate variation until its behavior is understood. A new instrument should also be possible from an empty program without inheriting a factory sound.

### Judging the sound

- **First, play it.** Work across its intended range, both sides of a split and several velocities. Hold, repeat, overlap and release. Check register changes, pickup notes, note stealing, sustain and rests. A pad, a cymbal and a mono lead have different criteria for a convincing release.
- **Separate source from processing.** Compare the raw exciter or oscillators, the body, the instrument after its inserts and the part in context. If the source is weak, return to the source. Check whether layers have separate musical functions. Silence layers whose contribution is unclear.
- **Keep comparisons fair.** Use the same notes, timing, seed and playback chain. Match gain over the whole phrase, retain dynamics within it and retain the uncompensated result for checking headroom. Listen in stereo, mono and with the low end attenuated. Compare against the current version before judging the change.
- **Inspect only the failure in question.** For a weak knob, inspect the mapped value and listen at several positions. For an unsteady bass, inspect pitch, phase and crossover alignment. For harshness, compare a high-rate reference at matched timing. For a tail, examine the decay into silence. For live stutter, inspect per-block cost and page misses.
- **Keep room for judgment.** Numerical deltas detect defects and help explain a sound. The deciding questions are whether the player can control the intended articulation, whether tone changes coherently with playing, and whether it can hold its role in a mix. A volume boost, a larger preset count or a successful render cannot answer those questions.

### Existing sounds to try

The suggested behaviors below are listening prompts. Some require new controls. Try them as those controls become available.

- **Mirage** · Make connected and detached playing intentional. Shape the onset separately from sustain, preserve connected breath, and give Cut an audible brightness range and Bloom an evolving body or echo send. Check C–G–C, repeated notes, gaps and longer phrases with echo muted first.
- **Ember Tines** · Make touch and Drive affect the body. Move the nearly inaudible Drive response beyond short operator feedback into controllable body saturation or modulation depth. Keep Bell distinct. Soft chords should stay rounded while hard single notes bark. Compare full-range sweeps at matched loudness.
- **Ratchet** · Keep bass pitch stable through aggressive movement. Tune the direct fundamental, Stack midrange and brief FM bite independently. Keep Rust from swamping the kick and let Space widen upper detail. Compare all three layers, sustained notes, octaves, mono, small-speaker band and kick overlap.
- **Floor Kit** · Shape groove through transient behavior. Separate kick click, pitch fall, weight and decay. Make snare body and wire respond differently to velocity. Give hats consistent choke and controllable tail. Check ghost notes, a fast roll and a kick with an offbeat bass.
- **Undertow II** · Stabilize a moving stereo bass. Keep the fundamental consistent while letting detuned upper voices breathe. Calibrate Bite and Motion independently. Check a sustained low note and two-bar syncopation with one channel and in mono.
- **Etch II** · Couple accents, slides and resonance musically. Separate accent-dependent decay, saturation and filter movement. Keep overlapping slides connected without retriggering the click. At high resonance the phrase still follows the requested notes.
- **Piston Print** · Improve the handoff between printed and live sources. Align sampled onset, live root and hard impact over transposition. Vary starting texture without losing downbeat precision. Check octave changes and rapid retriggers for phase holes or a doubled attack.
- **Room Kit** · Make soft strokes and repeats believable. Blend or alternate genuine distinct strikes where available. Calibrate shell, wire and room balance. Play crescendos, flams, hats and a descending roll. Velocity should alter more than loudness.
- **Atrium Piano** · Make sustained and repeated playing coherent. Improve root and dynamic transitions, damper timing and resonance. Check all key split boundaries, a quiet repeated melody, pedal changes, wide chords and an overlapping long stream. Distinguish the modeled library from recorded sources.
- **Relay Flux** · Make the graph controllable during performance. Separate initial modulation bite from sustained focus and route actual aftertouch independently of the Pressure macro. Check no-expression playback, held pressure changes and velocity extremes.
- **Switchglass** · Let plucks carry a phrase without a competing lead. Balance the wavetable attack, FM chime and decaying haze. Keep articulation across short repeated notes, lengthen the final note deliberately and let the pluck leave and return under a pad without a hanging tail.
- **Porcelain** · Make material and strike position audible. Tune modal spacing, decay and mallet hardness independently. Cross-check the dry voice against pitch and room processing. A softer strike changes the resonances excited without a second unintended pitch.
- **Afterglow** · Add slow evolution without masking the center. Decouple the cloud from the bowed source. Let chords change under a common slow contour and release gracefully. Check extended holds, adjacent chord changes and mono.
- **Vapour Choir** · Separate vowel motion, grain density and air. Keep pitch and perceived level stable through a freeze and a changing density sweep. Vary the formant and texture independently across registers. Avoid one recognizable loop dominating every key.
- **Cedar** · Give the string, second course and bridge distinct roles. Let a pick move along the string and allow coupled decays. Test alternate picking and repeated open notes. The second course should add beating without weakening the initial note.
- **Rosin Ensemble** · Perform transitions instead of piling up layers. Make bow onset, pressure and vibrato respond continuously. Offer a true change to pizzicato and an intentional layered option. Check a slur, rebow, trill and crescendo.
- **Beacon** · Make brass response depend on lip pressure. Develop a lip-driven attack and overtone expansion at high dynamics. Check swells, accented entries and octave leaps. Keep register transitions controllable during both soft and hard attacks.
- **Hollow** · Give the reed a different response from brass. Shape breath onset, reed closure, low-register warmth and upper-register articulation. On the same notes and expression curve as Beacon, tone and attack should distinguish the two dry.
