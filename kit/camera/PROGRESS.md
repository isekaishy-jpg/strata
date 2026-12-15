# kit/camera — Camera 1 Progress & Evidence Ledger

- **Compiler**: `strata 1.7.0` (`C:\Users\Weaver\.gemini\antigravity\scratch\strata\target\release\strata.exe`)
- **Workspace**: `C:\Users\Weaver\.gemini\antigravity\scratch\strata` (`Strata3D` kept strictly read-only)
- **Runner**: `powershell -ExecutionPolicy Bypass -File tests/run_camera.ps1` (supports `-Quick`)

## Stage & Evidence Table

| Stage | Scope | Files | Status | Measured Evidence |
|---|---|---|---|---|
| S1 | Core allocation-free vertical stabilization, baselines & interpolation | `kit/camera/{stabilize,baselines,interpolate}.str` | **DONE** | 0 heap allocs; `1,000,000` updates in `229.9 ms` (`230 ns` median, `241 ns` p95); flat scaling across `1 / 32 / 256` cameras (`~23.4 ms / 100k`) |
| S2 | Isolated Pogo adapter, clearance interface/guard & picking helpers | `kit/camera/{pogo_adapter,clearance}.str` | **DONE** | `PhysicsClearance` (boxes + `TriMesh`): `531 ns/query`; `0` leaks under `strata rails --memory` (`82,397` instructions) |
| S3 | Quantitative synthetic acceptance (60/120/240 Hz, 60–240 Hz render cadences, negative controls) | `tests/camera_synthetic.str` | **DONE** | `6/6` passed `--both --no-cache` + `strata rails --memory` (`56.5M` instructions, exit 0). 120 Hz RMS reductions: **6 Hz = 69%**, **10 Hz = 81%**, **15 Hz = 86%** (10 mm & 20 mm). Climb `<=40 mm` & `<2 mm` after `0.3s` rest; sudden `0.20 m`/`0.40 m` `>=80%` tick 1 & `0` overshoot; clean jump `<2 mm`; carrier `<2 mm` |
| S4 | Real Pogo route fixtures & clearance verification | `tests/camera_pogo.str`, `tests/camera_clearance.str` | **DONE** | `3/3` + `3/3` passed `--both --no-cache`. Physics trajectory hash bit-for-bit identical with camera on vs off; lip/heightfield vertical jitter reduced `>40%`; refused stand under low tunnel ceiling never invents rise; elevator & jump verified |
| S5 | Standalone Camera Lab, CSV/PNG exporter, minimal consumer & benchmarks | `examples/camera_{lab,min,bench}.str`, `examples/out/camera/*` | **DONE** | `camera_lab.exe` (`161 KB`, `0.68s` build); `CAMERA_EXPORT_OK files=5` (CSV traces + visually inspected PNG plots & lab frame); `CAMERA_LAB_SMOKE_OK frames=24 ticks=81`; `CAMERA_MIN_OK` |
| S6 | Verification runner & Strata3D handoff docs | `tests/run_camera.ps1`, `kit/camera/{README,ENGINE_HANDOFF}.md` | **DONE** | Verified end-to-end by `tests/run_camera.ps1` |

## Residual Notes / Deferred Items
- Third-person camera arms, scripted splines, head bob, screen shake, and cinematic camera rigs are explicitly out of scope for Camera 1.
- Strata3D live integration is deferred to Codex per ownership boundaries (mapped in `kit/camera/ENGINE_HANDOFF.md`).
