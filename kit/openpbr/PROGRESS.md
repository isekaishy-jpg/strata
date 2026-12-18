# OpenPBR verification

The model target is [ASWF OpenPBR Surface 1.1.2](https://github.com/AcademySoftwareFoundation/OpenPBR/tree/51b14a8afa42441881254d22a5fe807a95f35591). See [provenance](PROVENANCE.md) for pinned source digests. The kit runs without the renderer.

Run `./tests/run_openpbr.ps1 -Mode all` in the Strata checkout. The test runner exercises release and debug. The benchmark measures a CPU loop.

| Area | Check |
| --- | --- |
| Schema | `openpbr_core` checks all 41 names, types and defaults against a fixture from the pinned MaterialX surface definition. |
| Scattering | `openpbr_bsdf` covers Fresnel, F82 tint, IOR modulation, white furnace integration of EON, coat transmission, delta events, dispersion, finite slab energy and diffusion. |
| Numerical behavior | `openpbr_deep` checks reciprocity, sampling and randomized material inputs. |
| Layers and paint | `openpbr_layers` and `openpbr_paint` cover distinct mixing operations, connected vertices, seams, locks, undo, reprojection, quantization and persistence. |
| Interchange | `openpbr_io` checks native and MaterialX round trips, malformed literals and glTF losses. |

The companion Strata3D checkout has a standalone consumer under `examples/openpbr`. Run `./openpbr.ps1 -Mode all` there. The GPU comparisons measure agreement with this kit and do not certify equivalence to an independent production path tracer.
