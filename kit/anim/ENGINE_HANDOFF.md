# Strata3D Engine Handoff Contract (`kit.anim`)

This document defines the exact integration boundary between `kit.anim` (pure Strata, CPU-only) and **Strata3D** (Vulkan renderer, glTF container parser, gameplay physics/character controller).

## 1. Coordinate & Matrix Boundary

- **Units & Axes**: Right-handed Y-up, meters, seconds, radians, `+Z` forward, column-vector `M * v`, `global = parent * local`, `M = T * R * S`.
- **Storage Conversion**: `kit.math.linalg.Mat4` is row-major (`f64`). For Vulkan UBO/SSBO upload and glTF 2.0 `inverseBindMatrices`, use `Pose.compute_skin_palette_col_f32(&rig, mesh_global_inv, out_slice)` or `am.mat4_to_col_f32` / `am.mat4_from_col_f32`, which produce standard column-major `[16]f32` (`out[col * 4 + row]`, translation at indices `12, 13, 14`).
- **Skinning Formula** (glTF 2.0 §3.7.3.2):
  `jointMatrix[s] = inverse(meshGlobalTransform) * jointGlobalTransform[skinJoints[s]] * inverseBindMatrix[s]`.
- **Normals**: Always transform normals by the inverse-transpose / signed cofactor of the upper-left 3×3 (`am.mat4_transform_normal`), never by the 4×4 matrix with translation.

## 2. Per-Frame Integration Order

1. **Advance Playback / State Machine**: Call `Player.advance(&clip, dt, out_events)` or `ControllerState.step(&def, &rig, clips, dt, &pose, out_events)`. Dispatch returned `FiredEvent`s (sound/VFX/footsteps) on the gameplay thread.
2. **Root Motion (if enabled)**: Extract `RootDelta` via `rm.extract_advance(...)`, feed into the physics character controller (`kit.physics.pogo`), and call `rm.strip_root_from_pose(cfg, &rig, &pose)` so the visual mesh stays attached to the collider.
3. **Evaluate Hierarchy**: Call `pose.eval_globals(&rig)` (or `pose.eval_dirty(&rig)`).
4. **Procedural Post-Pass (Optional)**: Run `ik.solve_two_bone`, `ik.solve_fabrik`, `ik.solve_aim`, or `ik.update_foot_lock` against engine raycasts.
5. **Export to Renderer**:
   - **GPU Skinning**: Call `pose.compute_skin_palette_col_f32(&rig, mesh_global_inv, staging_slice)` and upload to the per-frame skinning SSBO.
   - **CPU Skinning / Software Fallback**: Call `skin.deform_mesh(src_verts, morph_deltas, morph_weights, palette, out_verts)` and use the returned exact `Aabb` (or precomputed `compute_conservative_bounds`) for frustum culling.
   - **Attachments**: Read `pose.socket_global(&rig, socket_idx)` for weapons, lamps, or camera mounts.

## 3. Asset Pipeline (`.gltf` -> `.sanim`)

- Decode glTF JSON/GLB buffers in `Strata3D/src/engine/gltf.str` and pass flat slices into `interchange.import_gltf_rig` and `interchange.import_gltf_clip`.
- Offline-bake clips with `bake.reduce_clip` + `bake.bake_clip` (or `anim_tool.exe bake <out.sanim> --reduce`).
- Load at runtime with `bake.load_clip(alloc, bytes)` — validates magic `"SANM"`, version `1`, hard counts, exact byte length, and FNV-1a checksum before allocating.

## Checked ingestion

Decode all glTF joint and weight sets together. Pass one vertex at a time
to `skin.influences`. Use `InfluencePolicy.Strict` unless explicitly
accepting top-four reduction. The returned number is discarded weight,
and null means the source was rejected. Supply the number of morph
targets for every source node to `interchange.import_scene_clip`.
For `deform_mesh` use one weight per complete target-major delta span
and one matrix per skin joint. A morph-only mesh can use a one-entry
identity palette. A failed preflight leaves output unchanged and the
returned bounds invalid. A negative blended determinant flips tangent
handedness once in mesh space.

