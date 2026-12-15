# kit.procgen

Pure-Strata deterministic procedural generation kit (zero OS dependencies, explicit allocators, zero allocations in noise/shaping hot paths).

## Modules

- `kit.procgen.noise`: Deterministic lattice hashing (`hash2`, `hash3`, `hash_f64`), 2D/3D Value, Perlin (including seamlessly tileable `perlin2_tile`), Simplex (`simplex2`, `simplex3`), Worley/Cellular (`worley2`, `worley3` returning `f1`, `f2`, `edge`, `cell_id`), plus `fbm2`/`fbm3`, `ridged2`, and domain-warped `warp2`.
- `kit.procgen.sample`: Bridson's `O(N)` 2D Poisson-disk sampler (`poisson_disk_2d`), Halton & Roberts' R2 low-discrepancy sequences, `WeightedTable` discrete sampling, and shaping curves (`smoothstep`, `smootherstep`, `remap`, `terrace`).
- `kit.procgen.heightmap`: `Heightmap` elevation grid with `fill_fbm`, `fill_ridged`, `apply_island_mask`, `apply_terrace`, `thermal_erode`, `normalize`, `sample_bilinear`, and direct export to `kit.media.image.Image` (`to_grayscale_image`, `to_normal_image`).

## Verification

```powershell
.\target\release\strata.exe test tests\procgen.str --both --no-cache
```
