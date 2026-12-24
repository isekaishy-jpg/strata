# Strata Audio Studio

Open **AudioStudio.exe** from a writable location on Windows. Keep the folders it came with beside it. Everything runs locally. The default project is **Foundry**, an original 16-bar demonstration at 120 BPM. It includes four section markers, a kick-keyed bass, room percussion, tines, evolving grains, linked clips, group effects and a master chain. The sample library contains original synthesized material, including modeled piano strings, hammer and damper noise, percussion and a formant cluster. The extended factory also includes recorded instruments and spoken cuts. Try MIDI 48–59 on **Reverie**, MIDI 35–46 on **Causeway**, and the **Suspend** macro on **Detour**. **Axle** switches from a muted to an open cabinet above velocity 0.65. Recorded instrument folders include SOURCES.md.

## A first session

1. Press **Space** to play, **Escape** to stop. Use **Mono** and the monitor slider for listening. Neither changes the export. The lower right shows whether a 48 kHz audio device is available.
2. Select **Atrium Piano** in Preview mode. Play Z S X D C V G B H N J M or click the keyboard. Try Sustain. Select **Rosin Ensemble** and change Articulation, then play another note. Click **Back** to return to the parked production. Preview preserves the selected track and layer, draft instrument, undo histories, playhead and pending MIDI take. Finish a take before previewing. Opening a different production or starting a blank one clears the previous take.
3. In Instrument, use the layer buttons and **Next destination** to select a compatible control. The sliders write the initial score value. Later automation still plays. Attack and release are auditions until **Save variation** creates a new instrument folder and binds it to this track. The factory files stay intact.
4. **New** starts a song with the selected instrument. Switch the library button from Preview to **+ Track** to append sounds. In Sequencer, choose a track and octave, then click a grid cell to add or remove a note. Set velocity and duration before entry. The editor shows up to 16 steps. Use 2x for eight steps and the arrows for the rest of a long measure. Drag the ruler to seek. Select a range by its opposite corners to move, resize, duplicate or loop it. Tempo buttons change the first tempo. **Repeat bar** places a linked copy in the next bar. **Macro ramp** writes the first macro across the selected bar.
5. Choose a later bar and use Arrange to add a section marker. Click a section to request a jump at the next marker or loop boundary. The Mixer provides faders, mute, solo, group routing, sidechain selection, pan and sends. A channel name opens its inserts.
6. In Effects, cycle the channel and processor selectors, add a processor, select it, move or bypass it, and edit its parameters. **Link next** keeps a dry tap through the next processor. The last linked processor's mix slider blends the entire branch. To automate parameter one, select a bar in Sequencer, adjust the parameter and click **Write**. **Clear automation** removes all lanes on that insert. Save chain writes an independent `.schain` preset. Open one with **Open** on the destination channel. Try `examples/audio_studio/projects/Parallel.schain`.
7. Use **Ctrl+S** to save a project, **Ctrl+O** to open one and **Ctrl+Z/Y** to undo or redo production edits. The production, instrument draft and sound event have independent histories of up to 24 entries. Sampler keeps up to six recent edits or takes. Undo leaves files already written to disk intact. Switching projects and exiting save dirty production recovery copies in `examples/out/audio_studio`. Keep the whole generated library with working scores. Use **Export → Bundle** for a portable copy with local patches, samples and tables. Reopen its `project.saudio` alongside its `instruments` folder. This library is isolated from factory IDs.
8. Export a 16-bit, 24-bit or floating-point WAV at 48 kHz. Enable stems for 32-bit float channel, group and effects-return files. The files share a start time, including when a bus or the master uses lookahead. Each captures a different point in the mixer. Summing all the files double-counts routed signals. MIDI export includes private Strata metadata for instrument bindings and gestures. Other sequencers may discard those messages. Use the production file for complete mixer and arrangement recall.

### What an export keeps

Capture, WAV export and bundling use the active instrument draft on its edited track. A background render keeps the version present when you started it. You can keep editing or discard the draft while it runs. Instrument layer solo, dry audition, A/B comparison and preview trim only affect monitoring. Mixer settings still apply to the production.

A bundle saves the draft under a separate instrument ID. Other tracks sharing its original ID keep the original sound. To keep an edit in a regular project, save the instrument variation before closing. For automatic duration, a step edit preserves recorded regions and repeated clips, including any silent space at the end. An explicit project end still cuts the render there.

## Designing and playing an instrument

- Search for **Cinder**. In Instrument, open the designer and choose **FM**. Matrix controls the signal paths. Operator 2 lets you shape the brightness of the attack separately from the carrier. Its velocity response is audible on a soft versus firm strike. The Drive macro also moves a layer insert.
- Use **Add** for another voice and **Copy** to branch a layer. A failed graph connection or invalid value leaves the last prepared sound playing. Use **Solo**, **Dry**, **Mono**, and **Match A/B** to hear the source in context. **Match A/B** compares two velocities. **Match phrase** compares a short line with overlapping notes, a return to the first pitch and a release. Both calculate a constant monitoring trim for the draft. They use the current layer mask and dry setting. The saved patch and project levels stay unchanged. Save a variation to keep a separate copy and its audition phrase.
- The Motion page reports the current macro amount and static or unused routes. In Samples the amber edge follows triggered regions. In Analysis, toggle the right-hand display between the selected instrument before effects and the full mix. In Effects, open Advanced on a revision 2 bell or shelf to compare the model in green and the measured impulse in amber.
- **Analysis → Inputs and takes** selects MIDI and audio inputs. Start with monitoring off. For MIDI, set channel routing and bend range, choose count-in and punch options, record and stop. Pick a pass before applying it. Undo lets you compare the prior take. Device capture, duplex and playback loopback are separate from resampling an internal bus.
- **Mixer → Freeze track** renders the selected instrument and audio regions into memory before the mixer strip. This can take time. Start with track 4, Drift, on a busy Foundry session. You can still play over the print, adjust its fader, use it as a detector and change its mixer inserts. **Unfreeze** or a project rebuild restores synthesis. Studio retains one frozen track at a time. Start the app with `--freeze 4` to prepare the same track before opening the device. Track numbers start at 1.
- **Enable fast keys** gives the keyboard a separate instrument monitor while the arrangement plays ahead. This path includes the instrument rack and omits downstream mix buses. Its readout reports queued time and late blocks. Disable it to hear notes through the complete arrangement mixer. It can also be enabled at startup with `--fast-keys`.
- Export runs a snapshot in the background. Cancel from Export. The target loudness uses a constant gain constrained by the reconstructed peak ceiling. A very dynamic song may finish quieter than requested. Check the measurements alongside the master.

