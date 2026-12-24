# `kit.nav`: 3D navigation

Reference for Strata `v1.10.3`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/nav/bake.str`).

Navigation meshes over many levels, path planning, following and crowds, with no window, GPU, file access or global state. Metres, seconds, Y up, XZ horizontal.

## Modules

| Module | What it holds |
|---|---|
| `kit.nav.types` | `NavStatus`, the Pedestrian and Cart profiles, `BuildConfig`, `PolyRef` and `LinkRef`, tile coordinates, `QueryFilter`, and `OracleGraph`, an exact solver for tests |
| `kit.nav.raster` | `InputScene` (boxes, turned boxes, ramps, indexed meshes, area volumes) into walkable spans: headroom, slope, step and drop, then erosion by the agent's radius |
| `kit.nav.mesh` | `build_navmesh`: convex polygons, the portals between them and across tiles, `NavLink`s, and `validate_mesh` |
| `kit.nav.query` | `find_nearest`, `sample_height`, `distance_to_wall`, `raycast_surface`, `move_along_surface`, `random_reachable_point` |
| `kit.nav.plan` | Weighted A* that can stop and go on (`plan_begin`, `plan_step`, `plan_path`) and `smooth_corridor` |
| `kit.nav.dynamic` | `NavWorld`: geometry in keyed groups, blockers, cost volumes, link switches, tile rebuilds, `validate_corridor` |
| `kit.nav.links` | Doors, lifts, bridges, jumps and drops as links; `PlatformState`, which the host keeps; `ReservationTable`; `decide_wait_or_reroute` |
| `kit.nav.follow` | `CorridorFollower`, and `to_pogo_input` for a `kit.physics.pogo.Controller` |
| `kit.nav.crowd` | `CrowdSolver`: local avoidance whose result does not depend on the order of the agents |
| `kit.nav.field` | `FlowField`, many agents to shared goals, and `HierarchyGraph` for long searches |
| `kit.nav.bake` | The `.snav` file and the `.navgeo` text of boxes (`parse_navgeo`) |
| `kit.nav.freight_scene` | One scene giving nav geometry, colliders and links, for tests and examples |

## From geometry to a path

1. Put the level's geometry in an `InputScene` and `build_navmesh` it for a profile, or bake it ahead with `examples/nav_tool.str` and read it with `bake.load_navmesh`.
2. For a level that changes, hold it in a `NavWorld`. Prefer `set_link_enabled` for a door or a bridge: it costs nothing next to rebuilding a tile.
3. In each fixed tick, in this order: publish the poses of lifts and doors in `PlatformState`; if `mesh.version` moved, `validate_corridor` each path and plan again only those it refuses; `ReservationTable.tick`; `CorridorFollower.step`, asking `can_enter_link` before boarding; `CrowdSolver.step` when agents share space; then turn each velocity into input for what moves the actor. Nothing here moves an actor itself.

## What to rely on

- **Handles carry a generation.** A `PolyRef` or `LinkRef` into a tile since rebuilt or unloaded gives `StaleData`, never another polygon.
- **Reading is shared.** Many agents may query one `NavMesh` at once, each planner with its own `PlannerScratch`.
- **No allocation** in `find_nearest`, `raycast_surface`, `move_along_surface`, `plan_path` (once its scratch is prepared), `smooth_corridor`, `set_link_enabled` and, once warm, `CrowdSolver.step`.
- **Groups.** The scene given to `NavWorld.build` is group 0. `set_group(key, &scene)` adds or replaces one and `remove_group(key)` drops it; only tiles near a triangle that came or went are marked dirty (an area volume marks its whole group's). `commit_dirty` gives the mesh a full build would, tile for tile.
- **A commit is all or nothing.** When `commit_dirty` fails, the old mesh and its handles stay valid and the changes stay queued for the next one.
- **A damaged `.snav` is refused**, by its length, its counts and a checksum over the header and the data.

| `NavStatus` | Means | Then |
|---|---|---|
| `InvalidInput` | a value that is not finite, a bad setting or index | refuse the request |
| `Outside` | the point is off the mesh, or too far above or below it | search farther, or move the point |
| `Unreachable` | there is no path | report it, or wait for a link |
| `Partial` | the goal cannot be reached; the path goes as near as it can | walk it, or choose another goal |
| `BudgetExhausted` | the node or step budget ran out | go on next frame with `plan_step` |
| `StaleData` | the tile changed | find the polygon again and plan again |
| `BusyLink` | the link is full, or an agent is on it | queue, finish crossing, or `decide_wait_or_reroute` |
| `InsufficientOutput` | the output slice is too small | give a larger one |
| `LimitExceeded` | a limit on tiles, spans or polygons was met | the mesh before stays; look at the scene |

## Tools and tests

- `examples/nav_tool.str` bakes, inspects, checks and queries meshes from the command line; `examples/nav_lab.str` is a window onto one; `examples/nav_consumer.str` is a small program using the kit.
- `powershell -ExecutionPolicy Bypass -File tests/run_navigation.ps1` runs the suites in both builds, the examples and the benchmarks.
