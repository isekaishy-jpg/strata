# `kit.openpbr`: ASWF OpenPBR Surface v1.1.2

Reference for Strata `v1.10.5`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/openpbr/bsdf.str`).

A CPU implementation of the ASWF OpenPBR Surface v1.1.2 (pinned commit `51b14a8afa42441881254d22a5fe807a95f35591`), with no Vulkan, window, GPU or other runtime dependency.

## Modules

- `kit.openpbr.color`: Exact IEC sRGB transfer functions, `Color3`, `LinearSrgb`/`LinearRec2020`/`AcesCg` conversions, robust `Frame` & `ShadingPoint`.
- `kit.openpbr.surface`: Canonical 41-input `Surface` record (27 floats, 9 color3, 4 vec3 geometry-bound, 1 bool), `ParamDesc` inventory, absent-vs-zero `present_mask`, `validate`, `sanitize`, offline drift check.
- `kit.openpbr.bsdf`: Deterministic `f64` reference evaluator, Heitz VNDF importance sampler, exact dielectric Fresnel & TIR, F82-tint conductor, energy-preserving Oren–Nayar rough diffuse, anisotropic GGX, Airy thin film, energy-aware tinted clear coat (v1.1.2 inward+outward transmittance), Charlie fuzz sheen, thick/thin transmission & Beer-Lambert slab transport, single-application thin-walled subsurface (v1.1.2 #321), and a raster comparison evaluator with finite roughness floors.
- `kit.openpbr.texture`: CPU `Texture2D` (sRGB vs linear data), `ParamBinding`, Reoriented Normal Mapping (`rnm_blend`), exact-sum-255 `quantize_weights_unorm8`, height-aware 4-layer blend, and all 3 distinct layering operations (`blend_params`, `mix_bsdf_eval`/`sample`, physical coat).
- `kit.openpbr.paint`: Indexed-mesh 4-layer `PaintLayer` with backface rejection, connected-surface BFS isolation, UV-seam welded continuity, per-layer locks, undo/redo, mesh revision checks, LOD reprojection, and text persistence.
- `kit.openpbr.io`: Versioned `.opbr` document persistence, MaterialX `open_pbr_surface` XML subset reader/writer, and glTF 2.0 + KHR extensions adapter with machine-readable `LossFlags`.
- `kit.openpbr.render`: Deterministic CPU studio renderer & 11 procedural OpenPBR presets with PNG output via `kit.media.codec.png`.
- `kit.openpbr.energy` and `kit.openpbr.ggx_table`: an optional GGX multiple-scattering estimate (`energy.lookup`, `energy.multiple`) and the table it reads, made by `generate_energy.py`.

## Reusing a validated material

Use `bsdf.compile_surface(&surface)` once for stable authored parameters. A null result means validation failed. Treat the returned snapshot as immutable and compile again after edits. `bsdf.prepare_compiled(&snapshot, point)` still prepares the shading frame, incident medium and outgoing direction for each hit. The key ignores presence metadata and inactive geometry vectors. Compare actual parameters before relying on hash equality. The kit contains no device pointers or renderer quality settings.

`texture.blend_params` interpolates parameters and takes the dominant authored frame, with ties going to the second surface. `mix_bsdf_eval` and `mix_bsdf_sample` combine complete distributions and reject invalid or empty mixtures.

## The 41 inputs

"External" means the value goes into `MediumContract` for a transport integrator to use. The interchange column names the adapters that carry the input; see their `LossFlags` before exporting.

| Input Name | Type | Default | Valid Domain | Unit | Color Role | Spec | Evaluation | Interchange | Test | Notes / Limits |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `base_weight` | float | `1.0` | `[0, 1]` | — | Data | §4.1 | Evaluated | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | Scales diffuse/metal base |
| `base_color` | color3 | `(0.8, 0.8, 0.8)` | `[0, 1]^3` | — | SceneLinear | §4.1 | Evaluated | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | Diffuse albedo / conductor F0 |
| `base_diffuse_roughness` | float | `0.0` | `[0, 1]` | — | Data | §4.1 | Evaluated | OPBR / MtlX | `openpbr_bsdf`, `openpbr_deep` | EON with polynomial directional albedo |
| `base_metalness` | float | `0.0` | `[0, 1]` | — | Data | §4.1 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Dielectric/conductor mix |
| `specular_weight` | float | `1.0` | `[0, inf)` | — | Data | §4.2 | Evaluated | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | Dielectric F0 / conductor F82 scale |
| `specular_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.2 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Dielectric tint / conductor edge tint |
| `specular_roughness` | float | `0.3` | `[0, 1]` | — | Data | §4.2 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | GGX `alpha = r^2`; `eval_realtime_approx` has a floor |
| `specular_ior` | float | `1.5` | `(0, inf)` | IOR | Data | §4.2 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Relative to coat when coated |
| `specular_roughness_anisotropy` | float | `0.0` | `[0, 1]` | — | Data | §4.2 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Anisotropic GGX |
| `transmission_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.3 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Share of the base that transmits |
| `transmission_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.3 | Evaluated | OPBR / MtlX | `openpbr_bsdf` | Beer transmittance at `transmission_depth` |
| `transmission_depth` | float | `0.0` | `[0, inf)` | m | Data | §4.3 | Evaluated / External | OPBR / MtlX | `openpbr_bsdf` | `eval_slab_transport` & `MediumContract` |
| `transmission_scatter` | color3 | `(0, 0, 0)` | `[0, 1]^3` | — | SceneLinear | §4.3 | External (`MediumContract`) | OPBR / MtlX | `openpbr_core` | Populates `MediumContract.sigma_s` |
| `transmission_scatter_anisotropy` | float | `0.0` | `[-1, 1]` | — | Data | §4.3 | External (`MediumContract`) | OPBR / MtlX | `openpbr_core` | Populates `MediumContract.anisotropy_g` |
| `transmission_dispersion_scale` | float | `0.0` | `[0, 1]` | — | Data | §4.3 | Evaluated | OPBR / MtlX (lost glTF) | `openpbr_bsdf`, `openpbr_io` | RGB Cauchy dispersion in slab transport |
| `transmission_dispersion_abbe_number` | float | `20.0` | `(0, inf)` | — | Data | §4.3 | Evaluated | OPBR / MtlX | `openpbr_bsdf` | Abbe `V_d` number |
| `subsurface_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.4 | Evaluated / External | OPBR / MtlX (lost glTF) | `openpbr_bsdf`, `openpbr_io` | Thin-walled eval + `MediumContract.sss_mfp` |
| `subsurface_color` | color3 | `(0.8, 0.8, 0.8)` | `[0, 1]^3` | — | SceneLinear | §4.4 | Evaluated | OPBR / MtlX | `openpbr_bsdf` | Single application in thin-walled mode (v1.1.2 #321) |
| `subsurface_radius` | float | `1.0` | `[0, inf)` | m | Data | §4.4 | External (`MediumContract`) | OPBR / MtlX | `openpbr_core` | Mean free path scale in metres |
| `subsurface_radius_scale` | color3 | `(1, 0.5, 0.25)` | `[0, 1]^3` | — | SceneLinear | §4.4 | External (`MediumContract`) | OPBR / MtlX | `openpbr_core` | Per-channel MFP multiplier |
| `subsurface_scatter_anisotropy` | float | `0.0` | `[-1, 1]` | — | Data | §4.4 | Evaluated | OPBR / MtlX | `openpbr_bsdf` | Thin-walled refl/trans lobe split |
| `fuzz_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.5 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Charlie sheen + albedo-scaling conservation |
| `fuzz_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.5 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Sheen reflectance tint |
| `fuzz_roughness` | float | `0.5` | `[0, 1]` | — | Data | §4.5 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Microflake roughness |
| `coat_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_io` | A second lobe over the base |
| `coat_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.6 | Evaluated | OPBR / MtlX (approx glTF) | `openpbr_bsdf` | v1.1.2 inward+outward transmittance verified |
| `coat_roughness` | float | `0.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Coat GGX roughness (delta limit at 0) |
| `coat_roughness_anisotropy` | float | `0.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | OPBR / MtlX (lost glTF) | `openpbr_bsdf` | Coat GGX anisotropy |
| `coat_ior` | float | `1.6` | `(0, inf)` | IOR | Data | §4.6 | Evaluated | OPBR / MtlX | `openpbr_bsdf` | Coat IOR & relative base IOR modulator |
| `coat_darkening` | float | `1.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | OPBR / MtlX (approx glTF) | `openpbr_bsdf`, `openpbr_io` | Internal-reflection base darkening |
| `thin_film_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.7 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Airy RGB interference coverage |
| `thin_film_thickness` | float | `0.5` | `[0, inf)` | um | Data | §4.7 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Film thickness in micrometers |
| `thin_film_ior` | float | `1.4` | `(0, inf)` | IOR | Data | §4.7 | Evaluated | OPBR / MtlX / glTF | `openpbr_bsdf` | Film refractive index |
| `emission_luminance` | float | `0.0` | `[0, inf)` | cd/m^2 | Data | §4.8 | Evaluated | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | HDR preserved |
| `emission_color` | color3 | `(1, 1, 1)` | `[0, inf)^3` | — | Emission | §4.8 | Evaluated | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | HDR preserved |
| `geometry_opacity` | float | `1.0` | `[0, 1]` | — | Data | §4.9 | Evaluated | OPBR / MtlX / glTF | `openpbr_core` | Separate from optical transmission |
| `geometry_thin_walled` | bool | `false` | `{false,true}` | — | Data | §4.9 | Evaluated | OPBR / MtlX (lost glTF) | `openpbr_bsdf`, `openpbr_io` | Thin sheet mode |
| `geometry_normal` | vec3 | geom N | non-zero | — | GeometryVec | §4.9 | Evaluated | OPBR / MtlX | `openpbr_core`, `openpbr_layers` | `defaultgeomprop`; separate from texture maps |
| `geometry_coat_normal` | vec3 | geom N | non-zero | — | GeometryVec | §4.9 | Evaluated | OPBR / MtlX | `openpbr_core` | Independent coat frame in `PreparedBsdf` |
| `geometry_tangent` | vec3 | geom T | non-zero | — | GeometryVec | §4.9 | Evaluated | OPBR / MtlX | `openpbr_core` | Preserves mirrored UV handedness |
| `geometry_coat_tangent` | vec3 | geom T | non-zero | — | GeometryVec | §4.9 | Evaluated | OPBR / MtlX | `openpbr_core` | Independent coat frame in `PreparedBsdf` |

