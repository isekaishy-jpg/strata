# ASWF OpenPBR Surface v1.1.2 — Provenance & Attribution

- **Specification**: Academy Software Foundation OpenPBR Surface v1.1.2, pinned to commit `51b14a8afa42441881254d22a5fe807a95f35591` (Apache-2.0).
  - Paper source `index.html`: SHA-256 `309aa1032a838e71a83b95d9780a9058d67b72587455fc9774c3f8623d2f5527`
  - Parameterization `parametrization.md.html`: SHA-256 `63c4b6c169a5d806ac44b0ef77b6e12399871f2a5a1246a81e24bfe2b987494b`
  - MaterialX reference `reference/open_pbr_surface.mtlx`: SHA-256 `c2ec253b9002fd64bd732aab12f31edc75d9f2fe1c2584f1be9031e844c7d477`
- **All Strata and GLSL code in `kit/openpbr` and Strata3D `openpbr*` modules is independently written from the specification equations.**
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
- **External reference renderer comparison**: MaterialX/OSL upstream CLI renderer is not installed in this offline environment; independent verification uses closed-form analytic fixtures, independent Gauss-Legendre / Monte Carlo quadrature, reciprocity, white-furnace energy conservation, and mutation tests.
