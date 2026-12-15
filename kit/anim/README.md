# `kit.anim` — Pure-Strata 3D Animation Kit

A self-contained, renderer-independent 3D animation library written in pure Strata with zero Win32, Vulkan, GPU, or filesystem dependencies inside `kit/anim/`.

## Module Map

| Module | Purpose |
|---|---|
| `kit.anim.math` | Unit `Quat` (`nlerp`, `slerp`, `from_axis_angle`, `from_between_vectors`, `to_mat4`, `from_mat4`), `Trs`, checked `mat4_inverse`, cofactor `mat4_transform_normal`, explicit row/column `[16]f32` conversions. See `CONVENTIONS.md`. |
| `kit.anim.clip` | Immutable `Clip`, validated `ClipBuilder`, `Step` / `Linear` / glTF `CubicSpline` interpolation, `Scalar`/`Translation`/`Rotation`/`Scale`/`MorphWeight` tracks, markers, stateless binary-search sampler, zero-alloc sequential `Cursor`. |
| `kit.anim.player` | `Player` (`Once`, `Loop`, `PingPong`), negative/zero playback rates, half-open marker crossing into caller-owned event slices, bounded loop overflow (`MAX_LOOPS_PER_STEP`), silent `seek`, `snapshot`/`restore`. |
| `kit.anim.rig` | Immutable `Rig` with topological `eval_order` (accepts shuffled joints, rejects cycles/nonfinite transforms), reusable zero-alloc `Pose` (`eval_globals`, `eval_dirty`), attachment `Socket`s, skinning matrix palettes (`Mat4` and column-major `[16]f32`). |
| `kit.anim.skin` | Caller-memory CPU linear-blend skinning, pre-skin `MorphDelta` application, top-4 weight normalization/validation, cofactor normal transform (zero translation leakage), exact & conservative deformed `Aabb`. |
| `kit.anim.blend` | `JointMask` (per-joint & subtree), `blend_two`, `blend_multi`, `blend_additive`, 1D & 2D barycentric blend spaces, phase sync, compiled `ControllerDef` + `ControllerState` with smooth zero-pop mid-crossfade interruption. |
| `kit.anim.root_motion` | SE(2)+Y root-motion extraction (`RootDelta`), turning-loop composition, in-place `strip_root_from_pose`, crossfade delta blending, speed-matched rate helper. |
| `kit.anim.ik` | Weighted `solve_aim` with angular limits, analytic `solve_two_bone` with pole vector, bounded iterative `solve_fabrik` for N-link chains, support-local `FootLockState` for ramps/moving platforms, cross-rig `RetargetMap`. |
| `kit.anim.interchange` | Decoded glTF 2.0 rig/skin/animation adapter (shuffled joints, column-major matrices, sheared-matrix rejection, multi-target morph unpacking) and pure-Strata glTF 2.0 JSON+base64 fixture serializer. |
| `kit.anim.bake` | Versioned little-endian `.sanim` binary serializer/deserializer with FNV-1a checksum, pre-allocation bounds/cap validation, constant folding, and bounded-error keyframe reduction. |

## Ownership & Hot-Path Rules

- Immutable assets (`Clip`, `Rig`, `ControllerDef`) own their backing buffers via the caller's `mem.Allocator` and are released via `.free()` / `.destroy()`.
- Per-instance mutable state (`Pose`, `Cursor`, `Player`, `ControllerState`) is allocated once at setup and performs **zero heap allocations** during steady-state `advance`, `sample_clip_to_pose`, `eval_globals`, `compute_skin_palette`, and `deform_mesh`.
- All hot outputs (events, palettes, deformed vertices) write directly into caller-owned slices.

## Verification

Run the full suite (11 test files in release & `--debug`, examples, CLI baker, `AnimLab.exe --headless` & `--smoke`, and release benchmarks):

```powershell
powershell -ExecutionPolicy Bypass -File tests/run_animation.ps1
```