## Limits

The continuous CPU BSDF is single-scatter GGX with compensated rough diffuse.
`eval_realtime_approx` applies raster roughness floors to the CPU evaluation.
It retains CPU transport and cannot predict screen visibility, texture filtering
or raster coverage. `kit/tests/openpbr_energy.str` integrates the full sphere with
a stratified solid-angle grid and checks the sampler, including rejected events.
Rough thick transmission rejects back-facing half vectors, keeps a proposal
for visible facets beyond the macroscopic critical angle, and reports its
conditional PDF separately.

`energy.lookup` and `energy.multiple` are separate optional Schlick, isotropic
GGX estimates. Use `python kit/openpbr/generate_energy.py` with NumPy and SciPy
to regenerate `ggx_table.str`. Version 1 uses 32 roughness steps in [0.055,1],
32 view angles concentrated near grazing and 65,536 scrambled Sobol samples per
entry. The table stores FP32 directional albedo, fifth-power Fresnel moment,
cosine-weighted average and view cosine. See [visible-normal sampling](https://jcgt.org/published/0007/04/01/)
and the [separable compensation formula](https://google.github.io/filament/Filament.md.html#materialsystem/improvingthebrdfs/energylossinspecularreflectance).

The kit evaluates local surface scattering. The finite slab sums internal reflections, and the medium helpers integrate single scattering along a segment and normalized diffusion over a disk. These are building blocks for a transport integrator. The studio preview does not trace arbitrary scene volumes. The thin-film function uses three representative wavelengths.

MaterialX import covers a single surface with constant inputs and reports graph connections. The glTF adapter returns parameters and the losses of the conversion.

## Tests

`powershell -ExecutionPolicy Bypass -File tests/run_openpbr.ps1 -Mode all` runs the suites in both builds and the benchmark.

| Area | Check |
| --- | --- |
| Schema | `openpbr_core` checks all 41 names, types and defaults against a fixture from the pinned MaterialX surface definition. |
| Scattering | `openpbr_bsdf` covers Fresnel, F82 tint, IOR modulation, white furnace integration of EON, coat transmission, delta events, dispersion, finite slab energy and diffusion. |
| Numerical behavior | `openpbr_deep` checks reciprocity, sampling and randomized material inputs. |
| Layers and paint | `openpbr_layers` and `openpbr_paint` cover distinct mixing operations, connected vertices, seams, locks, undo, reprojection, quantization and persistence. |
| Interchange | `openpbr_io` checks native and MaterialX round trips, malformed literals and glTF losses. |

## Provenance and attribution

- **Specification**: Academy Software Foundation OpenPBR Surface v1.1.2, pinned to commit `51b14a8afa42441881254d22a5fe807a95f35591` (Apache-2.0).
  - Paper source `index.html`: SHA-256 `309aa1032a838e71a83b95d9780a9058d67b72587455fc9774c3f8623d2f5527`
  - Parameterization `parametrization.md.html`: SHA-256 `63c4b6c169a5d806ac44b0ef77b6e12399871f2a5a1246a81e24bfe2b987494b`
  - MaterialX reference `reference/open_pbr_surface.mtlx`: SHA-256 `c2ec253b9002fd64bd732aab12f31edc75d9f2fe1c2584f1be9031e844c7d477`
- **All Strata code in `kit/openpbr` is independently written from the specification equations.**
- **Equations & Models**:
  - Exact dielectric Fresnel (unpolarized) and F82-tint conductor Fresnel (Kutz et al. / OpenPBR §3.3).
  - Anisotropic GGX microfacet distribution & Smith height-correlated masking-shadowing + Heitz VNDF importance sampling (OpenPBR §3.2).
  - Energy-preserving Oren–Nayar, including the directional-albedo fit in [Portsmouth, Kutz and Hill (2024)](https://arxiv.org/abs/2410.18026).
  - Airy thin-film interference iridescence (Belcour & Barla 2017 / OpenPBR §3.8).
  - Charlie/Zeltner microflake fuzz sheen with albedo-scaling energy conservation (OpenPBR §3.7).
  - Energy-aware clear coat with inward/outward path-length transmittance `coat_color`, relative base IOR adjustment, and `coat_darkening` (OpenPBR §3.6, including v1.1.2 transmittance corrections).
  - Thin-walled diffuse reflection/transmission with single application of `subsurface_color` (OpenPBR v1.1.2 #321 / MaterialX #3066).
  - Thick dielectric refraction, total internal reflection, Beer-Lambert absorption, and Cauchy/Abbe dispersion (OpenPBR §3.5).
  - Reoriented Normal Mapping (Barré-Brisebois & Hill 2012) for detail normal composition.
