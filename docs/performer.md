# Playing and authoring performer instruments

[Strata](../README.md) · [kit.synth](../kit/synth/README.md)

The sources behind the performer instruments: what each plays like and how to write one. See [portable instruments](instruments.md) for the format around them. Written for Strata `v1.10.0`.

The source in [performer.str](../kit/synth/performer.str) runs inside a normal instrument layer and also drives [music phrases](../kit/music/phrase.str). It shares the layer's pitch, note gate, filter, envelope, modulation and sends. The source supplies its own excitation, so ordinary subtractive oscillator controls such as oscillator mix do not configure these sounds. Existing manifests opt in by adding a single `perform` line to an `init.subtractive` layer.

## Find a starting point

| Family | Factory example | What to play |
|---|---|---|
| 1 reese | [Cold Current](../kit/synth/factory/bass/current/instrument.sinst) | Hold a bass key and move Shape. Two drifting saws and a pulse run through a moving comb and asymmetric drive. |
| 2 pulse | [Switchyard](../kit/synth/factory/bass/switchyard/instrument.sinst) | Alternate detached and overlapping eighths. The width, attack noise and filter snap settle while a phrase stays connected. |
| 3 shear | [Fracture](../kit/synth/factory/bass/fracture/instrument.sinst) | Solo the folded FM source and compare with the two rotating resampled takes. |
| 4 piston | [Hydraulic](../kit/synth/factory/bass/press/instrument.sinst) | Use short velocity accents to strike the coupled resonances. |
| 5 mist | [Ice Shelf](../kit/synth/factory/bass/shelf/instrument.sinst) | Hold low notes for the delayed upper partials and breath swell. |
| 6 jaw | [Mandible](../kit/synth/factory/bass/mandible/instrument.sinst) | Compare the plosive onset to a connected move between vowels. |
| 7 wire | [Hot Pickup](../kit/synth/factory/bass/pickup/instrument.sinst) | Move the pickup position and compare the string to the separate pick and finger-lift layers. |
| 8 singer | [Hush](../kit/synth/factory/voice/hush/instrument.sinst), [Chancel](../kit/synth/factory/voice/chancel/instrument.sinst), [Vigil](../kit/synth/factory/voice/vigil/instrument.sinst) | Compare a breath layer, three independent singers and a printed vocoder. |
| 9 sync | [Ballast](../kit/synth/factory/bass/ballast/instrument.sinst) | Overlap low notes. The slave oscillator resets inside a tapered window each cycle. Teeth adjusts turns per cycle, Air brings in a recorded didgeridoo and its release. |
| 10 stack | [Gravel](../kit/synth/factory/bass/gravel/instrument.sinst) | Distorted octaves and a fifth sit above a separate sine layer. Edge shifts the balance of the upper partials. Bottom changes the foundation. |
| 11 friction | [Armature](../kit/synth/factory/bass/armature/instrument.sinst) | Hold a low note and increase Motion to speed up the beating between the two saws. |
| 12 pickup | [Shortwave](../kit/synth/factory/bass/shortwave/instrument.sinst) | Use short alternating bass notes. Motion changes the pickup position before the asymmetric amp and resonant cabinet. |
| 13 spark | [Volta](../kit/synth/factory/keys/volta/instrument.sinst) | Accent a few steps in a pattern. The moving upper partials decay faster than the core. |
| 14 felt | [Keel](../kit/synth/factory/bass/keel/instrument.sinst) | Leave space between low notes to hear the third harmonic hit the start of the next attack. |
| 15 ribbon | [Selvedge](../kit/synth/factory/keys/selvedge/instrument.sinst) | Connect long notes to let the reed and detuned pair bloom. |
| 16 motor | [Overpass](../kit/synth/factory/bass/overpass/instrument.sinst) | Alternate held and muted eighths. Shape changes the beating rate and the location of the notch. Weight rides the sine under the cabinet. |
| 17 finger | [Lowlight](../kit/synth/factory/bass/lowlight/instrument.sinst) | Short octave pickups bring out the fret. Leave a tail after the root for a rounder bass. |
| 18 tine | [Halogen](../kit/synth/factory/keys/halogen/instrument.sinst) | Play rolled sevenths and ninths. Shape brings up the tine at the hammer strike. |
| 19 prism | [Penumbra](../kit/synth/factory/pads/penumbra/instrument.sinst) | Overlap slow inversions to hear the asynchronous saws and pulse move across the chord. |
| 20 duet | [Veil](../kit/synth/factory/voice/veil/instrument.sinst) | A second tract has its own pitch drift. Edit the syllable or formant rows as for Singer. Use quality 1. |
| 21 rupture | [Breaker](../kit/synth/factory/bass/breaker/instrument.sinst) | A pulse and phase-modulated carrier share a feedback loop. Shape sets the modulation depth. Try short syncopations. |


