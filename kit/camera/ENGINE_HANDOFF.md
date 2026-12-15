# Strata3D Integration Handoff — `kit.camera`

> **Read-only boundary**: No files in `C:/Users/Weaver/Documents/GitHub/Strata3D` were modified during Camera 1. This guide documents the exact wiring for Codex/host integration against `src/engine/camera.str`, `clock.str`, `host.str`, `render.str`, `terrain_session.str`, `tide_world.str`, `pogo_lab.str`, and `bay.str`.

## Ownership & Lifetimes
- **Caller/Game state owns**: `st.Stabilizer` (value), `pa.PogoAdapter` (value), and `engine.camera.Motion` (value). Zero heap teardown required.
- **Borrowed per-query**: `cl.PhysicsClearance` borrows `bodies: []world.Body` and `tri_mesh: ?*tm.TriMesh` strictly for the duration of `resolve(...)` or `guard_render_pose(...)`.

## Exact One-Tick Update & Single-Stage Interpolation Sequence
Do **not** interpolate twice and do **not** feed raw mouse look into `Stabilizer`. Capture the prior stabilized eye **before** advancing the fixed simulation tick, run `Stabilizer.step` **once** at 120 Hz, and sample `engine.camera.Motion` **once** at draw time:

```strata
use kit.camera.stabilize as st
use kit.camera.pogo_adapter as pa
use kit.camera.clearance as cl
use engine.camera as ecam

// Inside fixed 120 Hz step (e.g. Game.update / TerrainSession.step):
if cam_stab.initialized {
    cam_motion.capture(cam_stab.eye)
}
// 1. Advance physics controller (and moving bodies once, in order)
_ = ctrl.tick_scene(bodies, space, tri_mesh, inp, dt)
pw.advance(bodies, dt)

// 2. Stabilize nominal eye at fixed 120 Hz rate
let res = cam_adapter.step(&cam_stab, &ctrl, dt, just_teleported_or_spawned)
if just_teleported_or_spawned {
    cam_motion.cut()
    cam_motion.capture(res.eye)
}

// 3. Optional fixed-tick clearance clamp (e.g. low ceilings / beams)
var pc = cl.PhysicsClearance { bodies: bodies, tri_mesh: tri_mesh }
let safe = pc.resolve(res.raw_eye, res.eye, 0.12)
cam_stab.eye = safe.eye

// Inside draw(renderer) (once per render frame, with clock.fraction()):
let interp_eye = frame.eye(&cam_motion, cam_stab.eye)
// Optional stateless render-pose guard (never mutates cam_stab!):
let disp_eye = cl.guard_render_pose(&pc, raw_interp_eye, interp_eye, 0.12).eye
// Apply latest live yaw/pitch directly to render.look_at(disp_eye, disp_eye + fwd(yaw, pitch), focal)
// Crosshair picking uses the exact same displayed eye + latest orientation:
let pick_ray = cl.editor_brush_ray(disp_eye, yaw, pitch, 45.0)
```

## Mode Switches, Free Flight & Reset Hooks
- **Free flight toggle**: When entering free flight, initialize `fly_pos = disp_eye`, set `cam_stab.config.enabled = false` (or bypass `cam_stab` entirely), and call `cam_motion.cut()`. When returning to walking, re-enable `cam_stab`, call `cam_stab.reset()` + `cam_adapter.reset()` + `cam_motion.cut()`, and pass `discontinuous = true` on the first walking tick.
- **Spawn / respawn / unembed / scene reload (`F5`/`F9`)**: Call `cam_adapter.reset()`, `cam_stab.reset()`, and `cam_motion.cut()` so `Motion` never blends across unrelated positions.

## Read-Only Mapping Notes for Strata3D Consumers
1. **Terrain Lab (`src/engine/terrain_session.str`, `src/terrain_lab.str`)**:
   - Store `cam_stab: st.Stabilizer`, `cam_adapter: pa.PogoAdapter`, and `cam_motion: ecam.Motion` on `TerrainSession`.
   - In `TerrainSession.step`: capture `cam_motion` before `ctrl.tick_scene(..., &s.collision.trimesh, ...)`, run `cam_adapter.step`, and clamp with `PhysicsClearance { bodies: empty, tri_mesh: &s.collision.trimesh }`.
   - In `TerrainSession.respawn_validated` and `F` free-flight toggle: reset stabilizer/adapter and call `cam_motion.cut()`.
   - In `try_raycast_edit`: cast from `disp_eye` via `cl.editor_brush_ray(disp_eye, s.yaw, s.pitch, 45.0)`.
2. **Tidebreak (`src/tide_game.str`, `src/tide_world.str`)**:
   - Feed `PogoAdapter` from Tidebreak's `pogo.Controller` + deck/door `world.Body` slice; `Controller.carrier` automatically tracks moving platforms/lifts without double-applying carrier motion.
   - Use `cl.PhysicsClearance` against deck ceilings, hatch frames, and pocket doors.
3. **Pogo Lab (`src/pogo_lab.str`)**:
   - Drop-in `PogoAdapter` + `Stabilizer` after `Controller.tick_scene` and before `world.advance`; expose a single bypass toggle (`cam_stab.config.enabled`) to A/B compare on stairs, ramps, and moving platforms.
4. **Maintenance Bay (`src/bay.str`, `src/bay_scene.str`)**:
   - Wire `PogoAdapter` to `BayDemo.player` (`pogo.Controller`) with `PhysicsClearance` over `pogo_cols` (sliding bulkhead door leaves + overhead beams).
   - Reset & cut on `V` fly toggle, spawn reset, and `F5`/`F9` `.s3s` scene reload; drive crate picking/grabbing rays from `cl.interaction_ray(disp_eye, cam_yaw, cam_pitch, reach)`.
