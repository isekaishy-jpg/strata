# `kit.procgen`: noise, sampling and heightmaps

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/procgen/heightmap.str`).

Deterministic, with no OS dependency and explicit allocators; noise and shaping allocate nothing.

## Modules

- `kit.procgen.noise`: Deterministic lattice hashing (`hash2`, `hash3`, `hash_f64`), 2D/3D Value, Perlin (including seamlessly tileable `perlin2_tile`), Simplex (`simplex2`, `simplex3`), Worley/Cellular (`worley2`, `worley3` returning `f1`, `f2`, `edge`, `cell_id`), plus `fbm2`/`fbm3`, `ridged2`, and domain-warped `warp2`.
- `kit.procgen.sample`: Bridson's `O(N)` 2D Poisson-disk sampler (`poisson_disk_2d`), Halton & Roberts' R2 low-discrepancy sequences, `WeightedTable` discrete sampling, and shaping curves (`smoothstep`, `smootherstep`, `remap`, `terrace`).
- `kit.procgen.heightmap`: `Heightmap` elevation grid with `fill_fbm`, `fill_ridged`, `apply_island_mask`, `apply_terrace`, `thermal_erode`, `normalize`, `sample_bilinear`, and direct export to `kit.media.image.Image` (`to_grayscale_image`, `to_normal_image`).

## Verification

```powershell
.\target\release\strata.exe test kit\tests\procgen.str --both --no-cache
```

### Independent sampling cells

`sample.Cells.query` writes a caller-owned slice in row-major cell order.
Reserve width × height entries. A null result leaves the output untouched.
One candidate per signed cell competes with every lower-priority-number
candidate within the separation radius, including neighbours beyond the
requested region. `halo()` reports that support in cells. Density thins
the surviving set without moving existing points. Keep seed and spacing
fixed across neighbouring queries. Radius is bounded to four cells.
`poisson_disk_2d` retains its sequential generator and output order.
See `kit/tests/procgen_cells.str` for parallel replay and border tests.