[Ink](../kit/synth/factory/drums/ink/instrument.sinst) alternates two strikes in each of two velocity bands at MIDI 38. [Cipher](../kit/synth/factory/voice/cipher/instrument.sinst) maps four slices of one two-second reel. Play MIDI 48, 53, 57 and 60 for their untransposed sounds. These two patches use the existing sampler.

## Author a source

```ini
SINSTRUMENT=1
id=local.voice.whisper
name=Whisper
category=Voice
macro=Shape,0.4
layer=Breath,init.subtractive
perform=singer,0.42,0.5,0.37,1
syllable=3,4,1,2,0.08,0.16,0.29,1.04,0.32,0.39
formant=2,0.48,160,1.07
set=play_mode=legato
set=glide=0.06
set=release=0.22
set=gain=0.42
map=Shape,color,0.31
```

- `perform=family,movement,bite,life,quality` accepts a lowercase family name, movement and bite in 0…1, life in 0.012…8 seconds and quality 1 or 2. Reese, pulse, shear, sync, stack, friction, pickup, spark, felt, ribbon, motor, finger, tine, prism and rupture accept 2. They evaluate the driven path twice per frame and low-pass before returning to the host rate. Life controls the transient, string damping or swell where the model has one. Set the layer envelope separately. The singer uses the syllable timing and tension instead of life and bite.
- `color` adds to movement. Depending on the source it changes detuning, pulse width, modulation depth, shell tuning, wind brightness, tract scale or pickup position. MIDI pitch remains independent.
- `syllable=onset,from,to,coda,attack,change,glide,tract,breath,tension` follows jaw or singer. Attack, onset of the vowel change and duration of that change are seconds. Tract scales all formant centers from 0.56…1.65. Breath and tension run from 0…1. Leave enough release for the final consonant.
- Vowels 0…7 are a, e, i, o, u, schwa, open e and nasal m. Onset and coda 0…7 are none, h, s, sh, t, k, m and f. These are synthetic approximations for phrasing and texture.
- `formant=band,gain,width[,ratio]` sets one of five bands. Bands start at 1. Gain is 0…2, width is 30…2000 Hz and the optional center frequency multiplier is 0.5…2, default 1. A ratio of 1.07 raises that band by 7% through the vowel change. Resonance is limited and bands fade near Nyquist.

## Render a line

Use one `kit.music.phrase.Line` per monophonic part in a 48 kHz club session. Set `sound` to a `kit.synth.performer.Patch` using the numeric family in the table. Check the result of `add` for each note. At most 768 notes fit and start positions must increase. Timing and the gap allowance `bridge` are in sixteenths. Pitch and final bend are in semitones. Glide, attack and release are in seconds.

- Strike, Accent and Repeat rearticulate. Repeat uses seeded attack variation.
- Join, Slide, Hold, Tail and Fall can retain phase, envelopes, string or comb memory and filter state across a boundary. A gap larger than `bridge` forces a fresh strike. Slide uses the chosen glide time. Hold can evolve via `color` and `end_color`. Tail extends the release. Fall adds a downward bend.
- Use `onset`, `vowel`, `into` and `coda` on individual notes to override a phrase's syllable. A value of −1 inherits the patch. Ties suppress a new consonant onset. See [the reel generator](../examples/performer_assets.str).
- Render to a bus distinct from the optional separate fundamental on the session sub bus. Use `kit.music.focus.carve(target,key,settings)` to reduce a competing band when another part enters. For streaming call `Follower.prepare` once and `tick` on stereo frames. Depth is positive dB of maximum attenuation at the center. Threshold and full are linear key levels.
- For a live two-input vocoder, call `kit.dsp.vocoder.Bank.prepare(rate,attack,release)`, then `tick(modulator,carrier,shift,clarity,freeze)`. Use one bank per output channel. Freeze holds the 16 analysis envelopes while the carrier keeps running. Clarity passes high-frequency detail from the modulator.

## Recorded instruments

