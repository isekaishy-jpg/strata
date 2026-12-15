# Strata3D Engine Integration Guide (`kit.nav`)

This document specifies how **Strata3D** integrates `kit.nav` with its Vulkan renderer, `kit.physics.pogo` character controller, moving platforms, and scene/asset pipeline.

## 1. Coordinate, Lifetime & Ownership Contract

- **Units**: Metres, Y-up, XZ horizontal, seconds. Floor division (`world_to_tile`) is used consistently across negative coordinates and tile seams.
- **Immutable Snapshots & Generational Handles**: Multiple agents and queries may read one `NavMesh` concurrently with caller-owned `PlannerScratch`. Every `PolyRef { tile_id, poly_idx, gen }` and `LinkRef { id, gen }` is validated on use; rebuilt or unloaded tiles bump `gen` and `mesh.version` so stale references return `NavStatus.StaleData` instead of silently aliasing.
- **Hot-Path Allocations**: `find_nearest`, `raycast_surface`, `move_along_surface`, `plan_path` (after `PlannerScratch.prepare`), `smooth_corridor`, `set_link_enabled`, and `CrowdSolver.step` (after warmup) perform **zero heap allocations**.

## 2. Export & Build Pipeline

1. **Static Geometry**: Export world static meshes / box colliders into `nr.InputScene` (`add_indexed_mesh`, `add_rotated_box`, `add_ramp_x`, `add_area_volume`) or `.navgeo` text files.
2. **Offline Bake**: Run `nav_tool.exe bake level.navgeo level_ped.snav` (and `--cart` for cart profile). Load at runtime via `bake.load_navmesh(alloc, bytes, true, expected_profile)`.
3. **Dynamic Edits**: Wrap `InputScene` in `dynamic.NavWorld` for runtime blockers (`add_blocker`, `move_blocker`, `remove_blocker`, `commit_dirty`). For doors, shutters, and bridges, prefer O(1) `set_link_enabled` over tile rasterization.

## 3. Per-Frame Runtime Sequence (120 Hz Fixed Physics)

1. **Sync Platform State**: Publish authoritative lift/bridge/door poses into `links.PlatformState` (host owns transforms and safety interlocks).
2. **Validate Corridors**: If `mesh.version` changed, check active corridors with `dynamic.validate_corridor`; replan only invalidated agents.
3. **Advance Reservations & Following**: Tick `ReservationTable.tick(now_tick)`. Step `CorridorFollower.step(...)` for each agent; if entering a link, verify `links.can_enter_link(...) == NavStatus.Ok` before boarding.
4. **Crowd Avoidance (Optional)**: Feed preferred velocities into `CrowdSolver.step(agents, &world.mesh, filter, dt, cfg)` to obtain collision-free desired velocities.
5. **Step Physics in Exact Order**: Convert desired velocities via `follow.to_pogo_input`, step ALL `kit.physics.pogo.Controller.tick(...)` actors against the current pose first, then advance kinematic bodies ONCE via `kit.physics.world.advance(...)`. Never warp an actor to a waypoint.

## 4. Failure State Handling

| `NavStatus` | Meaning | Recommended Caller Action |
|---|---|---|
| `InvalidInput` | Non-finite coords, bad config/indices | Log & reject caller request; never crash |
| `Outside` | Query point outside navmesh / Y extent | Expand search extent or clamp spawn |
| `Unreachable` | No path exists | Report failed delivery or wait for link |
| `Partial` | Goal unreachable; best-effort corridor returned | Walk to closest reachable point or reroute |
| `BudgetExhausted` | Node/step budget reached | Resume next frame with `plan_step` |
| `StaleData` | Tile/mesh generation changed | Re-acquire `PolyRef` via `find_nearest` and replan |
| `BusyLink` | Link locked/full or cancel refused mid-transit | Wait in queue, finish disembark, or call `decide_wait_or_reroute` |
| `InsufficientOutput` | Caller slice too small | Grow caller output buffer and retry |
| `LimitExceeded` | Tile/span/poly resource cap hit | Previous snapshot remains live; inspect scene density |
