# `kit.camera` — First-Person Camera Stabilization for Strata

Pure Strata, allocation-free first-person vertical camera stabilization with isolated `kit.physics.pogo` and clearance adapters.

## Design & Conventions
- **Units & Axes**: metres, seconds, Y up, XZ horizontal (`kit.math.linalg.Vec3`), right-handed yaw/pitch.
- **Zero heap allocations, zero global state**: `Stabilizer`, `PogoAdapter`, `Motion`, and `PhysicsClearance` are plain value types; run any number of independent cameras concurrently.
- **No physics side effects**: the camera never moves the player, modifies colliders, feeds filtered heights into physics, or influences jumping/grounding.
- **No look lag or horizontal lag**: XZ passes through bit-for-bit unchanged; raw mouse yaw/pitch is applied live at presentation time.

## Public Modules
| Module | Purpose |
|---|---|
| `kit.camera.stabilize` | Core `Config`, `Sample`, `StepResult`, `StepStatus`, `Stabilizer` (bounded vertical residual + slope trend predictor + soft large-step release + exact bypass). |
| `kit.camera.pogo_adapter` | Isolated `PogoAdapter` & `EyeOffsets` reading `Controller.crouching`, `active_height()`, `eye_pos()`, `carrier`, `ground`, `ground_is_mesh`, and `jumped`. |
| `kit.camera.clearance` | Optional `ClearanceQuery` interface, `PhysicsClearance` (`world.Body` + `TriMesh` sphere sweep with near-plane margin), stateless `guard_render_pose`, and crosshair picking rays (`view_ray`, `editor_brush_ray`, `interaction_ray`). |
| `kit.camera.interpolate` | Single-stage presentation interpolator `Motion` matching Strata3D's `engine.camera.Motion`. |
| `kit.camera.baselines` | Comparison baselines (`LowPassBaseline`, `SpringBaseline`) for quantitative evaluation & negative controls. |

## Quick Usage
```strata
use kit.camera.stabilize as st
use kit.camera.interpolate as interp
use kit.math.linalg as v

var cam = st.Stabilizer.new(st.Config.walking())
var mot = interp.Motion {}

// Inside fixed 120 Hz simulation tick:
if cam.initialized { mot.capture(cam.eye) }
let res = cam.step(st.Sample { nominal_eye: raw_eye, grounded: is_grounded }, 1.0 / 120.0)
if !mot.valid { mot.capture(res.eye) }

// At presentation time (once per render frame):
let displayed_eye = mot.sample(cam.eye, alpha)
```

## Verification & Lab
```powershell
powershell -ExecutionPolicy Bypass -File tests/run_camera.ps1        # full suite + Rails --memory + smoke + bench
powershell -ExecutionPolicy Bypass -File tests/run_camera.ps1 -Quick # fast inner-loop verification
.\examples\out\camera\camera_lab.exe                                 # interactive side-by-side Raw vs Stabilized lab
```
