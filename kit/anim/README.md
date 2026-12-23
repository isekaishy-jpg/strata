# `kit.anim`: 3D animation

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/anim/bake.str`).

Clips, rigs, blending, skinning and inverse kinematics on the CPU, with no window, GPU or file access.

## Modules

| Module | What it holds |
|---|---|
| `kit.anim.math` | Unit `Quat` (`nlerp`, `slerp`, `from_axis_angle`, `from_between_vectors`, `to_mat4`, `from_mat4`), `Trs`, checked `mat4_inverse`, `mat4_transform_normal`, and conversions to row-major and column-major `[16]f32` |
| `kit.anim.clip` | Immutable `Clip` and its checked `ClipBuilder`; `Step`, `Linear` and glTF `CubicSpline` tracks of scalars, translations, rotations, scales and morph weights; markers; sampling by binary search or with a `Cursor` for sequential play |
| `kit.anim.player` | `Player` (`Once`, `Loop`, `PingPong`), negative and zero rates, marker crossing into the caller's event slice, `seek`, `snapshot` and `restore` |
| `kit.anim.rig` | Immutable `Rig` (joints in any order, cycles refused), reusable `Pose` (`eval_globals`, `eval_dirty`), attachment sockets, skinning palettes |
| `kit.anim.skin` | CPU linear-blend skinning into the caller's memory, morph deltas, weight checks, exact and conservative bounds |
| `kit.anim.blend` | `JointMask`, `blend_two`, `blend_multi`, `blend_additive`, 1D and 2D blend spaces, and `ControllerDef` with `ControllerState`, a state machine whose crossfades can be interrupted |
| `kit.anim.root_motion` | `RootDelta` taken from a clip (`extract_advance`), `strip_root_from_pose`, crossfade blending of deltas |
| `kit.anim.ik` | `solve_aim`, `solve_two_bone`, `solve_fabrik`, foot locking (`update_foot_lock`) and `RetargetMap` between rigs |
| `kit.anim.interchange` | Decoded glTF 2.0 rigs, skins and clips into the kit's own (`import_gltf_rig`, `import_gltf_clip`, `import_scene_clip`), and a glTF writer for fixtures |
| `kit.anim.bake` | The `.sanim` file: `bake_clip`, `load_clip`, and `reduce_clip`, which thins keys within an error bound |

## Conventions

| | |
|---|---|
| **Units** | Metres, seconds, radians |
| **Axes** | Right-handed, Y up: `+X` right, `+Z` forward, `+X × +Y = +Z`, as glTF 2.0 and `kit.physics` |
| **Rotation** | Right-hand rule about each axis |
| **Quaternions** | `Quat { x, y, z, w }`, unit length, identity `(0, 0, 0, 1)`, glTF's order |
| **Matrices** | Column vectors, `p' = M * p`; `global = parent * local`; `M = T * R * S` |
| **Matrices** | `[4][4]f64` held by columns, `m[column][row]`, the translation in `m[3]`. `mat4_to_col_f32` gives the column-major `[16]f32` of glTF, Vulkan and GLSL; `mat4_to_row_f32` the row-major one |
| **Normals** | Transformed by the cofactor of the upper-left 3×3 (`mat4_transform_normal`), never by the 4×4 |
| **Degenerate input** | `normalize` gives the identity for a zero or nonfinite quaternion; `slerp` and `nlerp` take the shorter way round; a singular matrix has no inverse (`null`) |

## A frame, in order

1. **Play.** `Player.advance(&clip, dt, out_events)` or `ControllerState.step(...)`, then act on the events returned.
2. **Root motion**, when used: `extract_advance`, hand the `RootDelta` to whatever moves the character, then `strip_root_from_pose` so that the mesh stays on it.
3. **Hierarchy.** `pose.eval_globals(&rig)`, or `pose.eval_dirty(&rig)` after changing a few joints.
4. **Corrections**, when wanted: aim, two-bone, FABRIK, foot lock.
5. **Output.** `pose.compute_skin_palette_col_f32(&rig, mesh_global_inv, out)` for a shader, or `skin.deform_mesh` on the CPU; `pose.socket_global` for attachments. A joint's matrix is `inverse(mesh_global) * joint_global * inverse_bind`.

## What the caller owes

- **Ownership.** `Clip`, `Rig` and `ControllerDef` own their memory, from the allocator they were made with, until freed. `Pose`, `Cursor`, `Player` and `ControllerState` are made once per instance; advancing, sampling, evaluating and skinning then allocate nothing, and write into the caller's slices.
- **Skin weights.** Decode every joint and weight set together and pass one vertex at a time to `skin.influences`. `InfluencePolicy.Strict` refuses more than four influences; otherwise the number returned is the weight discarded, and `null` means the source was refused.
- **Morphs.** Give `import_scene_clip` the number of morph targets of every source node. `deform_mesh` takes one weight for each whole span of deltas, target by target, and one matrix per skin joint (a mesh with only morphs may pass one identity). A refused call changes no output, and its bounds are invalid.
- **Mirrored joints.** A negative blended determinant turns the tangent's handedness round once, in mesh space.
- **`.sanim` files.** `load_clip` checks the magic, version, counts, exact length and an FNV-1a checksum before it allocates, then each track: its component count must be its kind's (`clip.kind_components`), its ranges inside the file, its times increasing. The checksum finds damage; it does not prove who wrote the file.

## Tools and tests

- `examples/anim_tool.str` bakes and inspects clips from the command line; `examples/anim_lab.str` is a window to look at them in; `examples/anim_consumer.str` is a small program using the kit.
- `powershell -ExecutionPolicy Bypass -File tests/run_animation.ps1` runs the suites in both builds, the examples and the benchmarks.
