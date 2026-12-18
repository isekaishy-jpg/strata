# OpenPBR Surface v1.1.2 — 41-Input Coverage Matrix

CPU entries describe the Strata evaluator. GPU entries describe the Strata3D layered binding and its opt-in raster approximations. The plain opaque conversion drops advanced inputs and reports those losses. See the engine rendering notes for direct, indirect and environment differences. The glTF column indicates an adapter mapping. Consult its loss flags before export.

| # | Input Name | Type | Default | Valid Domain | Unit | Color Role | Spec | CPU Status | GPU Status | Interchange | Test | Notes / Limits |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | `base_weight` | float | `1.0` | `[0, 1]` | — | Data | §4.1 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | Scales diffuse/metal base |
| 1 | `base_color` | color3 | `(0.8, 0.8, 0.8)` | `[0, 1]^3` | — | SceneLinear | §4.1 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | Diffuse albedo / conductor F0 |
| 2 | `base_diffuse_roughness` | float | `0.0` | `[0, 1]` | — | Data | §4.1 | Evaluated | Live (Forward+) | OPBR / MtlX | `openpbr_bsdf`, `openpbr_deep` | EON with polynomial directional albedo |
| 3 | `base_metalness` | float | `0.0` | `[0, 1]` | — | Data | §4.1 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Dielectric/conductor mix |
| 4 | `specular_weight` | float | `1.0` | `[0, inf)` | — | Data | §4.2 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | Dielectric F0 / conductor F82 scale |
| 5 | `specular_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.2 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_bsdf` | Dielectric tint / conductor edge tint |
| 6 | `specular_roughness` | float | `0.3` | `[0, 1]` | — | Data | §4.2 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | GGX `alpha = r^2` (floor `0.055` GPU) |
| 7 | `specular_ior` | float | `1.5` | `(0, inf)` | IOR | Data | §4.2 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_bsdf` | Relative to coat when coated |
| 8 | `specular_roughness_anisotropy` | float | `0.0` | `[0, 1]` | — | Data | §4.2 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Anisotropic GGX in `mesh.frag` |
| 9 | `transmission_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.3 | Evaluated | Opt-in glass / slab | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_smoke` | Opaque binding rejects it |
| 10 | `transmission_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.3 | Evaluated | Opt-in glass / slab | OPBR / MtlX | `openpbr_bsdf` | Beer transmittance at `transmission_depth` |
| 11 | `transmission_depth` | float | `0.0` | `[0, inf)` | m | Data | §4.3 | Evaluated / External | Opt-in glass / slab | OPBR / MtlX | `openpbr_bsdf` | `eval_slab_transport` & `MediumContract` |
| 12 | `transmission_scatter` | color3 | `(0, 0, 0)` | `[0, 1]^3` | — | SceneLinear | §4.3 | External (`MediumContract`) | Unsupported (CPU only) | OPBR / MtlX | `openpbr_core` | Populates `MediumContract.sigma_s` |
| 13 | `transmission_scatter_anisotropy` | float | `0.0` | `[-1, 1]` | — | Data | §4.3 | External (`MediumContract`) | Unsupported (CPU only) | OPBR / MtlX | `openpbr_core` | Populates `MediumContract.anisotropy_g` |
| 14 | `transmission_dispersion_scale` | float | `0.0` | `[0, 1]` | — | Data | §4.3 | Evaluated | Unsupported (CPU only) | OPBR / MtlX (lost glTF) | `openpbr_bsdf`, `openpbr_io` | RGB Cauchy dispersion in slab transport |
| 15 | `transmission_dispersion_abbe_number` | float | `20.0` | `(0, inf)` | — | Data | §4.3 | Evaluated | Unsupported (CPU only) | OPBR / MtlX | `openpbr_bsdf` | Abbe `V_d` number |
| 16 | `subsurface_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.4 | Evaluated / External | Opt-in local approximation | OPBR / MtlX (lost glTF) | `openpbr_bsdf`, `openpbr_io` | Thin-walled eval + `MediumContract.sss_mfp` |
| 17 | `subsurface_color` | color3 | `(0.8, 0.8, 0.8)` | `[0, 1]^3` | — | SceneLinear | §4.4 | Evaluated | Opt-in local approximation | OPBR / MtlX | `openpbr_bsdf` | Single application in thin-walled mode (v1.1.2 #321) |
| 18 | `subsurface_radius` | float | `1.0` | `[0, inf)` | m | Data | §4.4 | External (`MediumContract`) | Opt-in local approximation | OPBR / MtlX | `openpbr_core` | Mean free path scale in metres |
| 19 | `subsurface_radius_scale` | color3 | `(1, 0.5, 0.25)` | `[0, 1]^3` | — | SceneLinear | §4.4 | External (`MediumContract`) | Opt-in local approximation | OPBR / MtlX | `openpbr_core` | Per-channel MFP multiplier |
| 20 | `subsurface_scatter_anisotropy` | float | `0.0` | `[-1, 1]` | — | Data | §4.4 | Evaluated | Opt-in local approximation | OPBR / MtlX | `openpbr_bsdf` | Thin-walled refl/trans lobe split |
| 21 | `fuzz_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.5 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Charlie sheen + albedo-scaling conservation |
| 22 | `fuzz_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.5 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf` | Sheen reflectance tint |
| 23 | `fuzz_roughness` | float | `0.5` | `[0, 1]` | — | Data | §4.5 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf` | Microflake roughness |
| 24 | `coat_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_io` | Full dual-lobe in `openpbr_eval.glsl` |
| 25 | `coat_color` | color3 | `(1, 1, 1)` | `[0, 1]^3` | — | SceneLinear | §4.6 | Evaluated | Live (layered) | OPBR / MtlX (approx glTF) | `openpbr_bsdf` | v1.1.2 inward+outward transmittance verified |
| 26 | `coat_roughness` | float | `0.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf` | Coat GGX roughness (delta limit at 0) |
| 27 | `coat_roughness_anisotropy` | float | `0.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | Live (layered) | OPBR / MtlX (lost glTF) | `openpbr_bsdf` | Coat GGX anisotropy |
| 28 | `coat_ior` | float | `1.6` | `(0, inf)` | IOR | Data | §4.6 | Evaluated | Live (layered) | OPBR / MtlX | `openpbr_bsdf` | Coat IOR & relative base IOR modulator |
| 29 | `coat_darkening` | float | `1.0` | `[0, 1]` | — | Data | §4.6 | Evaluated | Live (layered) | OPBR / MtlX (approx glTF) | `openpbr_bsdf`, `openpbr_io` | Internal-reflection base darkening |
| 30 | `thin_film_weight` | float | `0.0` | `[0, 1]` | — | Data | §4.7 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf`, `openpbr_deep` | Airy RGB interference coverage |
| 31 | `thin_film_thickness` | float | `0.5` | `[0, inf)` | um | Data | §4.7 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf` | Film thickness in micrometers |
| 32 | `thin_film_ior` | float | `1.4` | `(0, inf)` | IOR | Data | §4.7 | Evaluated | Live (layered) | OPBR / MtlX / glTF | `openpbr_bsdf` | Film refractive index |
| 33 | `emission_luminance` | float | `0.0` | `[0, inf)` | cd/m^2 | Data | §4.8 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | HDR preserved |
| 34 | `emission_color` | color3 | `(1, 1, 1)` | `[0, inf)^3` | — | Emission | §4.8 | Evaluated | Live (Forward+) | OPBR / MtlX / glTF | `openpbr_core`, `openpbr_bsdf` | HDR preserved |
| 35 | `geometry_opacity` | float | `1.0` | `[0, 1]` | — | Data | §4.9 | Evaluated | Binary opaque / continuous glass | OPBR / MtlX / glTF | `openpbr_core` | Separate from optical transmission |
| 36 | `geometry_thin_walled` | bool | `false` | `{false,true}` | — | Data | §4.9 | Evaluated | Opt-in thin sheet | OPBR / MtlX (lost glTF) | `openpbr_bsdf`, `openpbr_io` | Thin sheet mode |
| 37 | `geometry_normal` | vec3 | geom N | non-zero | — | GeometryVec | §4.9 | Evaluated | Layer override | OPBR / MtlX | `openpbr_core`, `openpbr_layers` | `defaultgeomprop`; separate from texture maps |
| 38 | `geometry_coat_normal` | vec3 | geom N | non-zero | — | GeometryVec | §4.9 | Evaluated | Live (layered) | OPBR / MtlX | `openpbr_core` | Independent coat frame in `PreparedBsdf` |
| 39 | `geometry_tangent` | vec3 | geom T | non-zero | — | GeometryVec | §4.9 | Evaluated | Layer override | OPBR / MtlX | `openpbr_core` | Preserves mirrored UV handedness |
| 40 | `geometry_coat_tangent` | vec3 | geom T | non-zero | — | GeometryVec | §4.9 | Evaluated | Live (layered) | OPBR / MtlX | `openpbr_core` | Independent coat frame in `PreparedBsdf` |

