# Strata Navigation 1 — Progress Ledger

- **Start Compiler**: `strata 1.7.0` (`target/release/strata.exe`)
- **Finish Compiler**: `strata 1.7.0` (`target/release/strata.exe`)
- **Output Directory**: `examples/out/nav/`
- **Design Note on `kit.ds` Inspection**:
  - `kit.ds.astar` is a 2D 4-connected integer grid (`i64` costs, allocates per call, no multi-layer/directed links or resumable budget).
  - `kit.ds.dijkstra` is single-shot `i64` adjacency-list search without caller scratch or capabilities.
  - `kit.ds.bvh` is 2D (`min_x/y..max_x/y`), whereas multi-layer navmeshes overlap in XZ and separate in Y.
  - Therefore `kit.nav` implements specialized zero-alloc caller-scratch 3D tiled spatial indexing, resumable `f64` weighted A* with directed links/capabilities, and an independent `OracleGraph` reference solver in `kit/nav/types.str`.

| Milestone | Title | Status | Actual Files | Command & Result | Measured Results / Notes |
|---|---|---|---|---|---|
| 01 | Types, tolerances & oracle | DONE | `kit/nav/types.str`, `tests/nav_m01_types.str` | `strata test tests/nav_m01_types.str` (rel & `--debug`): 2/2 PASS | Pedestrian/Cart profiles, exact floor-div across negative seams, generational handles, OracleGraph exact Dijkstra |
| 02 | Geometry ingestion & multilayer raster | DONE | `kit/nav/raster.str`, `tests/nav_m02_raster.str` | `strata test tests/nav_m02_raster.str` (rel & `--debug`): 1/1 PASS | Multi-layer tunnel/overpass (zero vertical leaks), reversed winding rejected, shuffle invariant, limit enforced |
| 03 | Traversability & profile clearance | DONE | `kit/nav/raster.str`, `tests/nav_m03_clearance.str` | `strata test tests/nav_m03_clearance.str` (rel & `--debug`): 2/2 PASS | Pedestrian passes 1.5m slit (1 region) while Cart splits (2 regions); 1.6m low beam blocks Ped, passes Cart; 35-deg ramp & sheer ledge |
| 04 | Polygons, portals & adjacency | DONE | `kit/nav/mesh.str`, `tests/nav_m04_mesh.str` | `strata test tests/nav_m04_mesh.str` (rel & `--debug`): 2/2 PASS | 1,024-cell flat hall -> <=2 polys, pillar hole preserved, reciprocal cross-tile seams across negative coords & 2 layers, 0 validator errors |
| 05 | Spatial queries | DONE | `kit/nav/query.str`, `tests/nav_m05_query.str` | `strata test tests/nav_m05_query.str` (rel & `--debug`): 1/1 PASS | Overpass/tunnel Y-extent isolation, surface raycast across hole, wall distance/normal, move_along_surface slide, seeded random points |
| 06 | Planning & path smoothing | DONE | `kit/nav/plan.str`, `tests/nav_m06_plan.str` | `strata test tests/nav_m06_plan.str` (rel & `--debug`): 1/1 PASS | 1-node resumable budget == unlimited A*, U-bend funnel smoothing, partial path, cheap long-link admissible heuristic |
| 07 | Dynamic world, cache & invalidation | DONE | `kit/nav/dynamic.str`, `tests/nav_m07_dynamic.str` | `strata test tests/nav_m07_dynamic.str` (rel & `--debug`): 1/1 PASS | Yaw-rotated blocker across seam, lower-floor isolation, removal restores topology, atomic rollback, unload/reload gen bump, 1000 toggles 0 allocs |
| 08 | Traversal actions & reservations | DONE | `kit/nav/links.str`, `tests/nav_m08_links.str` | `strata test tests/nav_m08_links.str` (rel & `--debug`): 1/1 PASS | 120Hz extending bridge (5.5m + 0.27m lock), gap jump Ped vs Cart, door clearance, 1-place 5m lift FIFO + in-transit cancel refusal |
| 09 | Following & physics consumer | DONE | `kit/nav/follow.str`, `kit/nav/freight_scene.str`, `tests/nav_m09_follow.str` | `strata test tests/nav_m09_follow.str` (rel & `--debug`): 1/1 PASS | Real `kit.physics.pogo` lift ride + 1.5m gap jump, 30Hz vs 60Hz fixed-tick bit-identical parity |
| 10 | Crowds & local avoidance | DONE | `kit/nav/crowd.str`, `tests/nav_m10_crowd.str` | `strata test tests/nav_m10_crowd.str` (rel & `--debug`): 2/2 PASS | Head-on exchange (<0.12m overlap), 8/8 ring swap, 0 cross-level checks, shuffle invariance, 64 dense agents finite |
| 11 | Shared destinations & large searches | DONE | `kit/nav/field.str`, `tests/nav_m11_field.str` | `strata test tests/nav_m11_field.str` (rel & `--debug`): 1/1 PASS | FlowField exact A* parity, strict cost decrease (zero cycles), HierarchyGraph separates vertical floors in same tile, version invalidation |
| 12 | Portable baked data & CLI tool | DONE | `kit/nav/bake.str`, `examples/nav_tool.str`, `tests/nav_m12_bake.str`, `examples/out/nav/nav_tool.exe` | `strata test tests/nav_m12_bake.str` (rel & `--debug`): 2/2 PASS; `nav_tool.exe` 105 KB | Byte-stable `.snav`, full header+payload FNV-1a checksum, EVERY truncation `0..len-1` & 120 mutations rejected with 0 live bytes |
| 13 | Navigation Lab (Win32 + headless + smoke) | DONE | `examples/nav_lab.str`, `examples/out/nav/NavLab.exe`, `examples/out/nav/nav_contact_sheet.png` | `NavLab.exe --headless` & `--smoke`: PASS | 201 KB exe; 4 PNGs + 2x2 contact sheet visually verified; `--smoke` 6/6 distinct frame hashes + resize + clean close |
| 14 | Consumer, benchmarks, runner & docs | DONE | `examples/nav_consumer.str`, `examples/nav_bench.str`, `tests/run_navigation.ps1`, `kit/nav/README.md`, `kit/nav/ENGINE_HANDOFF.md` | `powershell -ExecutionPolicy Bypass -File tests/run_navigation.ps1`: ALL PASS (12/12 suites rel & `--debug`, 18/18 tests) | `hot_allocs=0`, nearest `743 ns`, raycast `1.65 us`, plan+smooth `21 us`, FlowField `43 us`, crowd opt `-10% to -13%` (`512a: 8.62 -> 7.75 ms`) |
