# kit.openpbr — ASWF OpenPBR Surface v1.1.2 for Strata

Pure-Strata CPU implementation of **ASWF OpenPBR Surface v1.1.2** (pinned commit `51b14a8afa42441881254d22a5fe807a95f35591`). Zero Vulkan, window, GPU, or external runtime dependencies.

## Modules
- `kit.openpbr.color`: Exact IEC sRGB transfer functions, `Color3`, `LinearSrgb`/`LinearRec2020`/`AcesCg` conversions, robust `Frame` & `ShadingPoint`.
- `kit.openpbr.surface`: Canonical 41-input `Surface` record (27 floats, 9 color3, 4 vec3 geometry-bound, 1 bool), `ParamDesc` inventory, absent-vs-zero `present_mask`, `validate`, `sanitize`, offline drift check.
- `kit.openpbr.bsdf`: Deterministic `f64` reference evaluator, Heitz VNDF importance sampler, exact dielectric Fresnel & TIR, F82-tint conductor, energy-preserving Oren–Nayar rough diffuse, anisotropic GGX, Airy thin film, energy-aware tinted clear coat (v1.1.2 inward+outward transmittance), Charlie fuzz sheen, thick/thin transmission & Beer-Lambert slab transport, single-application thin-walled subsurface (v1.1.2 #321), and a raster comparison evaluator with finite roughness floors.
- `kit.openpbr.texture`: CPU `Texture2D` (sRGB vs linear data), `ParamBinding`, Reoriented Normal Mapping (`rnm_blend`), exact-sum-255 `quantize_weights_unorm8`, height-aware 4-layer blend, and all 3 distinct layering operations (`blend_params`, `mix_bsdf_eval`/`sample`, physical coat).
- `kit.openpbr.paint`: Indexed-mesh 4-layer `PaintLayer` with backface rejection, connected-surface BFS isolation, UV-seam welded continuity, per-layer locks, undo/redo, mesh revision checks, LOD reprojection, and text persistence.
- `kit.openpbr.io`: Versioned `.opbr` document persistence, MaterialX `open_pbr_surface` XML subset reader/writer, and glTF 2.0 + KHR extensions adapter with machine-readable `LossFlags`.
- `kit.openpbr.render`: Deterministic CPU studio renderer & 11 procedural OpenPBR presets with PNG output via `kit.media.png`.

## Reusing a validated material

Use `bsdf.compile_surface(&surface)` once for stable authored parameters. A null result means validation failed. Treat the returned snapshot as immutable and compile again after edits. `bsdf.prepare_compiled(&snapshot, point)` still prepares the shading frame, incident medium and outgoing direction for each hit. The key ignores presence metadata and inactive geometry vectors. Compare actual parameters before relying on hash equality. The kit contains no device pointers or renderer quality settings.

`texture.blend_params` interpolates parameters and takes the dominant authored frame, with ties going to the second surface. `mix_bsdf_eval` and `mix_bsdf_sample` combine complete distributions and reject invalid or empty mixtures. Raster finish stacking in Strata3D blends mapped parameters before shading. Stack alpha stores height. It does not control cutout coverage.

## Running Tests & Benchmarks
```powershell
powershell -ExecutionPolicy Bypass -File tests/run_openpbr.ps1 -Mode all
```

## Renderer boundary

The kit evaluates local surface scattering. The finite slab sums internal reflections, and the medium helpers integrate single scattering along a segment and normalized diffusion over a disk. These are building blocks for a transport integrator. The studio preview does not trace arbitrary scene volumes. The thin-film function uses three representative wavelengths.

The separate Strata3D example exercises the opaque Vulkan path. Its extended binding rejects transmission, subsurface and thin-walled materials. MaterialX import covers a single constant-input surface and reports graph connections. The glTF adapter returns parameters and conversion losses. See [coverage](COVERAGE.md) and [verification](PROGRESS.md).
