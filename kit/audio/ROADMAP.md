# kit.audio: the road

The work that turns today's `kit/audio` and `kit/dsp` into what [DESIGN.md](DESIGN.md) describes. The compiler's own
roadmap is `ROADMAP.md` at the root, and nothing of this kit stands there. Both files here go when the last box is
checked: what holds by then is in the kit's README and in the comments beside the code.

**Rules**

- One at a time, from the top. A milestone may start when those it names after *Needs* are done.
- **Done** means: its modules are built as the design says; the properties the design lists for them are tests;
  what it is timed by is within the design's mark, or the reason is written here; whatever used the old module and
  can use the new one does, and what nothing uses any more is deleted in the same change; each imports only what the
  design's list allows.
- Where building shows the design to be wrong, the design is changed in the same change.
- Every loop that runs for each frame is timed when it is written, in `examples/audio_bench`, and tried in more than
  one form.
- A fault found in the compiler goes to `BUGS.md` or `PERFORMANCE.md` at the root, and is named here if it stops the
  work.
- When a milestone is done, one line goes to the log: the date, what was measured, what differs from the design.

## What stands in the way

- Nothing in the compiler. The prototypes behind the design's marks were built with 1.10 as it is.
- `kit.synth`, `kit.music`, `kit.sfx` and the examples are changed twice: their paths in S1, their loops in S18.
  Others work in this repository too, so before each, what is uncommitted there is looked at first.
- S11 needs a download, which the user is asked for then.

## The ground and the mixer

- [ ] **S1: The ground.** What is above the readers and the device moves to `kit/audio/old`, and its users' paths with
      it, so that names are free. `block`, `units`, `param`. A `Dial` written and read by two threads under `rails`.
      Timed: the ramp into a bus. Cures PERFORMANCE 168.
- [ ] **S2: What every voice and effect stands on.** `resample`, `filter`, `filter/ladder`, `oversample`, `delay`,
      `tone`. The design's table of tones holds as a test; filters agree with their formula and with `scipy`. Timed:
      a voice, a filter alone and eight together. *Needs* S1.
- [ ] **S3: Sounds.** `codec`, `codec/any`, `codec/wav`, `codec/adpcm`, `codec/flac` and `codec/mp3` as they are, as
      `Reader`s; `kit.media.codec.wav` goes. `sound`, with repeats, markers and what is quiet. Every reader against bad
      files. Timed: IMA. *Needs* S2.
- [ ] **S4: The mixer.** `mixer` with voices, buses, sends, keys, `Source`, `Effect`, delays made up for, orders,
      events, who is heard; `mixer/limit`. The design's tests of exactness, clicks, allocation and threads. Timed: 256
      voices, 1,000 unheard, an order. *Needs* S3.
- [ ] **S5: Heard.** `device`, `device/windows`, `device/none`, `speakers` with following, sleeping, `heard` and `alone`;
      `microphone` with recording, the machine and one program. The lost and changed devices of today's tests. The
      examples that used the engine use the mixer. Measured: the smallest player. *Needs* S4.
- [ ] **S6: Many and long sounds.** `stream`, `stream/pages`, `bank`, `vary`. **After this the engine, the graph and the
      resource manager are gone**, and a newcomer's four modules are there. *Needs* S5.

## Effects

- [ ] **S7: Tone and loudness.** `measure/level`; `fx/equalizer`, `fx/dynamic`, `fx/sweep`, `fx/compressor`, `fx/gate`,
      `fx/limiter`, `fx/transient`, `fx/split`, `fx/width`, `fx/tremolo`. The limiter goes to the end of `speakers`.
      Timed: each. *Needs* S4.
- [ ] **S8: Colour and movement.** `fx/drive`, `fx/echo`, `fx/chorus`, `fx/phaser`, `fx/shift`, `fx/body`, `fx/vocoder`.
      What folding is left, measured. *Needs* S7.
- [ ] **S9: Rooms.** `fx/reverb`, `fx/convolution`. How long they ring is what they say. Timed: both, and the dearest
      single block. *Needs* S7.

## Space

- [ ] **S10: Places.** `space`: distance, cones, air, Doppler, size and shape, `Muffle`, listeners, every layout; the voice's path
      through eight filters at once. *Needs* S6.
- [ ] **S11: Ears.** The user is asked for the download. `tools/ears.py`, the table with its licence, `space/ears`.
      Against the database's own measurements. Timed: still and turning. *Needs* S10.
- [ ] **S12: Rooms and doors, and fields.** `space/rooms` with echoes off near walls, `space/field`. Timed: 48 echoes.
      *Needs* S9, S11.

## Files

- [ ] **S13: Small and exact.** `codec/qoa` and `Hold.Small`; `codec/flac_write`; FLAC's reading at C's speed; writing
      IMA; `codec/tags`. Timed: all readers. *Needs* S3.
- [ ] **S14: Vorbis.** `codec/ogg`, `codec/vorbis`. Against `libsndfile` at all qualities. Timed. *Needs* S13.
- [ ] **S15: Opus read.** `codec/opus`. The official vectors, which are to be downloaded; the user is asked first.
      Timed. *Needs* S14.
- [ ] **S16: Opus written.** `codec/opus_write`. Read back by ours and by `libsndfile`; how near it comes to `libopus` at
      32, 64 and 128 kbit/s, measured by band. *Needs* S15.
- [ ] **S17: What Windows reads.** `codec/windows`. *Needs* S13.

## The kits above

- [ ] **S18: Offline, and nothing old left.** `sound/edit`, `sound/stretch` with `fx/pitch`, `sound/repair`,
      `sound/overview`, `measure/loudness`, `measure/spectrum`. Then `synth`, `music`, `sfx`, `examples/audio_studio` and the
      synthesizers' examples go to blocks and to the new effects. **`kit/dsp` and `kit/audio/old` are gone**, no kit imports
      one that imports it, and the README is written anew. Timed: a studio project before and after. *Needs* S6, S9.

## On top

- [ ] **S19: A mix as a thing.** `mixer/steer`, `mixer/snapshot`, `mixer/window`, `mixer/text`, `mixer/look`, `cue`. Text
      written and read is the same mix. *Needs* S12, S18.
- [ ] **S20: Music that follows.** `clock`, `measure/beat`, `measure/pitch`, `track`. Every change on its frame, over
      hours. *Needs* S19.
- [ ] **S21: Talking.** `speech` and its folder, `talk`. Two programs on one machine, with packets late, twice and
      lost on purpose. *Needs* S16, S5.
- [ ] **S22: Atmos and the like.** `device/spatial`: the bed, objects, and going between them and the mix; ears never on
      twice. By Windows Sonic here; by a receiver or Dolby's app if the user has one. *Needs* S12.

## The end

- [ ] **S23: Seen whole.** `examples/audio_lab`: a place to walk through with everything to switch and hear, and
      `examples/audio_bench` with every mark. Sizes and builds of the design's programs as a test. The whole kit read
      again beside the design, under `rails`. What holds goes to the README, and both files here are retired. *Needs* all.

## Log

