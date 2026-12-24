# Instruments and production

[Strata](../README.md) · [kit.synth](../kit/synth/README.md)

Playing the synthesizers, the numbered bank, designing a patch, and printing a mix. Written for Strata `v1.10.3`.

Start with [Strata Audio Studio](../examples/audio_studio/README.md) for the native Windows editor, factory library, portable projects and render checks.

See [Portable instruments and Instrument Studio](instruments.md) to design layered sounds and bind them to a score.

For the older matched bass comparison, open **Bass Lab.html**. Press Play and switch between Undertow, Etch and Piston with loudness matching on. They play the same four bars at 100 BPM. The opening two bars test accents and slides, the third holds a note through a macro sweep and a pitch bend, and the last returns to shorter notes. Try the dry voice first. Then switch to the processed group and the complete mix. Check the body in mono with the low layer muted by selecting Body.

The browser plays precomputed audio. It embeds 16-bit FLACs and needs no server. Keep the adjacent 24-bit WAV and patch files for the download links. The spectrum, stereo correlation, peak estimate, envelope and integrated loudness describe the original stem. Matching changes playback gain. The 4× interpolated peak is an estimate. The spectrum shows relative energy within the selected clip.

## Reproduce the session

From the Strata checkout on Windows, with a release compiler in `target/release`, run the following in PowerShell. Use an output directory dedicated to this session. The render replaces files with matching names there.

```powershell
# Kit checks, example checks and the benchmark
.\tests\run_studio.ps1

# Also render and package the listening session
python -m pip install numpy scipy pyloudnorm "soundfile>=0.13"
.\tests\run_studio.ps1 -OutputDirectory "$HOME\Documents\Scratch\DarkClub\KitLab"
```

`-Strata3D` adds a game checkout's checks. Both parameters are optional. [kit_sessions.str](../examples/kit_sessions.str) synthesizes and mixes the audio in Strata. [kit_lab.py](../examples/kit_lab.py) analyzes and packages those prints with [the HTML template](../examples/kit_lab.html). For a render without the checks, set `STRATA_HOME` to the Strata checkout and run the example from the output directory, then run the Python script there. Python is only required for packaging. The script checks for invalid samples, clipped peaks, incorrect clip lengths and discrepancies between the dry voice and its three isolated layers.

| Output | Listening order |
|---|---|
| compare-dry, compare-processed, compare-mix | 0 s Reese, 10 s Acid, 20 s Midtempo. Each segment ends with 400 ms of silence. |
| switch-test | 16 bars of original music. Four bars each of Reese, Midtempo, Acid and Industrial, with drums, pads, stabs and fills. |
| bank-gallery | Two seconds per preset in numerical order. Bass at 0 s, percussion at 20 s and supporting voices at 40 s. |
| reese, acid, midtempo | Each has a text patch plus dry, low, body, attack, processed, drums, fx and mix WAVs. |

The comparison reels use one shared loudness target with peak headroom. The gallery and arrangement have their own levels. Turn the monitor level down before switching. The processed print includes the kick-triggered compressor. The FX print sums two returns. The mix includes mastering. Adding all eight prints together would duplicate audio.

## Play and edit

Run `target\release\strata.exe run examples/synth_lab.str` for the native Windows instrument lab. Use Z through M with the black keys on the row above. Minus and plus move the octave, space toggles sustain, left and right select patches, up and down adjust cutoff, comma and period move the macro, and brackets change reverb. F5 writes `synth_lab.spatch` in the current directory. F9 recalls the named factory patch and the lab's cutoff and macro edits. Reverb is a session control. Use the patch API for custom matrices, sample banks and tables. The sampler preset needs an attached sample bank.

For a device-free replay create `examples/out/synth_music` in the working directory and pass `-- --headless` to the same command. This tests a 60-second PolySynth performance. It does not open a device or exercise keyboard events.

### Factory bank

IDs 0–49 keep their original assignments. The new voices in [engines.str](../kit/synth/engines.str) start at 50.

| ID | Bass | ID | Percussion and transitions | ID | Supporting voices |
|---|---|---|---|---|---|
| 50 | Undertow Reese | 60 | Pulse Kick | 70 | Night Air |
| 51 | Etch Acid | 61 | Crush Kick | 71 | Polar Drift |
| 52 | Piston Midtempo | 62 | Vault Snare | 72 | Furnace Brass |
| 53 | Analog Foundation | 63 | Pressure Clap | 73 | Slow Ensemble |
| 54 | Riven Industrial | 64 | Dry Hat | 74 | Station Drone |
| 55 | Neuro Comb | 65 | Lift Hat | 75 | Glass Pluck |
| 56 | Pickup Electric | 66 | Alloy Ride | 76 | Voltage Stab |
| 57 | Pulse FM | 67 | Skin Tom | 77 | Thread Lead |
| 58 | Hard Sync Bass | 68 | Reverse Air | 78 | Lift Noise |
| 59 | Vault Rumble | 69 | Floor Impact | 79 | Down Sweep |