### Numerical and binding limits

The continuous CPU BSDF is single-scatter GGX with compensated rough diffuse.
`eval_realtime_approx` applies raster roughness floors to the CPU evaluation.
It retains CPU transport and cannot predict screen visibility, texture filtering
or raster coverage. `tests/openpbr_energy.str` integrates the full sphere with
a stratified solid-angle grid and checks the sampler, including rejected events.
Rough thick transmission now rejects back-facing half vectors, keeps a proposal
for visible facets beyond the macroscopic critical angle, and reports its
conditional PDF separately. Re-render offline transmission references.

`energy.lookup` and `energy.multiple` are separate optional Schlick, isotropic
GGX estimates. Use `python kit/openpbr/generate_energy.py` with NumPy and SciPy
to regenerate `ggx_table.str`. Version 1 uses 32 roughness steps in [0.055,1],
32 view angles concentrated near grazing and 65,536 scrambled Sobol samples per
entry. The table stores FP32 directional albedo, fifth-power Fresnel moment,
cosine-weighted average and view cosine. See [visible-normal sampling](https://jcgt.org/published/0007/04/01/)
and the [separable compensation formula](https://google.github.io/filament/Filament.md.html#materialsystem/improvingthebrdfs/energylossinspecularreflectance).

The standard Strata3D opaque binding still rejects transmission, subsurface and
thin sheets. Its separate `slab` conversion targets unmixed isotropic glass,
opaque-background refraction, analytic sky reflection and optional inside exit.
`bind_diffusion` handles uncoated diffuse dielectrics with a local footprint.
Thickness controls the fraction of the normalized disk retained on the front.
The complement is a bounded backlight term for punctual and distant lights.
Neither approximation transports illumination between neighbouring surfaces.
External medium coefficients, RGB dispersion and arbitrary nested interfaces
remain outside these bindings. Raw geometry overrides are directions in the
layer shading frame's world space. Emission through coat and fuzz uses the
outgoing direction only. Texture interchange and CPU sampling remain independent.