## Samples, restoration and effects

Import a mono or stereo recording in Sampler. Mark the selection, adjust fades and try **Preview edits**. Use the restoration controls to learn a separate noise selection and audition removed material. The default profile uses the lead-in. Choose crop, fixed tail, automatic tail or wrap before auditioning time effects. Open `examples/audio_studio/projects/Restoration.schain` with the sampler active to apply filtering, hum reduction, compression, de-essing and peak limiting. **Render selection** replaces the in-memory buffer. Save writes a processed WAV. Save the edit list alongside the original for later use.

Set a root key and choose one-shot, forward, ping-pong or granular playback before **Make instrument**. The new sound lives in `examples/out/audio_studio/library`. **Open in sampler** on Export resamples the current production or sound event. One way to make a playable mechanical texture is to capture Bulkhead, trim the motor bed and make a granular instrument.

Sound FX includes Bulkhead, Rain, Signal and Surge. Open the cue detail view for solo, force conditions, curves and motion recording. **Add WAV or instrument** imports into a working copy beneath `examples/out/audio_studio`. Save that event to keep it. Copy or cut cues, cycle their sound type, toggle start or stop, set time, pitch and level, and audition a different seed. Speed, wear, force and direction are also runtime controls. Save writes a reusable `.ssfx` event. Audio assets referenced by the event travel beside it. Save refuses to overwrite a different sample of the same name.

## Build and verify

Run from the Strata checkout with the local release compiler. `strata build` makes a GUI program in `examples/audio_studio/build/release` with the projects, the instruments and the synth kit's library beside it, as `files` in the two manifests list them: that folder is the package to hand over. Running `src/main.str` itself makes a console program, which prints diagnostics.

```powershell
$cc = './target/release/strata.exe'
& $cc build examples/audio_studio
$studio = 'run', 'examples/audio_studio/src/main.str', '--stack', '16MiB', '--'
& $cc @studio --smoke
& $cc @studio --device-test --full
& $cc @studio --device-test --full --fast-keys --freeze 4
& $cc @studio --render examples/out/master.wav --stems
& $cc @studio --bundle examples/out/new-bundle
& $cc @studio --project examples/out/new-bundle/project.saudio --render examples/out/recall.wav --stems
& $cc @studio --event examples/audio_studio/projects/Bulkhead.ssfx --render examples/out/door.wav
& $cc run examples/audio_studio/profile.str
./tests/run_studio.ps1 -Strata3D ../Strata3D
```

The bundle directory must be new. Use `--bank folder` for an explicit library. The window smoke test captures nine main pages and five detail views. The device check plays muted audio. With `--fast-keys --full` it exercises the keyboard during the opening, middle and final sections of Foundry. It reports the first note reaching the software callback, excluding physical device latency. Watch the two missing frame columns. The song and keyboard queues run independently. A keyboard minimum of 8192 means the monitor was inactive for that second. Worker times overlap. Adding them overstates total render time. Run `--exercise` only in a disposable package. It creates a bundle, new instruments, captures, MIDI, project and event files in the package output folder. `assets.str` regenerates the bundled PCM from models and overwrites those assets.

## Extending the system

| Responsibility | Source |
| --- | --- |
| Voice and layer definitions | `docs/instruments.md`, `instrument.str`, `parameters.str`, `voice.str` |
| Disk pages and rate conversion | `kit/audio/stream/pages.str`, `kit/synth/disk.str`, `sinc.str`, `sampler.str` |
| Processing and recording | `kit/audio/fx`, `kit/synth/insert.str`, `take.str`, `material.str`, `studio.str` |
| Production and events | `kit/music/project.str`, `transport.str`, `bounce.str`, `kit/sfx/event.str` |
| Native host, document actions and drawing | `src/host.str`, `session.str`, `actions.str`, `panel.str`, `main.str` |
| Game integration | Strata3D `engine/src/audio/music.str`, `procedural.str`, `tools/src/music_checks.str` |

Build libraries, insert chains and transports on the control thread. Keep the library alive until every dependent player has been freed. The editor uses a render worker and a bounded stereo FIFO. The audio callback drains ready frames. Structural edits prepare a replacement, restore the position and retrigger held keys with a short output fade. Live disk readers pin attacks and fade on missing data. Offline players use private bounded pages.

The current editor is a production example with bounded resources. There are 16 track strips, four groups, four returns, twelve inserts per chain, up to 65,536 points per mix automation lane and 24 cues per event. The offline master is held in memory for analysis with a 128-million stereo-frame limit. Float stems use 8,192-frame chunks with 64 KiB of sample storage per tap. Recording edits and resident samples are limited to 67,108,864 frames. The native pages cover common edits. Use the manifest and kit APIs for detailed synthesis, multi-mic policies, arbitrary curves and advanced routing. The analysis meters are engineering estimates, including four-phase reconstructed peak and gated loudness at 48 kHz.
