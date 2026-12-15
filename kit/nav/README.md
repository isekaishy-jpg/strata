# `kit.nav` — Pure-Strata 3D Navigation Stack

A reusable, multi-layer 3D navigation stack written in pure Strata with zero Win32, GPU, Vulkan, or global state dependencies inside `kit/nav/`.

## Module Map

| Module | Milestone | Purpose |
|---|---|---|
| `kit.nav.types` | 01 | `NavStatus`, `ProfileId` (Pedestrian/Cart), `BuildConfig`, generational `PolyRef`/`LinkRef`, floor-division tile/cell coordinates, deterministic PRNG/FNV-1a, `QueryFilter`, independent `OracleGraph` exact Dijkstra solver. |
| `kit.nav.raster` | 02–03 | `InputScene` (boxes, yaw-rotated boxes, ramps, indexed triangles, area volumes), conservative 2D-clipped triangle rasterization, multi-layer column spans, headroom/slope/step/drop filters, conservative distance-transform erosion across tile borders, region tagging. |
| `kit.nav.mesh` | 04 | Maximal convex polygon extraction (collapsing flat expanses while preserving holes & vertical layers), shared-edge portals, cross-tile seam stitching (including partial edges & T-junctions), `NavLink`s, structural `validate_mesh`. |
| `kit.nav.query` | 05 | Zero-alloc `find_nearest` (elevation-aware, never snaps across floors), `sample_height`, `distance_to_wall`, `raycast_surface`, `move_along_surface`, seeded `random_reachable_point`. |
| `kit.nav.plan` | 06 | Caller-scratch zero-alloc resumable weighted A* (`plan_begin`/`plan_step`/`plan_path`, admissible heuristic with cheap long links, partial paths) and robust 2D funnel string-pulling (`smooth_corridor`) with link splitting & raycast validation fallback. |
| `kit.nav.dynamic` | 07 | `NavWorld` owning base geometry + dynamic AABB/yaw-rotated blockers + cost volumes + cheap O(1) link toggles, atomic tile+border rebuild with rollback on failure, tile unload/reload, corridor generation validation. |
| `kit.nav.links` | 08 | Typed traversal links (`Shutter`, `Lift`, `ExtendingBridge`, `GapJump`, `OneWayDrop`), host `PlatformState` contract, deterministic FIFO `ReservationTable` (in-transit safety refusal on cancel, timeouts), explicit `decide_wait_or_reroute`. |
| `kit.nav.follow` | 09 | Reusable `CorridorFollower` (lookahead, corner slowdown, braking, arrival, stuck/replan) + `to_pogo_input` bridge for `kit.physics.pogo.Controller`. |
| `kit.nav.freight_scene` | 09/13 | Unified Freight Exchange acceptance scene generating nav geometry, `kit.physics.world.Body` colliders, and traversal links from one source. |
| `kit.nav.crowd` | 10 | 3D spatial hash (disjoint vertical levels perform 0 cross-level neighbor checks) + deterministic RVO local avoidance with stable `agent.id` tie-breaking, overlap recovery, static wall push, and deadlock detection. |
| `kit.nav.field` | 11 | Multi-goal reverse Dijkstra `FlowField` (strict progress, version invalidation) and per-tile connected-component `HierarchyGraph`. |
| `kit.nav.bake` | 12 | Explicit little-endian versioned `.snav` binary format (header+payload FNV-1a checksum, zero leaks on any truncation/mutation) and `.navgeo` text geometry parser. |

## Incremental geometry (`NavWorld` groups)

`NavWorld` holds keyed geometry groups; the scene passed to `NavWorld.build` is group 0. `set_group(key, &scene)` adds or replaces a group, and `remove_group(key)` drops it. Replacing a group marks dirty only the tiles near triangles that were added or removed (area-volume changes dirty the whole group). `commit_dirty` rebuilds each dirty tile from just the triangles that reach it and creates tiles that did not exist before. The result equals a full `build_navmesh` of the same geometry, tile for tile, because a tile field depends only on the set of triangles reaching it.

**Commits are transactional.** A failed `commit_dirty` publishes nothing: the previous mesh and its handle generations stay valid. The dirty tiles stay queued, so group, blocker and cost-volume changes stay pending, never lost. The next `commit_dirty` retries them whether or not the same geometry is submitted again, and further changes can pile up meanwhile.

`build_navmesh` buckets triangles per tile before rasterizing, so a full build no longer scans every triangle for every tile.

## Verification & Tools

```powershell
powershell -ExecutionPolicy Bypass -File tests/run_navigation.ps1
```

- **Live Navigation Lab**: `examples/out/nav/NavLab.exe` (keys: `V` Plan/3D, `F` Floor cutaway, `O` Dynamic blocker, `D` Shutter, `M/T/C` Mesh/Portals/Paths, `Space` Pause, `Right` Step, `R` Reset, `Esc` Quit).
- **Offline CLI**: `examples/out/nav/nav_tool.exe <bake|inspect|validate|query|dump|benchmark>`.
- **External Consumer**: `examples/nav_consumer.str`.