- **Undertow** uses detuned stereo oscillators. Listen for movement in the body while the low end stays centered. The Motion engine filters the stereo difference after drive to control newly generated low frequencies.
- **Etch** is mono. Try the same pattern with accent and slide enabled and disabled. Its attack changes resonance and its accent changes drive.
- **Piston** uses phase modulation and moving resonant filtering. Listen to the third bar for movement on a sustained note.
- On Motion patches, set `design.layers` to 1 for the low component, 2 for body, 4 for the attack or 7 for all three. These are synthesis layers, so their frequency ranges can overlap.
- Play the percussion by pitch and adjust `kit.pitch`, `snap`, `body`, `tail` and `variation`. The backing example renders four original ride articulations into two velocity regions with two round-robin choices each.

## Design a patch

Use `preset_by_index` as a starting point. In [motion.str](../kit/synth/motion.str), `patch.design.matrix.connect(source, target, depth)` adds a route and returns false for an invalid route or a full matrix. A patch has eight slots, including its factory assignments. Set `patch.design.matrix = motion.Matrix {}` to start empty.

| Sources | Destinations |
|---|---|
| AMP, ENV, STRIKE, LFO, LFO2, VELOCITY, KEY, ACCENT, MACRO | PITCH in cents, CUTOFF in Hz, RESONANCE, DRIVE, SCAN, WARP, SPREAD, LEVEL, PAN |

Routes add together. Pick a destination used by the selected engine. For instance, Layered Motion basses have a drive stage, while the Stack engine scans two banks. The strike source is a short decay. The key source is zero at MIDI 48 and changes by one per two octaves.

For *Polar Drift* or another Stack voice, configure `stack_a` and `stack_b` separately. Each supports 1–7 voices, a frequency ratio, cents, phase, spread, warp and scan. Assign a different `motion.Frames` to each oscillator's `table`. Use phase modulation, sync or ring mix to combine the oscillators. For a custom four-operator FM patch use `fm_algo = 6` and edit `routing.edge`, `routing.feedback` and `routing.output`. [stack.str](../kit/synth/stack.str) specifies the six directed edges and feedback delay.

Build tables before playback. Use `core.Spectrum.from_cycle` on one cycle without a duplicated endpoint. Index zero in `amps` and `phases` is the fundamental. Phases are radians. Edit partials directly or call `a.morph(&b, t)` to interpolate magnitudes along the shortest phase arc, then call `frame.build_spectrum(&s)` on each initialized WaveFrame. The oscillator interpolates adjacent prepared frames at playback. Supply enough intermediate frames for rapid phase changes. Release each frame after all voices have stopped.

## Route scores and print stems

1. Prepare a [performance.Bank](../kit/music/performance.str). A score's instrument ID selects `slots[id - first]` within the bound range and falls back to the factory bank outside it. Bind optional `samples` for sampler regions. Use the same bank for `player.render_score_bank` and `Mixer.bank`. The bank borrows storage. Keep slots, sample data and frame buffers alive and immutable until playback finishes. Patch and score text preserves settings and IDs. Rebind external assets after loading.
2. Put the slide on the outgoing note. Ties extend a preceding hit. A skipped step cannot become a slide target. Set per-note `accent`, `bend_cents` and `macro_end` for a continuous bend and macro offset over the note. The sequencer supports per-step timing and gain, plus `emit_variation` for fills. See the `phrase` function in the example.
3. Use `session.print_score` to add a track mask to a 48 kHz club bus. Mask -1 includes every track. Supply start offset in frames and tail in seconds. Include tail space in the destination length. Use `session.Print.bind_club` for drums, tops, sub, growl, sky, hook and air on strips 0–6. Bind other stereo inputs and separate output buffers for strip, group and return taps. `Print.render` writes post-fader taps and aligns them to the master.
4. Attach one independent `studio.Rack` per active strip via `insert`. Set factor 1, 2 or 4 before compiling routes. The three bands recombine by residual subtraction and support drive, width and compression. The rack also has four parametric or dynamic bells, transient shaping and a filtered cabinet stage. Oversampling applies to the waveshapers. Its latency is 0, 16 or 24 frames. The mixer aligns strips and the offline renderers flush and trim this delay. When calling `process_sample` directly, account for `latency_frames`.
5. Check `compile_routing` or use `mix.render_score_checked` for recoverable failures. The mixer allows 16 strips, four groups and four returns. The compatibility wrapper fails immediately on invalid routing. A lane owns 32 points by default. For longer automation use `mix.AutoLane.external(&points[0], capacity)` with storage that outlives playback. Add ordered frame positions with `try_add` and check its result. `add` fails immediately on invalid input or overflow.
6. For the production renderer, shape ducking with `club.Session.pump` in frames and `production.Rides.duck` per bus. Optional `sub_key`, `body_key` and `space_key` borrow one control value per frame for the entire session. Leave them unset for the session key. Use `production.master` once on the final bus and `production.write_master` for PCM24 export.

The [benchmark](../examples/kit_bench.str) measures three sounding bass voices, one processing rack and seven active mixer strips. Each mode warms up for eight blocks, then measures 200 blocks of 256 frames at 48 kHz. The deadline is 5.33 ms per block. A clean run is evidence for that workload only. Test the intended game scene, device and buffer size before choosing a real-time oversampling factor.