| Instrument | How to play it |
|---|---|
| [Axle](../kit/synth/factory/bass/axle/instrument.sinst) | Five bass roots from MIDI 24 to 40, each printed twice from Switchback. Velocity above 0.65 selects the open cabinet. The sustaining loops crossfade over 960 frames. Push drives the middle band. |
| [Detour](../kit/synth/factory/keys/detour/instrument.sinst) | Play single notes for the sampled Switchback chord attacks. Suspend crossfades from minor to suspended fourth. Body blends a triangle underneath. Four roots were printed for each voicing. |
| [Causeway](../kit/synth/factory/drums/causeway/instrument.sinst) | MIDI 35 concert bass, 36 frame, 37 damped frame, 38 snare, 39 cajon, 41 tom, 42 closed hat and 46 loose hat. Each voice rotates two attacks. The two hat keys share a choke group. |
| [Spindle](../kit/synth/factory/strings/spindle/instrument.sinst) | Five sampled harp pitches and two velocity bands. Noise controls the damped frame strike triggered on release. |
| [Stillwater](../kit/synth/factory/keys/stillwater/instrument.sinst) | The five piano anchors run from MIDI 36 to 84. Halo raises a slow glass layer. Use the midrange for a clear attack. |
| [Afterimage](../kit/synth/factory/strings/afterimage/instrument.sinst) | A bowed psaltery over five zones with a separate plucked attack. Adjust Bow and Pick independently. |
| [Reverie](../kit/synth/factory/voice/reverie/instrument.sinst) | MIDI 48…59 plays twelve speech and breath cuts at recorded speed. Keys 48…56 use Cori Samuel's reading. Keys 57…59 use Howard Dratch's reading. Outside the range, the outer samples transpose. |

