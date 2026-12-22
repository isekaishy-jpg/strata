# `kit.camera`: first-person camera stabilization

Reference for Strata `v1.9.7`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/camera/baselines.str`).

Takes the small bumps of lips, seams and uneven ground out of a first-person eye's height, without delaying its look, its walk or its jumps. Metres, seconds, Y up, XZ horizontal.

## Modules

| Module | What it holds |
|---|---|
| `kit.camera.stabilize` | `Stabilizer` and its `Config`, `Sample` and `StepResult` |
| `kit.camera.pogo_adapter` | `PogoAdapter`, which makes a `Sample` from a `kit.physics.pogo.Controller`, and the `EyeOffsets` of standing and crouching |
| `kit.camera.clearance` | `PhysicsClearance`, which keeps the eye out of bodies and meshes; `guard_render_pose`; and picking rays (`view_ray`, `editor_brush_ray`, `interaction_ray`) |
| `kit.camera.interpolate` | `Motion`, between one tick's eye and the next's |
| `kit.camera.baselines` | A low-pass and a spring camera, to compare against in tests |

## Use

```strata
use kit.camera.stabilize as st
use kit.camera.interpolate as interp
use kit.math.linalg as v

var cam = st.Stabilizer.new(st.Config.walking())
var mot = interp.Motion {}

// In each fixed tick:
if cam.initialized { mot.capture(cam.eye) }
let res = cam.step(st.Sample { nominal_eye: raw_eye, grounded: is_grounded }, 1.0 / 120.0)
if !mot.valid { mot.capture(res.eye) }

// Once a drawn frame:
let displayed_eye = mot.sample(cam.eye, alpha)
```

With a pogo controller, `PogoAdapter.step(&cam, &ctrl, dt, discontinuous)` takes the place of `cam.step`, after the controller has ticked.

## What to rely on

- **Only the height changes.** X and Z pass through bit for bit. Yaw and pitch never enter: apply them live when drawing.
- **Nothing is fed back.** The camera does not move the player, and its heights must not go into physics.
- **`offset_y`** is `eye.y - raw_eye.y` in every result. Its ripple part stays within `max_offset`; with `stance_time` set, what is left of a crouch's blend is added to it and may be more.
- **A tick that is not taken** (a repeated one, a `dt` outside `min_dt` to `max_dt`, a value that is not finite) gives the last eye again and leaves the state alone.
- **Discontinuities.** Pass `discontinuous` on a spawn, a teleport or the first walking tick after flying, and call `mot.cut()`, so that nothing blends between places that are not joined. `cam.reset()` does the same from outside a tick.
- **Off means off.** With `enabled` false the raw eye comes out exactly.
- **Values.** `Stabilizer`, `PogoAdapter` and `Motion` are plain values: no allocation, nothing to free, any number at once. `PhysicsClearance` borrows its bodies and mesh for the query.
- **Interpolate once.** Capture the last eye before the tick, step once, sample once when drawing. `guard_render_pose` then checks the drawn eye without changing the stabilizer's. Cast picking rays from the eye that was drawn.

## Tools and tests

- `examples/camera_lab.str` shows the raw and the steadied view side by side; `examples/camera_min.str` is the least program that uses the kit.
- `powershell -ExecutionPolicy Bypass -File tests/run_camera.ps1` runs the suites, the memory checks and the benchmark; `-Quick` only the suites.
