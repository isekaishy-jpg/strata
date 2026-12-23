# `kit.audio`: playback, decoding, mixing and capture

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/audio/audio_buffer.str`).

A port of miniaudio **0.11.26** (public domain / MIT-0) to Strata, Windows x86_64 only
(WASAPI). Translated from the C source, not from memory, and checked against real
miniaudio builds: where behaviour differs, the difference is listed here and in the
module where it happens.

Reference copy: `miniaudio.h` (96,949 lines). It embeds dr_wav, dr_flac and dr_mp3
(`ma_dr_*`), so there is no separate dependency. Line numbers below are in that file.

## Rules

1. **Errors are `T ! core.AudioErr`.** Names follow `ma_result`. `AtEnd` is returned only
   when nothing could be read because the end was already reached.
2. **Visibility:** `up` for the public API; everything else private. Only `up` names
   cross a module boundary.
3. **Formats and channels** come from `core.str`: `Format`, `bytes_per_frame`, `CHANNEL_*`
   (values equal miniaudio's, so a channel map is a `[]u8`).
4. **Anything that can be read is a `source.DataSource`** (the `ma_data_source_vtable`).
   Types satisfy it structurally; do not import `source` just to implement it.
5. **Device loss is a state, not a hang.** No control call waits on the audio thread
   without a timeout. A lost device reports `DeviceLost` through the notification
   callback and stops cleanly.
6. **Nothing on the audio thread allocates, blocks, or does file I/O.** Streaming
   decodes happen on resource-manager job threads. The one allocation the device still
   makes on its audio thread is whatever COM itself allocates when it reopens a stream
   after a loss or reroute, plus a new converter if the new device's format differs.
7. **Graph code gets a `GRAPH-REWRITE` comment.** Strata's graph modules have not
   been designed ([docs/graphs.md](../../docs/graphs.md)), so hand-built graph wiring (the node graph, the engine's sound/group
   attachment, the pull recursion) is written to be replaced. Each tag says what the
   language-level graph would replace.
8. **Tests:** one file per area under `tests/audio_<area>.str`, run with
   `strata test tests/audio_<area>.str`; `tests/strata_suites.rs` runs them all, in a
   release build and a `--debug` one, under `cargo test --test strata_suites`. Expected values come from real miniaudio builds or
   independent numpy/scipy/libsndfile output (fixtures in `kit/tests/fixtures/audio/`), not
   from typed-in numbers. Two traps worth knowing when writing tests: a `catch` handler
   that ends in `return` returns from the whole test function, so asserts after it never
   run (put error-case checks in a helper returning `bool`); and always prove a test can
   fail by breaking an expectation once.

## Modules

| Module | Ports | miniaudio.h lines |
|---|---|---|
| `core` | `ma_result`, `ma_format`, `ma_channel` | 4196, 4280, 5714 |
| `source` | `ma_data_source_vtable` | 5849 |
| `source_base` | `ma_data_source_base`: loop, range, loop points, chaining | 59337-60170 |
| `audio_buffer` | `ma_audio_buffer_ref`, `ma_audio_buffer` | 60170-60719 |
| `paged_buffer` | `ma_paged_audio_buffer` | 60719-61108 |
| `convert` | `ma_pcm_*` format conversion, dither, clip, volume, mix | 44805-47340 |
| `channels` | channel maps, `ma_channel_converter` | 54478-56101, 57274-58296 |
| `resample` | `ma_linear_resampler`, `ma_resampler` | 53228-54478 |
| `dataconv` | `ma_data_converter`, and a `DataSource` that reads through one | 56101-57274 |
| `ring` | `ma_rb`, `ma_pcm_rb` | 58296-59337 |
| `util` | aligned alloc, frame helpers, `ma_lcg` | 44805, 14090 |
| `filter` | biquad, lpf, hpf, bpf, notch, peak, shelves | 47340-50561 |
| `effects` | `ma_delay`, `ma_gainer`, `ma_panner`, `ma_fader` | 50561-52059 |
| `spatial` | `ma_spatializer`, listener | 52059-53228 |
| `gen` | `ma_waveform`, `ma_noise` | 68364-70211 |
| `wav`, `flac`, `mp3` | dr_wav, dr_flac, dr_mp3 | 62130-66581 |
| `decoder`, `encoder` | `ma_decoder`, `ma_encoder` (WAV) | 63052-68364 |
| `wasapi`, `device` | WASAPI backend, `ma_context`, `ma_device` | 21783-, 43359-44600 |
| `job`, `resource` | `ma_job_queue`, `ma_resource_manager` | 18657-19450, 70211-73877 |
| `graph`, `graph_nodes` | `ma_node_graph`, node base, built-in nodes | 73877-76806 |
| `engine` | `ma_engine`, `ma_sound`, `ma_sound_group` | 76806-80600 |

Six modules are not part of the port, miniaudio having no equivalent: three add the basics a
game audio layer wants, and three serve pitched and streamed samples (`kit.synth`, `kit.music`):

| Module | Contents |
|---|---|
| `tween` | `Tween`, along a curve of `kit.math.ease`, and `Param`, an audio-thread value that moves to a new target over N frames; control threads retarget it through a wait-free mailbox |
| `clock` | an exact integer tick clock driven by the audio thread (frames-per-tick, ticks per second or bpm; speed, pause), readable from any thread |
| `mixer` | `TweenNode`, `TweenedSound`, `Track` (a group with a tweened volume), a small `Send`, and tick-based scheduling (`start_on_tick`, `stop_on_tick`). Tags: `GRAPH-REWRITE` |
| `bandlimit` | sinc reconstruction of interleaved PCM at any position (`read`), and a four-phase true-peak measure (`Peak4`) |
| `sample_stream` | a disk-backed random-access cache for pitched voices: a pinned attack and paged reads; the audio thread never waits for I/O |
| `stream_pool` | a bounded set of workers that serve `sample_stream`'s pages |

Test files: `audio_core` (util, convert, ring, source base,
audio buffer), `audio_dsp`, `audio_resample`, `audio_codecs`, `audio_device`,
`audio_graph`, `audio_resource`, `audio_engine`, `audio_extras` (tween, clock, mixer) and
`audio_oracle` (the core modules against real miniaudio).

## Deviations from miniaudio

Each is also noted in the module where it happens.

**Strata shape**
- Read results: C returns a result and a frame count together. `DataSource.read` returns
  the count, with `AtEnd` only when nothing was read; a short read means the end.
- Frame counts and sizes are `i64` where miniaudio uses `ma_uint32`/`ma_uint64`.
- Every owner takes a `mem.Allocator` when it is made, in place of miniaudio's
  allocation callbacks: `engine_init(alloc, cfg)`, `cfg.manager_init(alloc)`,
  `device.context_init(alloc, ...)`, `cfg.graph_init(alloc, g)`, decoders, the encoder,
  filters, effects and the rest. What an owner makes (a sound, a node, a device, a
  resource source) uses its owner's allocator. The audio thread and the job threads use
  it too, so it must be one they may share, as the heap is.
- Objects with links (nodes, sounds, the device) are allocated and returned as pointers;
  `device.init` returns a library-owned `*Device`.
- Wide-character paths, the log, the VFS layer (replaced by Strata file I/O), custom
  decoder/resampler backends and the preallocated-heap APIs (`*_get_heap_size`,
  `*_init_preallocated`) are not ported.

**Fixed bugs in miniaudio's own code** (found by comparing with real builds; the port
does the intended thing)
- Channel converter, u8 mono-out: divides by the output channel count (1) instead of the
  input count, so 8-bit mixes to mono are never averaged.
- Channel converter, s24 shuffle: zeroes the middle byte of every sample.
- Channel converter, u8 weights path: starts from 0x00 instead of silence (0x80).
- Channel converter, s16 mono-out: divides a signed sum by an unsigned count, so negative
  sums come out wrong for more than two channels and floor(sum/2) for two.

**Differences from real miniaudio kept on purpose, each pinned by a test**
- `source_base` loop points: miniaudio gives up and returns short at the second wrap
  (its empty-loop counter is never reset); the port resets it on any read that returned
  frames. A forward seek that meets the end returns the frames skipped (miniaudio:
  `AtEnd`, 0 frames). A cursor beyond the range or loop end returns `AtEnd` (miniaudio's
  unsigned clamp does not clamp and reads past the range). A three-hunk patch that makes
  all three match C is in `kit/tests/fixtures/audio/oracle_port_patches.diff`.
- `filter`: `clear_cache` clears every channel's history; miniaudio's clears channel 0
  only (and lpf1's clears the coefficient).
- `spatial`: vector normalising uses `1/sqrt` (exact); miniaudio's default SSE2 build uses
  `rsqrtss` (about 4e-4 off). Positions use a wait-free double buffer, not a spin lock.
- `convert`: float to integer follows miniaudio's reference code. Its SSE2 build differs
  only for `f32` to `s16` with inputs outside [-1, 1]. `volume_db_to_linear(-20)` is one
  float ulp off libm's `powf`.
- `mp3`: bit-exact with dr_mp3's scalar build in s16 and f32. The default SSE2 build sums
  the DCT in another order and differs in the last bit on some samples.
- `device`: a `DeviceLost` notification exists; the stream opens at the device's own rate
  and the data converter resamples (`no_auto_convert_src` defaults to true); only the
  console role triggers a reroute; capture packets flagged silent come back as zeros.
- `graph`: no channel conversion between buses (miniaudio has none either: `attach`
  returns `InvalidOperation`). Detach and uninit wait for the audio thread at most
  `detach_timeout_ms`, then return `Timeout` and keep the node's memory.
- `resource`: every wait is bounded by `wait_timeout_ms` and an object is leaked, not
  freed, after a timeout. The `DataSource` read pads an underrun with silence (the raw
  `read_frames` reports `Busy`). Page size is configurable.
- `engine`: a node whose output channel count is not the engine's gets spatialization
  switched off. Engine gain in dB is computed in double.
- `effects`: stereo gainer ramps step two frames at a time as miniaudio's scalar code
  does (so the float rounding is identical), and gainers with more than 32 channels use
  miniaudio's per-sample path. miniaudio's SSE2 build also steps 6 channels in pairs; the
  port follows the scalar build.

**Quirks of miniaudio worth knowing** (the port matches them)
- A resource-manager stream with a range answers `Busy` to every read.
- The default pinned listener is 0, not "closest"; `set_pinned_listener_index` rejects
  "closest", so the closest-listener path is dead.
- The graph reads 0 frames and the engine clock does not advance while nothing is
  attached to the endpoint.
- In a mix, a non-newest attachment whose start time is more than 480 frames into a block
  is skipped for that block when the engine's `period_size_in_frames` is 0. Offline
  scheduling tests must set a period size; the engine's time then counts whole periods.
- Sounds and groups with pitch enabled get a one-frame resampler delay (use
  `SOUND_FLAG_NO_PITCH` when exact timing matters).
- `ma_rb_seek_read` can move the reader past the writer.

## Not in scope

Other backends, exclusive mode, duplex, Ogg Vorbis/Opus (miniaudio does not build them
in), custom decoder plug-ins, WAV encoding of RF64/W64, and miniaudio features that exist
only for other platforms.