The Switchback oscillator renders are original. Other recorded layers use edited takes from [Versilian Studios VCSL](https://github.com/sgossner/VCSL) and [LibriVox](https://librivox.org/a-dream-within-a-dream-by-edgar-allan-poe/). Each recorded instrument has a local SOURCES.md with the original file names or cut times. Keep it alongside the samples. The synthesizer asset generator leaves these recordings alone.

### Timing a recorded part

[kit.music.cuts](../kit/music/cuts.str) schedules a resident recording into an offline 48 kHz stereo club bus. The caller owns both the source and bus. Positions inside a recording use native sample frames. Bus positions and durations use 48 kHz frames. Attack and release are in seconds. For example, to move a syllable 1.5 semitones down while keeping it exactly two beats long, use the following inside a function with a club session pointer `a`, allocator `alloc` and loaded sample pointer `take`.

```strata
let cue = cuts.Cue {
    at: c.frame(a, 16.0), gate: c.frame(a, 8.0),
    tune: -1.5, fit: true, gain: 0.67,
    highpass: 92.0, attack: 0.006, release: 0.039,
}
if !cuts.place(alloc, take, a.air, cue) {
    return false
}
```

- `first` and `end` select a half-open slice. End zero uses the end of the file. The resampler and time stretcher cannot read adjacent cuts.
- With fit off, gate is the maximum duration. Gate zero plays the full transposed slice. Reverse starts at the end of the slice.
- With fit on, supply a nonzero gate. Stereo WSOLA fits the selected recording before rate conversion. Set rhythm for percussive transients. Time stretch for each segment must remain within 0.25…4 after accounting for pitch. For rhythmically important syllables, set landmark to a native frame relative to the selected start and beat to an output frame relative to the cue start. Reverse reflects the output landmark.
- Invalid settings return false. At the end of the destination bus the part is shortened and faded. Fit uses temporary memory and belongs outside the audio callback. For live keyboard playing use the saved sampler regions instead.

## Source recordings and checks

The eleven WAVs generated by the performer example are original synthesized performances printed at 48 kHz, 24-bit stereo. Rebuild them from the checkout root with `strata run examples/performer_assets.str`. This overwrites those factory files. Keep custom recordings in a copied instrument with a new ID. For a recorded singing or speaking voice, replace the reel in that copy, then update each playback start, exclusive end, root pitch and region to match the recording. Keep zero crossings or short fades at slice boundaries.

The wire source has a 2048-sample delay. Its lowest reliable fundamental scales with the sample rate, about 24 Hz at 48 kHz and 47 Hz at 96 kHz. The fixed 48 kHz phrase renderer is offline. The live instrument and vocoder take their rate from the host.

Run `strata test kit/tests/performer.str --both --no-cache` from the checkout root. The wider suite is in `tests/run_studio.ps1`.

## Playing patterns and bows

[Ember Cello](../kit/synth/factory/strings/ember/instrument.sinst) has two velocity layers at 13 recorded pitches, with the stronger bow beginning at 0.62. [Flint Spiccato](../kit/synth/factory/strings/flint/instrument.sinst) alternates up to two short takes per pitch. Play in the recorded range of MIDI 36 through 77 for natural attacks. Both instruments use the sampler. Their source and license notes live beside their manifests.

[Cell](../kit/music/ostinato.str) appends one run of notes to a music phrase. Set `size` to the number of scale degrees, `period` to the length of the index pattern and `rhythm` to the length of the velocity pattern. Negative indices play below the root. A zero pulse advances both patterns in silence. Keep passing the accumulated step count as phase across chords, or pass zero to restart. For example, this plays a seven-step pattern with sixteen accents across two chords.

```strata
use kit.music.ostinato as ost
use kit.music.phrase as ph
use kit.synth.performer as ps

fn pattern(x: *ph.Line) -> bool {
    x.sound = ps.Patch { family: 13, decay: 0.14 }
    var cell = ost.Cell { period: 7, size: 3, swing: 0.04 }
    if !cell.append(x, 0.0, 47, 0, 16, 0.84, 0.0) { return false }
    return cell.append(x, 16.0, 43, 16, 16, 0.86, 0.17)
}
```

[Production rides](../kit/music/production.str) accept fractional left and right echo taps from 0.125 through 16 sixteenths. The left and right inputs feed the opposite delay lines. Either tap can be longer. Feedback accepts both polarities up to a magnitude of 0.93. The hall has independent damping, width and decay. Room decay and level control the near reflections. These settings are fixed per render. The echo and wash lanes automate the send and return.

## Low register and voice recording

In [phrase](../kit/music/phrase.str), `fundamental` feeds the centred low bus and `gain` controls the body. Set `sub_octave` to true for a sub one octave lower. Keep the resulting pitch in the audible range. `sub_drive` and `sub_harmonic` change the saturation and second partial before clipping. A phase-aligned second partial keeps each full cycle centred. The body filter uses `crossover` in Hz only when a sub is present. `accent_db` emphasizes the first 72 ms of accented notes. Its default is zero.

[The cabinet](../kit/music/bass_bus.str) processes an entire body bus in place before the mix. Mix defaults to zero for exact bypass. Focus, rolloff and low_cut are in Hz. The wet path uses low_cut (default 158 Hz, range 60–460 Hz) both before the drive and again in reverse after the speaker filter to reject bass regenerated by clipping. The clipper uses a centred 2× half-band interpolator and decimator. Allow one additional stereo float buffer for offline processing. Existing nonzero settings will sound different on re-render. Attack ranges from -1 for softened edges to 1 for more punch. Spread uses a filtered, delayed difference that cancels in mono. Use the separate sub bus for low frequencies.

[The speech harmonizer](../kit/music/harmony.str) takes a resident SampleData and writes to a 48 kHz club bus. `Double.key` and `interval` set the two carrier pitches in MIDI and semitones. `tune` applies semitone varispeed to the recording. Set `tune` to zero to keep speech timing unchanged. Formant shifts only the synthesis filters. The wet release may extend up to three decay times after the gated recording and is clipped to the bus. Place returns false for invalid ranges or an empty placement.

For a less abrasive Motor sustain, set `Patch.motor_relief` between zero and one. Zero preserves the original sound. The first 51 ms stay unchanged. Both shapers then back off and the tonal core comes forward as the low pass closes. Decay controls the transition time. Joined notes continue the same transition. A value around 0.77 is a useful starting point for extended notes with rising color.

[Independent sub voice](../kit/synth/sub_voice.str) keeps phase across note changes. Call `register(hz, 36.0)` once per note to fold its pitch into 36–72 Hz, with the upper endpoint excluded. Use a zero floor for literal pitch. Call `Voice.ramp(hz, gain, frames)` on each change and `Voice.tick(sample_rate)` once per frame. Passing a zero pitch releases at the last pitch. A new ramp starts from the current pitch and gain. The optional second and third harmonics default to zero. Duplicate the mono output to the sub bus and keep it out of body distortion.

[Driven saw](../kit/synth/saw_drive.str) is a low-level mono note voice with stereo output. Start a State once per phrase with a Patch. Pass the current pitch in Hz, sample rate and cutoff in Hz to tick each frame, and apply the gate envelope to its output. Keep ticking during short rests for continuous phase. Restarting clears both filters and phase. There is no automatic amplitude envelope or sub oscillator.

For a narrow pulse, try one voice with resonance 1.35, asymmetry 0.38 and steps 11. For a wider texture, try 16 voices with detune 51 cents, width 0.94, steep enabled and asymmetry zero. Gain sets the linear drive into a hard clipper with adjustable positive and negative thresholds. The front filter is 12 dB/octave or 24 with steep enabled. Steps from 2 through 65536 quantize the clipped waveform at intervals of 1/steps. Zero disables this stage. Both nonlinear stages run at 4×. Highpass and ceiling limit the return in Hz. When layering a clean sub, gate it separately and check the crossover in mono.

The pluck advances its fractional string delay on a slower clock only when the requested period exceeds the ring. The filter, pitch bend and playback rate continue at the session rate. The low-C regression test covers 44.1, 48, 96 and 192 kHz.
